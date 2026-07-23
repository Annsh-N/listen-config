use std::time::{Duration, Instant};

use listen_config_core::ProviderKind;
use listen_config_deepgram::{QueryPair, VoiceAgentListenRef};
use listen_config_runtime::{
    ConnectionEpoch, EventOutcome, ListenTarget, SessionSnapshot, TransitionId, TransportFailure,
};
use listen_config_trigger::{
    DecisionOutcome, SelectionFingerprint, TriggerDeadline, TriggerError, TriggerInput,
};
use thiserror::Error;

pub const DEFAULT_CONTROL_SUBMISSION_BUDGET: Duration = Duration::from_millis(100);
pub const DEFAULT_MAX_INBOUND_TEXT_BYTES: usize = 1024 * 1024;
pub const DEFAULT_MAX_TRANSCRIPT_BYTES: usize = 64 * 1024;
pub const DEFAULT_MAX_CONTROL_JSON_BYTES: usize = 64 * 1024;
pub const DEFAULT_MAX_RAW_QUERY_BYTES: usize = 8 * 1024;
pub const DEFAULT_MAX_RUNTIME_TERM_BYTES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// Resource and backpressure limits enforced by [`crate::RealtimeDriver`].
pub struct DriverOptions {
    pub(crate) control_submission_budget: Duration,
    pub(crate) max_inbound_text_bytes: usize,
    pub(crate) max_transcript_bytes: usize,
    pub(crate) max_control_json_bytes: usize,
    pub(crate) max_raw_query_bytes: usize,
    pub(crate) max_runtime_term_bytes: usize,
}

impl DriverOptions {
    /// Sets how long an unsent control barrier may block audio.
    pub fn with_control_submission_budget(mut self, value: Duration) -> Self {
        self.control_submission_budget = value;
        self
    }

    /// Sets the maximum complete provider text-frame size.
    pub fn with_max_inbound_text_bytes(mut self, value: usize) -> Self {
        self.max_inbound_text_bytes = value;
        self
    }

    /// Sets the maximum committed transcript size eligible for matching.
    pub fn with_max_transcript_bytes(mut self, value: usize) -> Self {
        self.max_transcript_bytes = value;
        self
    }

    /// Sets the maximum serialized control or Voice Agent listen fragment size.
    pub fn with_max_control_json_bytes(mut self, value: usize) -> Self {
        self.max_control_json_bytes = value;
        self
    }

    /// Sets the maximum percent-encoded Raw Flux query contribution.
    pub fn with_max_raw_query_bytes(mut self, value: usize) -> Self {
        self.max_raw_query_bytes = value;
        self
    }

    /// Sets the maximum UTF-8 byte length of one runtime vocabulary term.
    pub fn with_max_runtime_term_bytes(mut self, value: usize) -> Self {
        self.max_runtime_term_bytes = value;
        self
    }

    /// Returns the configured control-submission budget.
    pub fn control_submission_budget(&self) -> Duration {
        self.control_submission_budget
    }

    /// Returns the provider text-frame limit.
    pub fn max_inbound_text_bytes(&self) -> usize {
        self.max_inbound_text_bytes
    }

    /// Returns the committed transcript limit.
    pub fn max_transcript_bytes(&self) -> usize {
        self.max_transcript_bytes
    }

    /// Returns the serialized control JSON limit.
    pub fn max_control_json_bytes(&self) -> usize {
        self.max_control_json_bytes
    }

    /// Returns the Raw Flux query contribution limit.
    pub fn max_raw_query_bytes(&self) -> usize {
        self.max_raw_query_bytes
    }

    /// Returns the per-term UTF-8 byte limit.
    pub fn max_runtime_term_bytes(&self) -> usize {
        self.max_runtime_term_bytes
    }
}

impl Default for DriverOptions {
    fn default() -> Self {
        Self {
            control_submission_budget: DEFAULT_CONTROL_SUBMISSION_BUDGET,
            max_inbound_text_bytes: DEFAULT_MAX_INBOUND_TEXT_BYTES,
            max_transcript_bytes: DEFAULT_MAX_TRANSCRIPT_BYTES,
            max_control_json_bytes: DEFAULT_MAX_CONTROL_JSON_BYTES,
            max_raw_query_bytes: DEFAULT_MAX_RAW_QUERY_BYTES,
            max_runtime_term_bytes: DEFAULT_MAX_RUNTIME_TERM_BYTES,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
/// Immediate capacity of the host's ordered control writer.
pub enum SinkReadiness {
    Ready,
    Backpressured,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
/// Certainty with which a sink completed a command handoff.
pub enum SubmissionResult {
    Accepted,
    DefinitelyNotSent,
    PossiblySent,
}

/// Synchronous handoff to the host's single ordered control writer.
///
/// Implementations must consume, copy, or serialize all borrowed command data before `submit`
/// returns. `Accepted` means the complete command is owned by that ordered writer;
/// `DefinitelyNotSent` guarantees that no bytes or queued command escaped; `PossiblySent` covers
/// partial writes and ambiguous queue handoffs.
pub trait ControlSink {
    /// Reports whether a command can be accepted without waiting.
    fn readiness(&mut self) -> SinkReadiness;
    /// Attempts one synchronous command handoff under the guarantees above.
    fn submit(&mut self, command: DriverCommand<'_>) -> SubmissionResult;
}

#[derive(Debug)]
#[non_exhaustive]
/// Borrowed command that must be consumed before [`ControlSink::submit`] returns.
pub enum DriverCommand<'a> {
    VoiceAgentSettings {
        transition_id: TransitionId,
        epoch: ConnectionEpoch,
        listen: VoiceAgentListenRef<'a>,
    },
    ControlJson {
        transition_id: TransitionId,
        epoch: ConnectionEpoch,
        target: ListenTarget,
        json: &'a [u8],
    },
}

#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
/// Immutable provider connection setup selected for the current epoch.
pub enum ConnectionPlan {
    RawFluxV2 {
        epoch: ConnectionEpoch,
        transition_id: TransitionId,
        query_pairs: Vec<QueryPair>,
        listen_config_query_bytes: usize,
    },
    VoiceAgent {
        epoch: ConnectionEpoch,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
/// One serialized input delivered by the host application.
pub enum DriverInput<'a> {
    ProviderText {
        epoch: ConnectionEpoch,
        json: &'a str,
    },
    Trigger(TriggerInput<'a>),
    TransportLost {
        epoch: ConnectionEpoch,
        failure: &'a TransportFailure,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
/// Reason audio cannot currently be written.
pub enum BlockReason {
    TransportClosed,
    WaitingForWelcome,
    WaitingForSettingsApplied,
    ControlBackpressure,
}

#[derive(Debug, PartialEq, Eq)]
#[must_use = "an audio permit is valid for exactly one outbound audio chunk"]
pub struct AudioPermit {
    pub(crate) epoch: ConnectionEpoch,
}

impl AudioPermit {
    /// Returns the connection epoch on which the chunk may be written.
    pub fn epoch(&self) -> ConnectionEpoch {
        self.epoch
    }
}

#[derive(Debug, PartialEq, Eq)]
#[must_use = "audio must not be written unless the gate contains a permit"]
#[non_exhaustive]
/// Result of checking the control-before-audio barrier.
pub enum AudioGate {
    Allowed(AudioPermit),
    Blocked {
        reason: BlockReason,
        deadline: Option<Instant>,
    },
    ReconnectRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use = "the host must schedule the earliest returned deadline"]
#[non_exhaustive]
/// One host-scheduled monotonic deadline.
pub enum DriverDeadline {
    ControlSubmission {
        at: Instant,
    },
    Acknowledgement {
        transition_id: TransitionId,
        at: Instant,
    },
    Trigger(TriggerDeadline),
}

impl DriverDeadline {
    pub fn at(self) -> Instant {
        match self {
            Self::ControlSubmission { at } | Self::Acknowledgement { at, .. } => at,
            Self::Trigger(deadline) => deadline.at,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
/// Result of processing the input itself, independent of control submission.
pub enum DriverInputEvent {
    Unchanged,
    TransportOpened,
    SelectionProcessed,
    ProviderAcknowledged,
    ProviderRejected,
    InputIgnored,
    ReconnectRequired,
}

impl DriverInputEvent {
    /// Returns a stable machine-readable code for logs and language bindings.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Unchanged => "UNCHANGED",
            Self::TransportOpened => "TRANSPORT_OPENED",
            Self::SelectionProcessed => "SELECTION_PROCESSED",
            Self::ProviderAcknowledged => "PROVIDER_ACKNOWLEDGED",
            Self::ProviderRejected => "PROVIDER_REJECTED",
            Self::InputIgnored => "INPUT_IGNORED",
            Self::ReconnectRequired => "RECONNECT_REQUIRED",
        }
    }
}

/// Result of attempting to reconcile and submit provider control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DriverControlEvent {
    Unchanged,
    Submitted,
    Backpressured,
    SelectionSuppressed,
    ReconnectRequired,
}

impl DriverControlEvent {
    /// Returns a stable machine-readable code for logs and language bindings.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Unchanged => "UNCHANGED",
            Self::Submitted => "SUBMITTED",
            Self::Backpressured => "BACKPRESSURED",
            Self::SelectionSuppressed => "SELECTION_SUPPRESSED",
            Self::ReconnectRequired => "RECONNECT_REQUIRED",
        }
    }
}

#[derive(Debug)]
#[must_use = "driver outcomes contain deadlines and control handoff results"]
#[non_exhaustive]
pub struct DriverOutcome {
    /// Input-processing result.
    pub input: DriverInputEvent,
    /// Independent control reconciliation and handoff result.
    pub control: DriverControlEvent,
    /// Trigger-engine decision, when the input evaluated automation.
    pub decision: Option<DecisionOutcome>,
    /// Provider acknowledgement or rejection detail, when applicable.
    pub provider: Option<EventOutcome>,
    /// Earliest deadline after all state changes in this call.
    pub deadline: Option<DriverDeadline>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
/// Driver view of the host transport lifecycle.
pub enum TransportStatus {
    Closed,
    Opening,
    Open,
    NeedsReconnect,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
/// Read-only operational state for diagnostics and integration tests.
pub struct DriverSnapshot {
    pub provider: ProviderKind,
    pub transport: TransportStatus,
    pub epoch: ConnectionEpoch,
    pub voice_welcome_received: bool,
    pub blocked_since: Option<Instant>,
    pub runtime: SessionSnapshot,
    pub suppressed_groups: usize,
    pub manual_selection_suppressed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RejectedSelection {
    pub fingerprint: SelectionFingerprint,
}

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum DriverError {
    #[error("driver option {0} must be greater than zero")]
    InvalidOption(&'static str),
    #[error("a connection is already opening or open")]
    ConnectionAlreadyActive,
    #[error("transport epoch {event:?} does not match current epoch {current:?}")]
    StaleEpoch {
        event: ConnectionEpoch,
        current: ConnectionEpoch,
    },
    #[error("transport must be opened before this operation")]
    TransportNotOpen,
    #[error("provider input sequence exhausted")]
    InputSequenceExhausted,
    #[error("provider text frame has {actual} bytes, exceeding the {maximum}-byte limit")]
    InboundFrameTooLarge { actual: usize, maximum: usize },
    #[error("committed transcript has {actual} bytes, exceeding the {maximum}-byte limit")]
    TranscriptTooLarge { actual: usize, maximum: usize },
    #[error("runtime term has {actual} bytes, exceeding the {maximum}-byte limit")]
    RuntimeTermTooLarge { actual: usize, maximum: usize },
    #[error(
        "Listen Config query contribution has {actual} bytes, exceeding the {maximum}-byte limit"
    )]
    RawQueryTooLarge { actual: usize, maximum: usize },
    #[error("provider control frame could not be encoded: {0}")]
    Wire(#[from] listen_config_deepgram::WireEncodeError),
    #[error("unexpected initial artifact for the configured provider")]
    UnexpectedInitialArtifact,
    #[error("initial configuration was rejected and no fallback target is available")]
    NoViableInitialTarget,
    #[error(transparent)]
    Parse(#[from] listen_config_deepgram::ControlEventParseError),
    #[error(transparent)]
    Runtime(#[from] listen_config_runtime::RuntimeError),
    #[error(transparent)]
    Trigger(#[from] TriggerError),
    #[error(transparent)]
    TriggerPlan(#[from] listen_config_trigger::TriggerPlanError),
    #[error(transparent)]
    Adapter(#[from] listen_config_deepgram::AdapterError),
}

impl DriverError {
    /// Returns a stable machine-readable category for language bindings and metrics.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidOption(_) => "INVALID_OPTION",
            Self::ConnectionAlreadyActive => "CONNECTION_ALREADY_ACTIVE",
            Self::StaleEpoch { .. } => "STALE_EPOCH",
            Self::TransportNotOpen => "TRANSPORT_NOT_OPEN",
            Self::InputSequenceExhausted => "INPUT_SEQUENCE_EXHAUSTED",
            Self::InboundFrameTooLarge { .. } => "INBOUND_FRAME_TOO_LARGE",
            Self::TranscriptTooLarge { .. } => "TRANSCRIPT_TOO_LARGE",
            Self::RuntimeTermTooLarge { .. } => "RUNTIME_TERM_TOO_LARGE",
            Self::RawQueryTooLarge { .. } => "RAW_QUERY_TOO_LARGE",
            Self::Wire(_) => "WIRE_ENCODE_ERROR",
            Self::UnexpectedInitialArtifact => "UNEXPECTED_INITIAL_ARTIFACT",
            Self::NoViableInitialTarget => "NO_VIABLE_INITIAL_TARGET",
            Self::Parse(_) => "PROVIDER_PARSE_ERROR",
            Self::Runtime(_) => "RUNTIME_ERROR",
            Self::Trigger(_) => "TRIGGER_ERROR",
            Self::TriggerPlan(_) => "TRIGGER_PLAN_ERROR",
            Self::Adapter(_) => "ADAPTER_ERROR",
        }
    }
}

pub(crate) fn unchanged(deadline: Option<DriverDeadline>) -> DriverOutcome {
    DriverOutcome {
        input: DriverInputEvent::Unchanged,
        control: DriverControlEvent::Unchanged,
        decision: None,
        provider: None,
        deadline,
    }
}
