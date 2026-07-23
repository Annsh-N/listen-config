use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use language_tags::LanguageTag;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

use crate::automation::{compile_automation, validate_automation_ids};
use crate::capability::{
    CapabilitySnapshot, EAGER_EOT_THRESHOLD_MAX, EAGER_EOT_THRESHOLD_MIN, EOT_THRESHOLD_MAX,
    EOT_THRESHOLD_MIN, EOT_TIMEOUT_MAX_MS, EOT_TIMEOUT_MIN_MS, KEYTERM_LIMIT, KEYTERM_TOKEN_LIMIT,
};
use crate::diagnostic::{CompilationFailure, Diagnostic, Severity};
use crate::profiles::{CatalogProfile, builtin_profile_ids, catalog};
use crate::{
    CanonicalListenConfig, CompilationMetadata, CompiledPhase, ConfigExplanation, Evidence,
    ExcludedTerm, FieldExplanation, LanguagePolicy, LanguageStrategy, ListenOverrides, Model,
    OverrideKeyword, OverrideValue, PhaseHandle, PolicyDocument, Provenance, ProvenanceSource,
    ProviderKind, TermDefinition, VocabularyDeclaration, VocabularyMode, VocabularyOverflow,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TokenCountKind {
    Exact,
    Estimate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TokenCount {
    pub value: usize,
    pub kind: TokenCountKind,
}

pub trait KeytermTokenCounter: Send + Sync {
    fn count(&self, terms: &[String]) -> TokenCount;
}

#[derive(Default)]
struct UnicodeWordTokenCounter;

impl KeytermTokenCounter for UnicodeWordTokenCounter {
    fn count(&self, terms: &[String]) -> TokenCount {
        TokenCount {
            value: terms.iter().map(|term| term.unicode_words().count()).sum(),
            kind: TokenCountKind::Estimate,
        }
    }
}

pub struct Compiler {
    capabilities: CapabilitySnapshot,
    token_counter: Arc<dyn KeytermTokenCounter>,
}

impl Default for Compiler {
    fn default() -> Self {
        Self::new()
    }
}

impl Compiler {
    pub fn new() -> Self {
        Self {
            capabilities: CapabilitySnapshot::current(),
            token_counter: Arc::new(UnicodeWordTokenCounter),
        }
    }

    pub fn with_token_counter(mut self, token_counter: Arc<dyn KeytermTokenCounter>) -> Self {
        self.token_counter = token_counter;
        self
    }

    pub fn compile(&self, document: &PolicyDocument) -> Result<CompiledPolicy, CompilationFailure> {
        let mut diagnostics = Vec::new();
        let mut excluded_terms = Vec::new();

        if document.schema_version != crate::SCHEMA_VERSION {
            diagnostics.push(Diagnostic::error(
                "UNSUPPORTED_SCHEMA_VERSION",
                "$.schema_version",
                format!("unsupported schema version {:?}", document.schema_version),
                format!("set schema_version to {:?}", crate::SCHEMA_VERSION),
            ));
        }

        validate_document_ids(document, &mut diagnostics);
        validate_automation_ids(&document.automation, validate_user_id, &mut diagnostics);

        let custom_profiles = document
            .profiles
            .iter()
            .filter(|(id, _)| !is_reserved_profile_id(id))
            .map(|(id, profile)| (id.clone(), profile.clone()))
            .collect();
        let profiles = catalog(&custom_profiles);
        let mut resolver = ProfileResolver::new(&profiles, document.allow_experimental_profiles);
        resolver.resolve_all();

        let provider_default = Provenance {
            source: ProvenanceSource::ProviderDefault,
            evidence: None,
        };
        let mut baseline = ResolvedState {
            model: document.session.model,
            eot_threshold: ResolvedField::new(0.7, provider_default.clone()),
            eager_eot_threshold: ResolvedField::new(None, provider_default.clone()),
            eot_timeout_ms: ResolvedField::new(5_000, provider_default.clone()),
            vocabulary: BTreeMap::new(),
            vocabulary_provenance: vec![provider_default.clone()],
            language_hints: Vec::new(),
            language_strategy: if document.session.model == Model::FluxGeneralEn {
                LanguageStrategy::English
            } else {
                LanguageStrategy::Auto
            },
            language_provenance: vec![provider_default],
        };

        let baseline_profile_path = "$.session.baseline.profile";
        if let Some(patch) =
            resolver.resolve_reference(&document.session.baseline.profile, baseline_profile_path)
        {
            apply_patch(
                &mut baseline,
                &patch,
                baseline_profile_path,
                false,
                self.capabilities,
                &mut diagnostics,
            );
        }
        apply_direct_overrides(
            &mut baseline,
            &document.session.baseline.overrides,
            Provenance {
                source: ProvenanceSource::SessionOverride,
                evidence: Some(Evidence::Custom),
            },
            "$.session.baseline.overrides",
            false,
            self.capabilities,
            &mut diagnostics,
        );
        apply_vocabulary(
            &mut baseline,
            &document.session.baseline.vocabulary,
            &document.vocabulary_packs,
            "$.session.baseline.vocabulary",
            "baseline",
            ProvenanceSource::SessionVocabulary,
            self.token_counter.as_ref(),
            &mut diagnostics,
            &mut excluded_terms,
        );
        apply_language(
            &mut baseline,
            &document.session.baseline.languages,
            document.session.model,
            "$.session.baseline.languages",
            ProvenanceSource::SessionLanguage,
            &mut diagnostics,
        );
        validate_final_state(&baseline, "$.session.baseline", &mut diagnostics);

        let baseline_eager_enabled = baseline.eager_eot_threshold.value.is_some();
        let baseline_config = baseline.canonical();
        let baseline_keyterms = baseline.sorted_prioritized_terms();
        let baseline_explanation = baseline.explanation();
        let mut compiled_phases = Vec::with_capacity(document.phases.len());

        for (index, (phase_id, phase)) in document.phases.iter().enumerate() {
            let mut desired = baseline.clone();
            let phase_path = format!("$.phases.{phase_id}");
            if let Some(profile_id) = &phase.profile
                && let Some(patch) =
                    resolver.resolve_reference(profile_id, &format!("{phase_path}.profile"))
            {
                apply_patch(
                    &mut desired,
                    &patch,
                    &format!("{phase_path}.profile"),
                    true,
                    self.capabilities,
                    &mut diagnostics,
                );
            }
            apply_direct_overrides(
                &mut desired,
                &phase.overrides,
                Provenance {
                    source: ProvenanceSource::PhaseOverride {
                        id: phase_id.clone(),
                    },
                    evidence: Some(Evidence::Custom),
                },
                &format!("{phase_path}.overrides"),
                true,
                self.capabilities,
                &mut diagnostics,
            );
            apply_vocabulary(
                &mut desired,
                &phase.vocabulary,
                &document.vocabulary_packs,
                &format!("{phase_path}.vocabulary"),
                phase_id,
                ProvenanceSource::PhaseVocabulary {
                    id: phase_id.clone(),
                },
                self.token_counter.as_ref(),
                &mut diagnostics,
                &mut excluded_terms,
            );
            apply_language(
                &mut desired,
                &phase.languages,
                document.session.model,
                &format!("{phase_path}.languages"),
                ProvenanceSource::PhaseLanguage {
                    id: phase_id.clone(),
                },
                &mut diagnostics,
            );

            if desired.eager_eot_threshold.value.is_some() != baseline_eager_enabled {
                diagnostics.push(Diagnostic::error(
                    "EAGER_PRESENCE_TRANSITION_UNSUPPORTED",
                    format!("{phase_path}.overrides.eager_eot_threshold"),
                    "a phase cannot enable or clear eager EOT relative to the session baseline",
                    "enable eager EOT in the baseline and vary only its value, or keep it absent for the whole session",
                ));
            }
            validate_final_state(&desired, &phase_path, &mut diagnostics);
            compiled_phases.push(CompiledPhase {
                id: phase_id.clone(),
                handle: PhaseHandle(index as u32),
                desired: desired.canonical(),
                explanation: desired.explanation(),
                context_slots: Vec::new(),
                keyterms: desired.sorted_prioritized_terms(),
            });
        }

        diagnostics.extend(resolver.take_diagnostics());

        let phase_index: BTreeMap<_, _> = compiled_phases
            .iter()
            .map(|phase| (phase.id.clone(), phase.handle))
            .collect();
        let automation = compile_automation(
            &document.automation,
            &phase_index,
            &document.phases,
            &baseline_config,
            &compiled_phases,
            &mut diagnostics,
        );
        for phase in &mut compiled_phases {
            phase.context_slots = automation
                .phase_slots
                .get(&phase.handle)
                .cloned()
                .unwrap_or_default();
        }

        let has_errors = diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == Severity::Error);
        if has_errors {
            return Err(CompilationFailure {
                metadata: CompilationMetadata {
                    capability_snapshot: self.capabilities.name.to_owned(),
                    deepgram_docs_verified_on: self.capabilities.verified_on.to_owned(),
                },
                diagnostics,
            });
        }

        let warnings = diagnostics;
        Ok(CompiledPolicy {
            metadata: CompilationMetadata {
                capability_snapshot: self.capabilities.name.to_owned(),
                deepgram_docs_verified_on: self.capabilities.verified_on.to_owned(),
            },
            provider: document.session.provider,
            model: document.session.model,
            baseline: baseline_config,
            baseline_keyterms,
            baseline_explanation,
            phases: compiled_phases,
            warnings,
            excluded_terms,
            automation: automation.automation,
            phase_index,
            event_index: automation.event_index,
            rule_index: automation.rule_index,
            group_index: automation.group_index,
            context_slot_index: automation.context_slot_index,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CompiledPolicy {
    pub metadata: CompilationMetadata,
    pub provider: ProviderKind,
    pub model: Model,
    pub baseline: CanonicalListenConfig,
    pub baseline_keyterms: Vec<crate::CompiledKeyterm>,
    pub baseline_explanation: ConfigExplanation,
    pub phases: Vec<CompiledPhase>,
    pub warnings: Vec<Diagnostic>,
    pub excluded_terms: Vec<ExcludedTerm>,
    pub automation: crate::CompiledAutomation,
    #[serde(skip)]
    #[schemars(skip)]
    phase_index: BTreeMap<String, PhaseHandle>,
    #[serde(skip)]
    #[schemars(skip)]
    event_index: BTreeMap<String, crate::EventHandle>,
    #[serde(skip)]
    #[schemars(skip)]
    rule_index: BTreeMap<String, crate::RuleHandle>,
    #[serde(skip)]
    #[schemars(skip)]
    group_index: BTreeMap<String, crate::GroupHandle>,
    #[serde(skip)]
    #[schemars(skip)]
    context_slot_index: BTreeMap<String, crate::ContextSlotHandle>,
}

impl CompiledPolicy {
    pub fn phase_handle(&self, id: &str) -> Option<PhaseHandle> {
        self.phase_index.get(id).copied()
    }

    pub fn phase(&self, id: &str) -> Option<&CompiledPhase> {
        self.phase_handle(id)
            .and_then(|handle| self.phase_by_handle(handle))
    }

    pub fn phase_by_handle(&self, handle: PhaseHandle) -> Option<&CompiledPhase> {
        self.phases.get(handle.0 as usize)
    }

    pub fn explain(&self, id: &str) -> Option<&ConfigExplanation> {
        self.phase(id).map(|phase| &phase.explanation)
    }

    pub fn event_handle(&self, id: &str) -> Option<crate::EventHandle> {
        self.event_index.get(id).copied()
    }

    pub fn rule_handle(&self, id: &str) -> Option<crate::RuleHandle> {
        self.rule_index.get(id).copied()
    }

    pub fn group_handle(&self, id: &str) -> Option<crate::GroupHandle> {
        self.group_index.get(id).copied()
    }

    pub fn context_slot_handle(&self, id: &str) -> Option<crate::ContextSlotHandle> {
        self.context_slot_index.get(id).copied()
    }
}

#[derive(Debug, Clone)]
struct ResolvedField<T> {
    value: T,
    provenance: Vec<Provenance>,
}

impl<T> ResolvedField<T> {
    fn new(value: T, provenance: Provenance) -> Self {
        Self {
            value,
            provenance: vec![provenance],
        }
    }

    fn set(&mut self, value: T, provenance: Provenance) {
        self.value = value;
        self.provenance = vec![provenance];
    }
}

#[derive(Debug, Clone)]
struct ResolvedState {
    model: Model,
    eot_threshold: ResolvedField<f64>,
    eager_eot_threshold: ResolvedField<Option<f64>>,
    eot_timeout_ms: ResolvedField<u32>,
    vocabulary: BTreeMap<String, u8>,
    vocabulary_provenance: Vec<Provenance>,
    language_hints: Vec<String>,
    language_strategy: LanguageStrategy,
    language_provenance: Vec<Provenance>,
}

impl ResolvedState {
    fn sorted_terms(&self) -> Vec<String> {
        let mut terms: Vec<_> = self.vocabulary.iter().collect();
        terms.sort_by(
            |(left_value, left_priority), (right_value, right_priority)| {
                right_priority
                    .cmp(left_priority)
                    .then_with(|| left_value.cmp(right_value))
            },
        );
        terms.into_iter().map(|(value, _)| value.clone()).collect()
    }

    fn sorted_prioritized_terms(&self) -> Vec<crate::CompiledKeyterm> {
        let mut terms: Vec<_> = self
            .vocabulary
            .iter()
            .map(|(value, priority)| crate::CompiledKeyterm {
                value: value.clone(),
                priority: *priority,
            })
            .collect();
        terms.sort_by(|left, right| {
            right
                .priority
                .cmp(&left.priority)
                .then_with(|| left.value.cmp(&right.value))
        });
        terms
    }

    fn canonical(&self) -> CanonicalListenConfig {
        CanonicalListenConfig {
            model: self.model,
            eot_threshold: self.eot_threshold.value,
            eager_eot_threshold: self.eager_eot_threshold.value,
            eot_timeout_ms: self.eot_timeout_ms.value,
            keyterms: self.sorted_terms(),
            language_hints: self.language_hints.clone(),
            language_strategy: self.language_strategy.clone(),
        }
    }

    fn explanation(&self) -> ConfigExplanation {
        ConfigExplanation {
            eot_threshold: explain(self.eot_threshold.value, &self.eot_threshold.provenance),
            eager_eot_threshold: explain(
                self.eager_eot_threshold.value,
                &self.eager_eot_threshold.provenance,
            ),
            eot_timeout_ms: explain(self.eot_timeout_ms.value, &self.eot_timeout_ms.provenance),
            keyterms: explain(self.sorted_terms(), &self.vocabulary_provenance),
            language_hints: explain(&self.language_hints, &self.language_provenance),
        }
    }
}

fn explain(value: impl Serialize, provenance: &[Provenance]) -> FieldExplanation {
    FieldExplanation {
        value: serde_json::to_value(value).expect("canonical values are serializable"),
        provenance: provenance.to_vec(),
    }
}

#[derive(Debug, Clone, Default)]
struct ResolvedPatch {
    eot_threshold: Option<(OverrideValue<f64>, Provenance)>,
    eager_eot_threshold: Option<(OverrideValue<f64>, Provenance)>,
    eot_timeout_ms: Option<(OverrideValue<u32>, Provenance)>,
}

impl ResolvedPatch {
    fn overlay(&mut self, overrides: &ListenOverrides, provenance: &Provenance) {
        if !overrides.eot_threshold.is_inherit() {
            self.eot_threshold = Some((overrides.eot_threshold.clone(), provenance.clone()));
        }
        if !overrides.eager_eot_threshold.is_inherit() {
            self.eager_eot_threshold =
                Some((overrides.eager_eot_threshold.clone(), provenance.clone()));
        }
        if !overrides.eot_timeout_ms.is_inherit() {
            self.eot_timeout_ms = Some((overrides.eot_timeout_ms.clone(), provenance.clone()));
        }
    }
}

struct ProfileResolver<'a> {
    profiles: &'a BTreeMap<String, CatalogProfile>,
    allow_experimental: bool,
    diagnostics: Vec<Diagnostic>,
    states: BTreeMap<String, VisitState>,
    resolved: BTreeMap<String, ResolvedPatch>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VisitState {
    Visiting,
    Complete,
}

impl<'a> ProfileResolver<'a> {
    fn new(profiles: &'a BTreeMap<String, CatalogProfile>, allow_experimental: bool) -> Self {
        Self {
            profiles,
            allow_experimental,
            diagnostics: Vec::new(),
            states: BTreeMap::new(),
            resolved: BTreeMap::new(),
        }
    }

    fn take_diagnostics(self) -> Vec<Diagnostic> {
        self.diagnostics
    }

    fn resolve_all(&mut self) {
        for id in self.profiles.keys() {
            let _ = self.resolve(id, &format!("$.profiles.{id}"));
        }
    }

    fn resolve_reference(&mut self, id: &str, path: &str) -> Option<ResolvedPatch> {
        if !self.profiles.contains_key(id) {
            self.diagnostics.push(Diagnostic::error(
                "UNKNOWN_PROFILE",
                path,
                format!("profile {id:?} does not exist"),
                "declare the profile or reference a built-in profile",
            ));
            return None;
        }
        if !self.allow_experimental && self.profile_chain_is_experimental(id, &mut BTreeSet::new())
        {
            self.diagnostics.push(Diagnostic::error(
                "EXPERIMENTAL_PROFILE_DISABLED",
                path,
                format!("profile {id:?} resolves through an experimental profile"),
                "set allow_experimental_profiles to true or select an official/custom profile",
            ));
        }
        self.resolve(id, path)
    }

    fn profile_chain_is_experimental(&self, id: &str, visited: &mut BTreeSet<String>) -> bool {
        if !visited.insert(id.to_owned()) {
            return false;
        }
        let Some(profile) = self.profiles.get(id) else {
            return false;
        };
        profile.experimental
            || profile
                .parent
                .as_deref()
                .is_some_and(|parent| self.profile_chain_is_experimental(parent, visited))
    }

    fn resolve(&mut self, id: &str, path: &str) -> Option<ResolvedPatch> {
        if let Some(patch) = self.resolved.get(id) {
            return Some(patch.clone());
        }
        if self.states.get(id) == Some(&VisitState::Visiting) {
            self.diagnostics.push(Diagnostic::error(
                "PROFILE_INHERITANCE_CYCLE",
                path,
                format!("profile inheritance contains a cycle at {id:?}"),
                "remove one extends edge from the cycle",
            ));
            return None;
        }
        let profile = self.profiles.get(id)?;
        self.states.insert(id.to_owned(), VisitState::Visiting);

        let mut patch = if let Some(parent) = &profile.parent {
            if !self.profiles.contains_key(parent) {
                self.diagnostics.push(Diagnostic::error(
                    "UNKNOWN_PROFILE_PARENT",
                    format!("$.profiles.{id}.extends"),
                    format!("parent profile {parent:?} does not exist"),
                    "declare the parent profile or use a built-in profile",
                ));
                ResolvedPatch::default()
            } else {
                self.resolve(parent, &format!("$.profiles.{id}.extends"))
                    .unwrap_or_default()
            }
        } else {
            ResolvedPatch::default()
        };

        patch.overlay(&profile.overrides, &profile.provenance);
        self.states.insert(id.to_owned(), VisitState::Complete);
        self.resolved.insert(id.to_owned(), patch.clone());
        Some(patch)
    }
}

fn apply_patch(
    state: &mut ResolvedState,
    patch: &ResolvedPatch,
    path: &str,
    phase_transition: bool,
    capabilities: CapabilitySnapshot,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if let Some((value, provenance)) = &patch.eot_threshold {
        apply_eot_threshold(
            state,
            value,
            provenance.clone(),
            &format!("{path}.eot_threshold"),
            diagnostics,
        );
    }
    if let Some((value, provenance)) = &patch.eager_eot_threshold {
        apply_eager_threshold(
            state,
            value,
            provenance.clone(),
            &format!("{path}.eager_eot_threshold"),
            phase_transition,
            capabilities,
            diagnostics,
        );
    }
    if let Some((value, provenance)) = &patch.eot_timeout_ms {
        apply_timeout(
            state,
            value,
            provenance.clone(),
            &format!("{path}.eot_timeout_ms"),
            diagnostics,
        );
    }
}

fn apply_direct_overrides(
    state: &mut ResolvedState,
    overrides: &ListenOverrides,
    provenance: Provenance,
    path: &str,
    phase_transition: bool,
    capabilities: CapabilitySnapshot,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut patch = ResolvedPatch::default();
    patch.overlay(overrides, &provenance);
    apply_patch(
        state,
        &patch,
        path,
        phase_transition,
        capabilities,
        diagnostics,
    );
}

fn apply_eot_threshold(
    state: &mut ResolvedState,
    value: &OverrideValue<f64>,
    provenance: Provenance,
    path: &str,
    diagnostics: &mut Vec<Diagnostic>,
) {
    match value {
        OverrideValue::Value(value) if value.is_finite() => {
            if (EOT_THRESHOLD_MIN..=EOT_THRESHOLD_MAX).contains(value) {
                state.eot_threshold.set(*value, provenance);
            } else {
                range_error(
                    path,
                    "eot_threshold",
                    EOT_THRESHOLD_MIN,
                    EOT_THRESHOLD_MAX,
                    diagnostics,
                );
            }
        }
        OverrideValue::Value(_) => finite_error(path, diagnostics),
        OverrideValue::Keyword(OverrideKeyword::Clear) => unsupported_clear(path, diagnostics),
        OverrideValue::Keyword(OverrideKeyword::Inherit) | OverrideValue::Inherit => {}
    }
}

fn apply_eager_threshold(
    state: &mut ResolvedState,
    value: &OverrideValue<f64>,
    provenance: Provenance,
    path: &str,
    phase_transition: bool,
    capabilities: CapabilitySnapshot,
    diagnostics: &mut Vec<Diagnostic>,
) {
    match value {
        OverrideValue::Value(value) if value.is_finite() => {
            if !(EAGER_EOT_THRESHOLD_MIN..=EAGER_EOT_THRESHOLD_MAX).contains(value) {
                range_error(
                    path,
                    "eager_eot_threshold",
                    EAGER_EOT_THRESHOLD_MIN,
                    EAGER_EOT_THRESHOLD_MAX,
                    diagnostics,
                );
            } else if phase_transition && state.eager_eot_threshold.value.is_none() {
                diagnostics.push(Diagnostic::error(
                    "EAGER_PRESENCE_TRANSITION_UNSUPPORTED",
                    path,
                    "the phase would enable eager EOT when the baseline has it disabled",
                    "enable eager EOT in the session baseline before varying it in phases",
                ));
            } else {
                state.eager_eot_threshold.set(Some(*value), provenance);
            }
        }
        OverrideValue::Value(_) => finite_error(path, diagnostics),
        OverrideValue::Keyword(OverrideKeyword::Clear) => {
            if capabilities.can_clear_eager_eot_threshold {
                state.eager_eot_threshold.set(None, provenance);
            } else {
                diagnostics.push(Diagnostic::error(
                    "EAGER_PRESENCE_TRANSITION_UNSUPPORTED",
                    path,
                    "the current Deepgram capability snapshot cannot clear eager EOT",
                    "omit eager EOT for the whole session or keep it enabled in every phase",
                ));
            }
        }
        OverrideValue::Keyword(OverrideKeyword::Inherit) | OverrideValue::Inherit => {}
    }
}

fn apply_timeout(
    state: &mut ResolvedState,
    value: &OverrideValue<u32>,
    provenance: Provenance,
    path: &str,
    diagnostics: &mut Vec<Diagnostic>,
) {
    match value {
        OverrideValue::Value(value)
            if (EOT_TIMEOUT_MIN_MS..=EOT_TIMEOUT_MAX_MS).contains(value) =>
        {
            state.eot_timeout_ms.set(*value, provenance);
        }
        OverrideValue::Value(_) => diagnostics.push(Diagnostic::error(
            "EOT_TIMEOUT_OUT_OF_RANGE",
            path,
            format!("eot_timeout_ms must be between {EOT_TIMEOUT_MIN_MS} and {EOT_TIMEOUT_MAX_MS}"),
            "choose a timeout inside the supported Deepgram range",
        )),
        OverrideValue::Keyword(OverrideKeyword::Clear) => unsupported_clear(path, diagnostics),
        OverrideValue::Keyword(OverrideKeyword::Inherit) | OverrideValue::Inherit => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_vocabulary(
    state: &mut ResolvedState,
    declaration: &VocabularyDeclaration,
    packs: &BTreeMap<String, crate::VocabularyPackDefinition>,
    path: &str,
    phase_id: &str,
    source: ProvenanceSource,
    token_counter: &dyn KeytermTokenCounter,
    diagnostics: &mut Vec<Diagnostic>,
    excluded_terms: &mut Vec<ExcludedTerm>,
) {
    let has_operations = !declaration.use_packs.is_empty()
        || !declaration.add.is_empty()
        || !declaration.remove.is_empty();
    if declaration.mode == VocabularyMode::Merge && !has_operations {
        return;
    }

    if declaration.mode == VocabularyMode::Clear && has_operations {
        diagnostics.push(Diagnostic::error(
            "VOCABULARY_CLEAR_WITH_OPERATIONS",
            path,
            "clear mode cannot be combined with packs, additions, or removals",
            "use clear alone, or select merge/replace for vocabulary operations",
        ));
    }

    match declaration.mode {
        VocabularyMode::Merge => {}
        VocabularyMode::Replace | VocabularyMode::Clear => state.vocabulary.clear(),
    }

    for pack_id in &declaration.use_packs {
        let Some(pack) = packs.get(pack_id) else {
            diagnostics.push(Diagnostic::error(
                "UNKNOWN_VOCABULARY_PACK",
                format!("{path}.use_packs"),
                format!("vocabulary pack {pack_id:?} does not exist"),
                "declare the pack or remove the reference",
            ));
            continue;
        };
        for term in &pack.terms {
            insert_term(
                &mut state.vocabulary,
                term,
                &format!("$.vocabulary_packs.{pack_id}.terms"),
                diagnostics,
            );
        }
    }
    for term in &declaration.add {
        insert_term(
            &mut state.vocabulary,
            term,
            &format!("{path}.add"),
            diagnostics,
        );
    }
    for value in &declaration.remove {
        match normalize_term(value) {
            Ok(value) => {
                state.vocabulary.remove(&value);
            }
            Err(message) => diagnostics.push(Diagnostic::error(
                "INVALID_KEYTERM",
                format!("{path}.remove"),
                message,
                "use a non-empty term without control characters",
            )),
        }
    }

    let mut terms: Vec<_> = state
        .vocabulary
        .iter()
        .map(|(value, priority)| (value.clone(), *priority))
        .collect();
    terms.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
    if terms.len() > KEYTERM_LIMIT {
        match declaration.overflow {
            VocabularyOverflow::Error => diagnostics.push(Diagnostic::error(
                "KEYTERM_LIMIT_EXCEEDED",
                path,
                format!(
                    "resolved vocabulary contains {} terms; Deepgram allows {KEYTERM_LIMIT}",
                    terms.len()
                ),
                "remove terms or explicitly select truncate_lowest_priority",
            )),
            VocabularyOverflow::TruncateLowestPriority => {
                for (value, priority) in terms.drain(KEYTERM_LIMIT..) {
                    state.vocabulary.remove(&value);
                    excluded_terms.push(ExcludedTerm {
                        phase_id: phase_id.to_owned(),
                        value,
                        priority,
                    });
                }
                diagnostics.push(Diagnostic::warning(
                    "KEYTERMS_TRUNCATED",
                    path,
                    format!("resolved vocabulary was truncated to {KEYTERM_LIMIT} terms"),
                    "inspect excluded_terms and reduce or reprioritize the vocabulary",
                ));
            }
        }
    }

    let sorted = state.sorted_terms();
    let token_count = token_counter.count(&sorted);
    if token_count.value > KEYTERM_TOKEN_LIMIT {
        let qualification = if token_count.kind == TokenCountKind::Exact {
            ""
        } else {
            " estimated"
        };
        diagnostics.push(Diagnostic::warning(
            "KEYTERM_TOKEN_LIMIT_UNVERIFIED",
            path,
            format!(
                "resolved vocabulary has {}{qualification} tokens; Deepgram's limit is {KEYTERM_TOKEN_LIMIT}",
                token_count.value
            ),
            "reduce vocabulary size; Deepgram's tokenizer is not public, so provider validation remains authoritative",
        ));
    }
    let provenance = Provenance {
        source,
        evidence: Some(Evidence::Custom),
    };
    match declaration.mode {
        VocabularyMode::Merge => state.vocabulary_provenance.push(provenance),
        VocabularyMode::Replace | VocabularyMode::Clear => {
            state.vocabulary_provenance = vec![provenance];
        }
    }
}

fn insert_term(
    vocabulary: &mut BTreeMap<String, u8>,
    term: &TermDefinition,
    path: &str,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if term.priority() > 100 {
        diagnostics.push(Diagnostic::error(
            "KEYTERM_PRIORITY_OUT_OF_RANGE",
            path,
            format!("keyterm priority {} is outside 0-100", term.priority()),
            "set priority to an integer from 0 through 100",
        ));
        return;
    }
    match normalize_term(term.value()) {
        Ok(value) => {
            vocabulary
                .entry(value)
                .and_modify(|priority| *priority = (*priority).max(term.priority()))
                .or_insert(term.priority());
        }
        Err(message) => diagnostics.push(Diagnostic::error(
            "INVALID_KEYTERM",
            path,
            message,
            "use a non-empty term without control characters",
        )),
    }
}

fn normalize_term(value: &str) -> Result<String, String> {
    let normalized: String = value.trim().nfc().collect();
    if normalized.is_empty() {
        return Err("keyterm cannot be empty".to_owned());
    }
    if normalized.chars().any(char::is_control) {
        return Err(format!(
            "keyterm {normalized:?} contains a control character"
        ));
    }
    Ok(normalized)
}

fn apply_language(
    state: &mut ResolvedState,
    policy: &LanguagePolicy,
    model: Model,
    path: &str,
    source: ProvenanceSource,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if matches!(policy, LanguagePolicy::Inherit) {
        return;
    }
    let resolved = match policy {
        LanguagePolicy::Inherit => return,
        LanguagePolicy::English => Some((
            if model == Model::FluxGeneralMulti {
                vec!["en".to_owned()]
            } else {
                Vec::new()
            },
            LanguageStrategy::English,
        )),
        LanguagePolicy::Auto => Some((Vec::new(), LanguageStrategy::Auto)),
        LanguagePolicy::Expected { hints } => canonicalize_hints(
            hints,
            1,
            "expected language policy requires at least one hint",
            path,
            diagnostics,
        )
        .map(|hints| (hints, LanguageStrategy::Expected)),
        LanguagePolicy::CodeSwitching { hints } => canonicalize_hints(
            hints,
            2,
            "code_switching requires at least two distinct hints",
            path,
            diagnostics,
        )
        .map(|hints| (hints, LanguageStrategy::CodeSwitching)),
        LanguagePolicy::DetectThenLock { candidates } => {
            canonicalize_hints(candidates, 0, "", path, diagnostics)
                .map(|candidates| (Vec::new(), LanguageStrategy::DetectThenLock { candidates }))
        }
    };
    let Some((hints, strategy)) = resolved else {
        return;
    };
    if model == Model::FluxGeneralEn && !hints.is_empty() {
        diagnostics.push(Diagnostic::error(
            "LANGUAGE_HINTS_UNSUPPORTED_MODEL",
            path,
            "language hints are supported only by flux-general-multi",
            "select flux-general-multi or use the english policy without hints",
        ));
        return;
    }
    if model == Model::FluxGeneralEn
        && !matches!(strategy, LanguageStrategy::English | LanguageStrategy::Auto)
    {
        diagnostics.push(Diagnostic::error(
            "LANGUAGE_POLICY_UNSUPPORTED_MODEL",
            path,
            "this language policy requires flux-general-multi",
            "select flux-general-multi or use the english policy",
        ));
        return;
    }
    state.language_hints = hints;
    state.language_strategy = strategy;
    state.language_provenance = vec![Provenance {
        source,
        evidence: Some(Evidence::Official {
            source_url: "https://developers.deepgram.com/docs/flux/language-prompting".to_owned(),
            verified_on: "2026-07-21".to_owned(),
        }),
    }];
}

fn canonicalize_hints(
    hints: &[String],
    minimum: usize,
    empty_message: &str,
    path: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Vec<String>> {
    let supported = ["en", "es", "fr", "de", "hi", "ru", "pt", "ja", "it", "nl"];
    let mut canonical = BTreeSet::new();
    let mut valid = true;
    for hint in hints {
        let parsed = match LanguageTag::parse(hint) {
            Ok(tag) => tag,
            Err(_) => {
                diagnostics.push(Diagnostic::error(
                    "INVALID_LANGUAGE_HINT",
                    path,
                    format!("language hint {hint:?} is not a valid BCP-47 tag"),
                    "use a supported language or locale tag such as en, es, or pt-BR",
                ));
                valid = false;
                continue;
            }
        };
        if parsed.validate().is_err() {
            diagnostics.push(Diagnostic::error(
                "INVALID_LANGUAGE_HINT",
                path,
                format!("language hint {hint:?} is not a valid BCP-47 tag"),
                "use a supported language or locale tag such as en, es, or pt-BR",
            ));
            valid = false;
            continue;
        }
        let tag = match parsed.canonicalize() {
            Ok(tag) => tag,
            Err(_) => {
                diagnostics.push(Diagnostic::error(
                    "INVALID_LANGUAGE_HINT",
                    path,
                    format!("language hint {hint:?} has no unique BCP-47 canonical form"),
                    "use an unambiguous supported language or locale tag",
                ));
                valid = false;
                continue;
            }
        };
        let normalized = tag.to_string();
        let primary = normalized
            .split('-')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !supported.contains(&primary.as_str()) {
            diagnostics.push(Diagnostic::error(
                "UNSUPPORTED_LANGUAGE_HINT",
                path,
                format!("language hint {hint:?} is not supported by Flux multilingual"),
                "use one of en, es, fr, de, hi, ru, pt, ja, it, or nl",
            ));
            valid = false;
            continue;
        }
        canonical.insert(normalized);
    }
    if canonical.len() < minimum {
        diagnostics.push(Diagnostic::error(
            "INSUFFICIENT_LANGUAGE_HINTS",
            path,
            empty_message,
            format!("provide at least {minimum} distinct supported language hint(s)"),
        ));
        valid = false;
    }
    valid.then(|| canonical.into_iter().collect())
}

fn validate_final_state(state: &ResolvedState, path: &str, diagnostics: &mut Vec<Diagnostic>) {
    if let Some(eager) = state.eager_eot_threshold.value
        && eager > state.eot_threshold.value
    {
        diagnostics.push(Diagnostic::error(
            "EAGER_THRESHOLD_EXCEEDS_EOT",
            format!("{path}.eager_eot_threshold"),
            format!(
                "eager_eot_threshold {eager} exceeds eot_threshold {}",
                state.eot_threshold.value
            ),
            "set eager_eot_threshold less than or equal to eot_threshold",
        ));
    }
}

fn validate_document_ids(document: &PolicyDocument, diagnostics: &mut Vec<Diagnostic>) {
    for id in document.profiles.keys() {
        if is_reserved_profile_id(id) {
            diagnostics.push(Diagnostic::error(
                "RESERVED_PROFILE_ID",
                format!("$.profiles.{id}"),
                format!("profile ID {id:?} uses a reserved namespace"),
                "choose a custom ID without the deepgram/ or listen-config/ prefix",
            ));
        } else {
            validate_user_id(id, &format!("$.profiles.{id}"), diagnostics);
        }
    }
    for id in document.vocabulary_packs.keys() {
        validate_user_id(id, &format!("$.vocabulary_packs.{id}"), diagnostics);
    }
    for id in document.phases.keys() {
        validate_user_id(id, &format!("$.phases.{id}"), diagnostics);
    }
}

pub(crate) fn validate_user_id(id: &str, path: &str, diagnostics: &mut Vec<Diagnostic>) {
    let mut characters = id.chars();
    let valid = id.len() <= 64
        && matches!(characters.next(), Some('a'..='z'))
        && characters.all(|character| {
            character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || character == '_'
                || character == '-'
        });
    if !valid {
        diagnostics.push(Diagnostic::error(
            "INVALID_ID",
            path,
            format!("ID {id:?} does not match [a-z][a-z0-9_-]{{0,63}}"),
            "use a lowercase ASCII identifier beginning with a letter",
        ));
    }
}

fn is_reserved_profile_id(id: &str) -> bool {
    id.starts_with("deepgram/")
        || id.starts_with("listen-config/")
        || builtin_profile_ids().contains(&id)
}

fn range_error(
    path: &str,
    field: &str,
    minimum: f64,
    maximum: f64,
    diagnostics: &mut Vec<Diagnostic>,
) {
    diagnostics.push(Diagnostic::error(
        "THRESHOLD_OUT_OF_RANGE",
        path,
        format!("{field} must be between {minimum} and {maximum}"),
        "choose a threshold inside the supported Deepgram range",
    ));
}

fn finite_error(path: &str, diagnostics: &mut Vec<Diagnostic>) {
    diagnostics.push(Diagnostic::error(
        "THRESHOLD_NOT_FINITE",
        path,
        "threshold values must be finite numbers",
        "replace NaN or infinity with a finite threshold",
    ));
}

fn unsupported_clear(path: &str, diagnostics: &mut Vec<Diagnostic>) {
    diagnostics.push(Diagnostic::error(
        "UNSUPPORTED_CLEAR",
        path,
        "this threshold cannot be cleared by the current provider capability snapshot",
        "omit the field to inherit or set an explicit supported value",
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BaselineDefinition, LanguagePolicy, ListenOverrides, OverrideValue, PhaseDefinition,
        PolicyBuilder, ProfileBuilder, SessionDefinition, VocabularyBuilder, VocabularyOverflow,
        VocabularyPackDefinition,
    };
    use proptest::prelude::*;

    fn basic_document() -> PolicyDocument {
        PolicyDocument::new(SessionDefinition {
            provider: ProviderKind::RawFluxV2,
            model: Model::FluxGeneralEn,
            baseline: BaselineDefinition::default(),
        })
    }

    #[test]
    fn compiles_phases_in_sorted_order_with_dense_handles() {
        let mut document = basic_document();
        document
            .phases
            .insert("second".to_owned(), PhaseDefinition::default());
        document
            .phases
            .insert("first".to_owned(), PhaseDefinition::default());

        let compiled = Compiler::new().compile(&document).unwrap();
        assert_eq!(compiled.phases[0].id, "first");
        assert_eq!(compiled.phase_handle("second"), Some(PhaseHandle(1)));
        assert_eq!(
            compiled.phase_by_handle(PhaseHandle(0)).unwrap().id,
            "first"
        );
    }

    #[test]
    fn rejects_eager_enable_in_phase_when_baseline_is_not_eager() {
        let document = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
            .phase(
                "fast",
                crate::PhaseBuilder::new()
                    .profile("deepgram/low-latency")
                    .build(),
            )
            .build();
        let failure = Compiler::new().compile(&document).unwrap_err();
        assert!(
            failure
                .diagnostics
                .iter()
                .any(|diagnostic| { diagnostic.code == "EAGER_PRESENCE_TRANSITION_UNSUPPORTED" })
        );
    }

    #[test]
    fn permits_eager_value_changes_when_baseline_is_eager() {
        let document = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
            .baseline_profile("deepgram/low-latency")
            .profile(
                "slower_eager",
                ProfileBuilder::new().eager_eot_threshold(0.6).build(),
            )
            .phase(
                "careful",
                crate::PhaseBuilder::new().profile("slower_eager").build(),
            )
            .build();
        let compiled = Compiler::new().compile(&document).unwrap();
        assert_eq!(
            compiled
                .phase("careful")
                .unwrap()
                .desired
                .eager_eot_threshold,
            Some(0.6)
        );
    }

    #[test]
    fn vocabulary_is_normalized_deduplicated_and_ranked() {
        let document = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
            .vocabulary_pack(
                "company",
                VocabularyPackDefinition {
                    terms: vec![" Acme ".into(), "support".into()],
                },
            )
            .baseline_vocabulary(
                VocabularyBuilder::new()
                    .use_pack("company")
                    .add_with_priority("Acme", 80)
                    .add_with_priority("Premium", 70)
                    .build(),
            )
            .build();
        let compiled = Compiler::new().compile(&document).unwrap();
        assert_eq!(compiled.baseline.keyterms, ["Acme", "Premium", "support"]);
    }

    #[test]
    fn custom_profile_cycles_are_rejected() {
        let document = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
            .profile("left", ProfileBuilder::new().extends("right").build())
            .profile("right", ProfileBuilder::new().extends("left").build())
            .build();
        let failure = Compiler::new().compile(&document).unwrap_err();
        assert!(
            failure
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "PROFILE_INHERITANCE_CYCLE")
        );
    }

    #[test]
    fn compilation_failures_include_the_capability_snapshot() {
        let mut document = basic_document();
        document.schema_version = "listen-config/v999".to_owned();
        let failure = Compiler::new().compile(&document).unwrap_err();
        assert_eq!(
            failure.metadata.capability_snapshot,
            crate::DEEPGRAM_CAPABILITY_SNAPSHOT
        );
        assert_eq!(
            failure.metadata.deepgram_docs_verified_on,
            crate::DEEPGRAM_DOCS_VERIFIED_ON
        );
    }

    #[test]
    fn experimental_profiles_require_opt_in() {
        let document = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
            .baseline_profile("listen-config/short-value")
            .build();
        let failure = Compiler::new().compile(&document).unwrap_err();
        assert!(
            failure
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "EXPERIMENTAL_PROFILE_DISABLED")
        );
    }

    #[test]
    fn experimental_profile_compiles_with_explicit_opt_in() {
        let document = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
            .allow_experimental_profiles(true)
            .baseline_profile("listen-config/short-value")
            .build();
        let compiled = Compiler::new().compile(&document).unwrap();
        assert_eq!(compiled.baseline.eot_timeout_ms, 3_500);
    }

    #[test]
    fn reports_all_independent_threshold_errors() {
        let document = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
            .baseline_overrides(ListenOverrides {
                eot_threshold: OverrideValue::Value(0.1),
                eager_eot_threshold: OverrideValue::Value(1.0),
                eot_timeout_ms: OverrideValue::Value(100),
            })
            .build();
        let failure = Compiler::new().compile(&document).unwrap_err();
        let codes: BTreeSet<_> = failure
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_str())
            .collect();
        assert!(codes.contains("THRESHOLD_OUT_OF_RANGE"));
        assert!(codes.contains("EOT_TIMEOUT_OUT_OF_RANGE"));
    }

    #[test]
    fn eager_must_not_exceed_standard_eot() {
        let document = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
            .baseline_overrides(ListenOverrides {
                eot_threshold: OverrideValue::Value(0.6),
                eager_eot_threshold: OverrideValue::Value(0.7),
                eot_timeout_ms: OverrideValue::Inherit,
            })
            .build();
        let failure = Compiler::new().compile(&document).unwrap_err();
        assert!(
            failure
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "EAGER_THRESHOLD_EXCEEDS_EOT")
        );
    }

    #[test]
    fn language_hints_require_multilingual_model() {
        let document = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
            .baseline_languages(LanguagePolicy::Expected {
                hints: vec!["es".to_owned()],
            })
            .build();
        let failure = Compiler::new().compile(&document).unwrap_err();
        assert!(
            failure
                .diagnostics
                .iter()
                .any(|diagnostic| { diagnostic.code == "LANGUAGE_HINTS_UNSUPPORTED_MODEL" })
        );
    }

    #[test]
    fn detect_then_lock_preserves_runtime_strategy_metadata() {
        let document = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralMulti)
            .baseline_languages(LanguagePolicy::DetectThenLock {
                candidates: vec!["es".to_owned(), "en".to_owned()],
            })
            .build();
        let compiled = Compiler::new().compile(&document).unwrap();
        assert!(compiled.baseline.language_hints.is_empty());
        assert_eq!(
            compiled.baseline.language_strategy,
            LanguageStrategy::DetectThenLock {
                candidates: vec!["en".to_owned(), "es".to_owned()]
            }
        );
    }

    #[test]
    fn language_hints_are_canonicalized_as_bcp47_tags() {
        let document = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralMulti)
            .baseline_languages(LanguagePolicy::Expected {
                hints: vec!["pt-br".to_owned(), "EN-us".to_owned()],
            })
            .build();
        let compiled = Compiler::new().compile(&document).unwrap();
        assert_eq!(compiled.baseline.language_hints, ["en-US", "pt-BR"]);
    }

    #[test]
    fn explicit_vocabulary_truncation_reports_excluded_terms() {
        let mut vocabulary =
            VocabularyBuilder::new().overflow(VocabularyOverflow::TruncateLowestPriority);
        for index in 0..105 {
            vocabulary =
                vocabulary.add_with_priority(format!("term-{index:03}"), index as u8 % 101);
        }
        let document = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
            .baseline_vocabulary(vocabulary.build())
            .build();
        let compiled = Compiler::new().compile(&document).unwrap();
        assert_eq!(compiled.baseline.keyterms.len(), 100);
        assert_eq!(compiled.excluded_terms.len(), 5);
        assert!(
            compiled
                .warnings
                .iter()
                .any(|diagnostic| diagnostic.code == "KEYTERMS_TRUNCATED")
        );
    }

    #[test]
    fn vocabulary_overflow_is_an_error_by_default() {
        let mut vocabulary = VocabularyBuilder::new();
        for index in 0..101 {
            vocabulary = vocabulary.add_term(format!("term-{index}"));
        }
        let document = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
            .baseline_vocabulary(vocabulary.build())
            .build();
        let failure = Compiler::new().compile(&document).unwrap_err();
        assert!(
            failure
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "KEYTERM_LIMIT_EXCEEDED")
        );
    }

    #[test]
    fn unicode_equivalent_keyterms_collapse_after_nfc_normalization() {
        let document = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
            .baseline_vocabulary(
                VocabularyBuilder::new()
                    .add_term("Cafe\u{301}")
                    .add_term("Caf\u{e9}")
                    .build(),
            )
            .build();
        let compiled = Compiler::new().compile(&document).unwrap();
        assert_eq!(compiled.baseline.keyterms, ["Caf\u{e9}"]);
    }

    #[test]
    fn phase_insertion_order_does_not_change_serialized_output() {
        let forward = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
            .phase("alpha", PhaseDefinition::default())
            .phase("beta", PhaseDefinition::default())
            .build();
        let reverse = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
            .phase("beta", PhaseDefinition::default())
            .phase("alpha", PhaseDefinition::default())
            .build();
        let forward = Compiler::new().compile(&forward).unwrap();
        let reverse = Compiler::new().compile(&reverse).unwrap();
        assert_eq!(
            serde_json::to_vec(&forward).unwrap(),
            serde_json::to_vec(&reverse).unwrap()
        );
    }

    #[test]
    fn no_op_vocabulary_declarations_preserve_inherited_provenance() {
        let document = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
            .phase("empty", PhaseDefinition::default())
            .build();
        let compiled = Compiler::new().compile(&document).unwrap();
        assert_eq!(
            compiled
                .explain("empty")
                .unwrap()
                .keyterms
                .provenance
                .iter()
                .map(|entry| &entry.source)
                .collect::<Vec<_>>(),
            [&ProvenanceSource::ProviderDefault]
        );
    }

    #[test]
    fn vocabulary_merges_retain_each_contributing_layer() {
        let document = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
            .baseline_vocabulary(VocabularyBuilder::new().add_term("Acme").build())
            .phase(
                "account",
                crate::PhaseBuilder::new()
                    .vocabulary(VocabularyBuilder::new().add_term("account number").build())
                    .build(),
            )
            .build();
        let compiled = Compiler::new().compile(&document).unwrap();
        let sources: Vec<_> = compiled
            .explain("account")
            .unwrap()
            .keyterms
            .provenance
            .iter()
            .map(|entry| &entry.source)
            .collect();
        assert!(sources.contains(&&ProvenanceSource::ProviderDefault));
        assert!(sources.contains(&&ProvenanceSource::SessionVocabulary));
        assert!(sources.contains(&&ProvenanceSource::PhaseVocabulary {
            id: "account".to_owned()
        }));
    }

    proptest! {
        #[test]
        fn valid_eot_thresholds_round_trip(value in 0.5f64..=0.9f64) {
            let document = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
                .baseline_overrides(ListenOverrides {
                    eot_threshold: OverrideValue::Value(value),
                    eager_eot_threshold: OverrideValue::Inherit,
                    eot_timeout_ms: OverrideValue::Inherit,
                })
                .build();
            let compiled = Compiler::new().compile(&document).unwrap();
            prop_assert_eq!(compiled.baseline.eot_threshold, value);
        }

        #[test]
        fn vocabulary_merge_is_order_independent(
            terms in prop::collection::vec(("[a-z]{1,12}", 0u8..=100), 0..40)
        ) {
            let mut forward = VocabularyBuilder::new();
            for (term, priority) in &terms {
                forward = forward.add_with_priority(term, *priority);
            }
            let mut reverse = VocabularyBuilder::new();
            for (term, priority) in terms.iter().rev() {
                reverse = reverse.add_with_priority(term, *priority);
            }
            let first = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
                .baseline_vocabulary(forward.build())
                .build();
            let second = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
                .baseline_vocabulary(reverse.build())
                .build();
            let first = Compiler::new().compile(&first).unwrap();
            let second = Compiler::new().compile(&second).unwrap();
            prop_assert_eq!(first.baseline.keyterms, second.baseline.keyterms);
        }

        #[test]
        fn profile_cycles_of_any_supported_test_size_are_detected(size in 2usize..12) {
            let mut builder = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn);
            for index in 0..size {
                builder = builder.profile(
                    format!("profile_{index}"),
                    ProfileBuilder::new()
                        .extends(format!("profile_{}", (index + 1) % size))
                        .build(),
                );
            }
            let failure = Compiler::new().compile(&builder.build()).unwrap_err();
            prop_assert!(failure
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "PROFILE_INHERITANCE_CYCLE"));
        }
    }
}
