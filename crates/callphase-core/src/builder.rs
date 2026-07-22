use crate::{
    AutomationDefinition, BaselineDefinition, ContextSlotDefinition, EventDefinition,
    LanguagePolicy, ListenOverrides, Model, OverrideKeyword, OverrideValue, PhaseDefinition,
    PolicyDocument, PrioritizedTerm, ProfileDefinition, ProviderKind, RuleDefinition,
    RuleEffective, RuleLifetime, RuleSourceDefinition, SessionDefinition, TermDefinition,
    VocabularyDeclaration, VocabularyMode, VocabularyOverflow, VocabularyPackDefinition,
};

pub struct PolicyBuilder {
    document: PolicyDocument,
}

impl PolicyBuilder {
    pub fn new(provider: ProviderKind, model: Model) -> Self {
        Self {
            document: PolicyDocument::new(SessionDefinition {
                provider,
                model,
                baseline: BaselineDefinition::default(),
            }),
        }
    }

    pub fn allow_experimental_profiles(mut self, allow: bool) -> Self {
        self.document.allow_experimental_profiles = allow;
        self
    }

    pub fn baseline_profile(mut self, profile: impl Into<String>) -> Self {
        self.document.session.baseline.profile = profile.into();
        self
    }

    pub fn baseline_languages(mut self, languages: LanguagePolicy) -> Self {
        self.document.session.baseline.languages = languages;
        self
    }

    pub fn baseline_vocabulary(mut self, vocabulary: VocabularyDeclaration) -> Self {
        self.document.session.baseline.vocabulary = vocabulary;
        self
    }

    pub fn baseline_overrides(mut self, overrides: ListenOverrides) -> Self {
        self.document.session.baseline.overrides = overrides;
        self
    }

    pub fn profile(mut self, id: impl Into<String>, profile: ProfileDefinition) -> Self {
        self.document.profiles.insert(id.into(), profile);
        self
    }

    pub fn phase(mut self, id: impl Into<String>, phase: PhaseDefinition) -> Self {
        self.document.phases.insert(id.into(), phase);
        self
    }

    pub fn vocabulary_pack(
        mut self,
        id: impl Into<String>,
        pack: VocabularyPackDefinition,
    ) -> Self {
        self.document.vocabulary_packs.insert(id.into(), pack);
        self
    }

    pub fn automation(mut self, automation: AutomationDefinition) -> Self {
        self.document.automation = automation;
        self
    }

    pub fn build(self) -> PolicyDocument {
        self.document
    }
}

#[derive(Default)]
pub struct ProfileBuilder {
    definition: ProfileDefinition,
}

impl ProfileBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn extends(mut self, profile: impl Into<String>) -> Self {
        self.definition.extends = Some(profile.into());
        self
    }

    pub fn eot_threshold(mut self, value: f64) -> Self {
        self.definition.overrides.eot_threshold = OverrideValue::Value(value);
        self
    }

    pub fn eager_eot_threshold(mut self, value: f64) -> Self {
        self.definition.overrides.eager_eot_threshold = OverrideValue::Value(value);
        self
    }

    pub fn eot_timeout_ms(mut self, value: u32) -> Self {
        self.definition.overrides.eot_timeout_ms = OverrideValue::Value(value);
        self
    }

    pub fn clear_eager_eot_threshold(mut self) -> Self {
        self.definition.overrides.eager_eot_threshold =
            OverrideValue::Keyword(OverrideKeyword::Clear);
        self
    }

    pub fn build(self) -> ProfileDefinition {
        self.definition
    }
}

#[derive(Default)]
pub struct PhaseBuilder {
    definition: PhaseDefinition,
}

impl PhaseBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn profile(mut self, profile: impl Into<String>) -> Self {
        self.definition.profile = Some(profile.into());
        self
    }

    pub fn vocabulary(mut self, vocabulary: VocabularyDeclaration) -> Self {
        self.definition.vocabulary = vocabulary;
        self
    }

    pub fn languages(mut self, languages: LanguagePolicy) -> Self {
        self.definition.languages = languages;
        self
    }

    pub fn overrides(mut self, overrides: ListenOverrides) -> Self {
        self.definition.overrides = overrides;
        self
    }

    pub fn runtime_context_slot(mut self, id: impl Into<String>) -> Self {
        self.definition.runtime_context_slots.push(id.into());
        self
    }

    pub fn build(self) -> PhaseDefinition {
        self.definition
    }
}

#[derive(Default)]
pub struct AutomationBuilder {
    definition: AutomationDefinition,
}

impl AutomationBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn fallback(mut self, target: impl Into<String>) -> Self {
        self.definition.fallback = target.into();
        self
    }

    pub fn context_overflow(mut self, overflow: VocabularyOverflow) -> Self {
        self.definition.context_overflow = overflow;
        self
    }

    pub fn language_confirmation_turns(mut self, turns: u8) -> Self {
        self.definition.language_confirmation_turns = turns;
        self
    }

    pub fn event(mut self, id: impl Into<String>, event: EventDefinition) -> Self {
        self.definition.events.insert(id.into(), event);
        self
    }

    pub fn context_slot(mut self, id: impl Into<String>, slot: ContextSlotDefinition) -> Self {
        self.definition.context_slots.insert(id.into(), slot);
        self
    }

    pub fn rule(mut self, id: impl Into<String>, rule: RuleDefinition) -> Self {
        self.definition.rules.insert(id.into(), rule);
        self
    }

    pub fn build(self) -> AutomationDefinition {
        self.definition
    }
}

pub struct RuleBuilder {
    definition: RuleDefinition,
}

impl RuleBuilder {
    pub fn new(source: RuleSourceDefinition, target: impl Into<String>) -> Self {
        Self {
            definition: RuleDefinition {
                on: source,
                select: target.into(),
                group: "workflow".to_owned(),
                priority: 100,
                lifetime: RuleLifetime::default(),
                effective: RuleEffective::Immediate,
            },
        }
    }

    pub fn group(mut self, group: impl Into<String>) -> Self {
        self.definition.group = group.into();
        self
    }

    pub fn priority(mut self, priority: u8) -> Self {
        self.definition.priority = priority;
        self
    }

    pub fn lifetime(mut self, lifetime: RuleLifetime) -> Self {
        self.definition.lifetime = lifetime;
        self
    }

    pub fn effective(mut self, effective: RuleEffective) -> Self {
        self.definition.effective = effective;
        self
    }

    pub fn build(self) -> RuleDefinition {
        self.definition
    }
}

#[derive(Default)]
pub struct VocabularyBuilder {
    declaration: VocabularyDeclaration,
}

impl VocabularyBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn mode(mut self, mode: VocabularyMode) -> Self {
        self.declaration.mode = mode;
        self
    }

    pub fn use_pack(mut self, id: impl Into<String>) -> Self {
        self.declaration.use_packs.push(id.into());
        self
    }

    pub fn add_term(mut self, value: impl Into<String>) -> Self {
        self.declaration
            .add
            .push(TermDefinition::Simple(value.into()));
        self
    }

    pub fn add_with_priority(mut self, value: impl Into<String>, priority: u8) -> Self {
        self.declaration
            .add
            .push(TermDefinition::Detailed(PrioritizedTerm {
                value: value.into(),
                priority,
            }));
        self
    }

    pub fn remove(mut self, value: impl Into<String>) -> Self {
        self.declaration.remove.push(value.into());
        self
    }

    pub fn overflow(mut self, overflow: VocabularyOverflow) -> Self {
        self.declaration.overflow = overflow;
        self
    }

    pub fn build(self) -> VocabularyDeclaration {
        self.declaration
    }
}
