use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const SCHEMA_VERSION: &str = "callphase/v1";

fn default_schema_version() -> String {
    SCHEMA_VERSION.to_owned()
}

fn default_profile() -> String {
    "deepgram/default".to_owned()
}

fn default_priority() -> u8 {
    50
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PolicyDocument {
    pub schema_version: String,
    #[serde(default)]
    pub allow_experimental_profiles: bool,
    pub session: SessionDefinition,
    #[serde(default)]
    pub profiles: BTreeMap<String, ProfileDefinition>,
    #[serde(default)]
    pub vocabulary_packs: BTreeMap<String, VocabularyPackDefinition>,
    #[serde(default)]
    pub phases: BTreeMap<String, PhaseDefinition>,
}

impl PolicyDocument {
    pub fn new(session: SessionDefinition) -> Self {
        Self {
            schema_version: default_schema_version(),
            allow_experimental_profiles: false,
            session,
            profiles: BTreeMap::new(),
            vocabulary_packs: BTreeMap::new(),
            phases: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionDefinition {
    pub provider: ProviderKind,
    pub model: Model,
    pub baseline: BaselineDefinition,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BaselineDefinition {
    #[serde(default = "default_profile")]
    pub profile: String,
    #[serde(default)]
    pub vocabulary: VocabularyDeclaration,
    #[serde(default)]
    pub languages: LanguagePolicy,
    #[serde(default)]
    pub overrides: ListenOverrides,
}

impl Default for BaselineDefinition {
    fn default() -> Self {
        Self {
            profile: default_profile(),
            vocabulary: VocabularyDeclaration::default(),
            languages: LanguagePolicy::default(),
            overrides: ListenOverrides::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    RawFluxV2,
    VoiceAgent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Model {
    #[serde(rename = "flux-general-en")]
    FluxGeneralEn,
    #[serde(rename = "flux-general-multi")]
    FluxGeneralMulti,
}

impl Model {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FluxGeneralEn => "flux-general-en",
            Self::FluxGeneralMulti => "flux-general-multi",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct ProfileDefinition {
    #[serde(default)]
    pub extends: Option<String>,
    #[serde(default)]
    pub overrides: ListenOverrides,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct PhaseDefinition {
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub vocabulary: VocabularyDeclaration,
    #[serde(default)]
    pub languages: LanguagePolicy,
    #[serde(default)]
    pub overrides: ListenOverrides,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct ListenOverrides {
    #[serde(default, skip_serializing_if = "OverrideValue::is_inherit")]
    pub eot_threshold: OverrideValue<f64>,
    #[serde(default, skip_serializing_if = "OverrideValue::is_inherit")]
    pub eager_eot_threshold: OverrideValue<f64>,
    #[serde(default, skip_serializing_if = "OverrideValue::is_inherit")]
    pub eot_timeout_ms: OverrideValue<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(untagged)]
pub enum OverrideValue<T> {
    Value(T),
    Keyword(OverrideKeyword),
    #[default]
    #[serde(skip)]
    Inherit,
}

impl<T> OverrideValue<T> {
    pub fn is_inherit(&self) -> bool {
        matches!(
            self,
            Self::Inherit | Self::Keyword(OverrideKeyword::Inherit)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OverrideKeyword {
    Inherit,
    Clear,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct VocabularyPackDefinition {
    #[serde(default)]
    pub terms: Vec<TermDefinition>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum TermDefinition {
    Simple(String),
    Detailed(PrioritizedTerm),
}

impl TermDefinition {
    pub fn value(&self) -> &str {
        match self {
            Self::Simple(value) => value,
            Self::Detailed(term) => &term.value,
        }
    }

    pub fn priority(&self) -> u8 {
        match self {
            Self::Simple(_) => default_priority(),
            Self::Detailed(term) => term.priority,
        }
    }
}

impl From<&str> for TermDefinition {
    fn from(value: &str) -> Self {
        Self::Simple(value.to_owned())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PrioritizedTerm {
    pub value: String,
    #[serde(default = "default_priority")]
    pub priority: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct VocabularyDeclaration {
    #[serde(default)]
    pub mode: VocabularyMode,
    #[serde(default)]
    pub use_packs: Vec<String>,
    #[serde(default)]
    pub add: Vec<TermDefinition>,
    #[serde(default)]
    pub remove: Vec<String>,
    #[serde(default)]
    pub overflow: VocabularyOverflow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum VocabularyMode {
    #[default]
    Merge,
    Replace,
    Clear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum VocabularyOverflow {
    #[default]
    Error,
    TruncateLowestPriority,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum LanguagePolicy {
    #[default]
    Inherit,
    English,
    Auto,
    Expected {
        hints: Vec<String>,
    },
    CodeSwitching {
        hints: Vec<String>,
    },
    DetectThenLock {
        #[serde(default)]
        candidates: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LanguageStrategy {
    English,
    Auto,
    Expected,
    CodeSwitching,
    DetectThenLock { candidates: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CanonicalListenConfig {
    pub model: Model,
    pub eot_threshold: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eager_eot_threshold: Option<f64>,
    pub eot_timeout_ms: u32,
    pub keyterms: Vec<String>,
    pub language_hints: Vec<String>,
    pub language_strategy: LanguageStrategy,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
pub struct PhaseHandle(pub u32);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CompiledPhase {
    pub id: String,
    pub handle: PhaseHandle,
    pub desired: CanonicalListenConfig,
    pub explanation: ConfigExplanation,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConfigExplanation {
    pub eot_threshold: FieldExplanation,
    pub eager_eot_threshold: FieldExplanation,
    pub eot_timeout_ms: FieldExplanation,
    pub keyterms: FieldExplanation,
    pub language_hints: FieldExplanation,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FieldExplanation {
    pub value: serde_json::Value,
    pub provenance: Vec<Provenance>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub source: ProvenanceSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence: Option<Evidence>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProvenanceSource {
    ProviderDefault,
    Profile { id: String },
    SessionOverride,
    PhaseOverride { id: String },
    SessionVocabulary,
    PhaseVocabulary { id: String },
    SessionLanguage,
    PhaseLanguage { id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "level", rename_all = "snake_case", deny_unknown_fields)]
pub enum Evidence {
    Official {
        source_url: String,
        verified_on: String,
    },
    Experimental {
        rationale: String,
        source_urls: Vec<String>,
    },
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CompilationMetadata {
    pub capability_snapshot: String,
    pub deepgram_docs_verified_on: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExcludedTerm {
    pub phase_id: String,
    pub value: String,
    pub priority: u8,
}
