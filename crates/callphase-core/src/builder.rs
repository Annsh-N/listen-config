use crate::{
    BaselineDefinition, LanguagePolicy, ListenOverrides, Model, OverrideKeyword, OverrideValue,
    PhaseDefinition, PolicyDocument, PrioritizedTerm, ProfileDefinition, ProviderKind,
    SessionDefinition, TermDefinition, VocabularyDeclaration, VocabularyMode, VocabularyOverflow,
    VocabularyPackDefinition,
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

    pub fn build(self) -> PhaseDefinition {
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
