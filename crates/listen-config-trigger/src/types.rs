use std::time::Instant;

use listen_config_core::{
    AttributeValue, CompiledRuleLifetime, CompiledTarget, ContextSlotHandle, EventHandle,
    GroupHandle, RuleHandle, TranscriptSpeaker,
};
use listen_config_runtime::{ListenTarget, RequestOutcome, RuntimeError};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InputSequence(pub u64);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AttributeValueRef<'a> {
    String(&'a str),
    Integer(i64),
    Boolean(bool),
}

impl AttributeValueRef<'_> {
    pub(crate) fn equals_owned(self, value: &AttributeValue) -> bool {
        match (self, value) {
            (Self::String(left), AttributeValue::String(right)) => left == right,
            (Self::Integer(left), AttributeValue::Integer(right)) => left == *right,
            (Self::Boolean(left), AttributeValue::Boolean(right)) => left == *right,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EventAttribute<'a> {
    pub name: &'a str,
    pub value: AttributeValueRef<'a>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ApplicationEvent<'a> {
    pub event: EventHandle,
    pub attributes: &'a [EventAttribute<'a>],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommittedTranscript<'a> {
    pub speaker: TranscriptSpeaker,
    pub text: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnSignal {
    UserStarted,
    UserEnded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LanguageObservation<'a> {
    pub languages: &'a [&'a str],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TriggerInput<'a> {
    ApplicationEvent(ApplicationEvent<'a>),
    Transcript(CommittedTranscript<'a>),
    Turn(TurnSignal),
    Language(LanguageObservation<'a>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeTerm {
    pub value: String,
    pub priority: Option<u8>,
}

impl RuntimeTerm {
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            priority: None,
        }
    }

    pub fn with_priority(value: impl Into<String>, priority: u8) -> Self {
        Self {
            value: value.into(),
            priority: Some(priority),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecisionStatus {
    Selected,
    Unchanged,
    Conflict,
    IgnoredDuplicate,
    IgnoredOutOfOrder,
    IgnoredStaleEpoch,
    DeadlineNotDue,
    DeadlineStale,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecisionOutcome {
    pub status: DecisionStatus,
    pub previous: ListenTarget,
    pub selected: ListenTarget,
    pub winning_rule: Option<RuleHandle>,
    pub conflicting_rules: Option<(RuleHandle, RuleHandle)>,
    pub matched_rules: usize,
    pub runtime_outcome: Option<RequestOutcome>,
    pub late_for_current_turn: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecisionExplanation {
    pub sequence: Option<InputSequence>,
    pub status: DecisionStatus,
    pub source: DecisionSource,
    pub winning_rule: Option<RuleHandle>,
    pub group: Option<GroupHandle>,
    pub priority: Option<u8>,
    pub lifetime: Option<CompiledRuleLifetime>,
    pub base_target: CompiledTarget,
    pub selected: ListenTarget,
    pub matched_rules: usize,
    pub conflicting_rules: Option<(RuleHandle, RuleHandle)>,
    pub runtime_outcome: Option<RequestOutcome>,
    pub language_lock: Option<String>,
    pub context_generations: Vec<(ContextSlotHandle, u64)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecisionSource {
    Fallback,
    ManualOverride,
    ApplicationEvent,
    Transcript,
    Turn,
    Language,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TriggerDeadline {
    pub group: GroupHandle,
    pub activation_generation: u64,
    pub at: Instant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextSnapshot {
    pub slot: ContextSlotHandle,
    pub generation: u64,
    pub terms: Vec<RuntimeTerm>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextUpdateOutcome {
    pub slot: ContextSlotHandle,
    pub generation: u64,
    pub excluded_terms: Vec<String>,
    pub estimated_tokens: usize,
    pub token_limit_warning: bool,
    pub runtime_outcome: Option<RequestOutcome>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionSnapshot {
    pub selected: ListenTarget,
    pub manual_override: Option<ListenTarget>,
    pub language_lock: Option<String>,
    pub user_speaking: bool,
    pub last_sequence: Option<InputSequence>,
    pub active_groups: usize,
    pub deferred_groups: usize,
}

/// Immutable identity of the selection that produced a provider update.
///
/// The fingerprint deliberately excludes provider acknowledgement state. It changes when the
/// winning activation, manual override, runtime context, or language lock changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionFingerprint {
    pub(crate) manual_override: Option<CompiledTarget>,
    pub(crate) base_target: CompiledTarget,
    pub(crate) group: Option<GroupHandle>,
    pub(crate) winning_rule: Option<RuleHandle>,
    pub(crate) activation_generation: Option<u64>,
    pub(crate) language_lock: Option<String>,
    pub(crate) context_generations: Vec<(ContextSlotHandle, u64)>,
}

impl SelectionFingerprint {
    /// Returns the automatic rule group that owns the selection, if any.
    pub fn group(&self) -> Option<GroupHandle> {
        self.group
    }

    /// Returns whether this selection came from a manual override.
    pub fn is_manual(&self) -> bool {
        self.manual_override.is_some()
    }
}

#[derive(Debug, Error)]
pub enum TriggerError {
    #[error("event handle {0:?} is not present in the trigger plan")]
    InvalidEvent(EventHandle),
    #[error("context slot handle {0:?} is not present in the trigger plan")]
    InvalidContextSlot(ContextSlotHandle),
    #[error("group handle {0:?} is not present in the trigger plan")]
    InvalidGroup(GroupHandle),
    #[error("event attribute {name:?} is unknown or has the wrong type")]
    InvalidEventAttribute { name: String },
    #[error("event contains duplicate attribute {0:?}")]
    DuplicateEventAttribute(String),
    #[error("runtime context term is invalid: {0}")]
    InvalidContextTerm(String),
    #[error("runtime context term priority must be from 0 through 100")]
    InvalidContextPriority,
    #[error("language observation {0:?} is not a canonical BCP-47 tag")]
    InvalidLanguageObservation(String),
    #[error("runtime context slot exceeds its declared maximum of {maximum} terms")]
    ContextSlotLimit { maximum: u8 },
    #[error("runtime context generation exhausted")]
    ContextGenerationExhausted,
    #[error("runtime context preview is stale")]
    ContextPreviewStale,
    #[error("combined keyterms exceed Deepgram's 100-term limit")]
    KeytermLimit,
    #[error("trigger duration overflowed Instant")]
    DeadlineOverflow,
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}
