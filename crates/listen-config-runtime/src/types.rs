use std::time::{Duration, Instant};

use listen_config_core::{CanonicalListenConfig, ContextSlotHandle, PhaseHandle};
use listen_config_deepgram::{
    AdapterError, ControlArtifact, ControlArtifactRef, InitialListenArtifact,
    InitialListenArtifactRef,
};
use thiserror::Error;

pub const DEFAULT_ACKNOWLEDGEMENT_TIMEOUT: Duration = Duration::from_secs(5);
pub const UPDATE_LISTEN_UNSUPPORTED_FIELDS_CHANGED: &str =
    "UPDATE_LISTEN_UNSUPPORTED_FIELDS_CHANGED";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimeOptions {
    pub(crate) acknowledgement_timeout: Duration,
}

impl RuntimeOptions {
    /// Sets the provider acknowledgement timeout.
    pub fn with_acknowledgement_timeout(mut self, value: Duration) -> Self {
        self.acknowledgement_timeout = value;
        self
    }

    /// Returns the configured provider acknowledgement timeout.
    pub fn acknowledgement_timeout(&self) -> Duration {
        self.acknowledgement_timeout
    }
}

impl Default for RuntimeOptions {
    fn default() -> Self {
        Self {
            acknowledgement_timeout: DEFAULT_ACKNOWLEDGEMENT_TIMEOUT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ListenTarget {
    Baseline,
    Phase(PhaseHandle),
    Generated(GeneratedTargetHandle),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GeneratedTargetHandle {
    pub slot: u8,
    pub generation: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextGeneration {
    pub slot: ContextSlotHandle,
    pub generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeneratedTargetExplanation {
    pub base: ListenTarget,
    pub context: Vec<ContextGeneration>,
    pub language_lock: Option<String>,
    pub excluded_terms: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GeneratedTarget {
    pub config: CanonicalListenConfig,
    pub explanation: GeneratedTargetExplanation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Startup {
    Unapplied,
    AlreadyApplied(ListenTarget),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
/// Opaque identifier for one provider control operation.
pub struct TransitionId(pub(crate) u64);

impl TransitionId {
    /// Returns the stable numeric representation for logs and foreign-function bindings.
    pub const fn get(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
/// Opaque generation identifying one Deepgram connection.
pub struct ConnectionEpoch(pub(crate) u64);

impl ConnectionEpoch {
    /// Returns the stable numeric representation for logs and foreign-function bindings.
    pub const fn get(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationKind {
    Initial,
    Transition,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingOperation {
    pub transition_id: TransitionId,
    pub connection_epoch: ConnectionEpoch,
    pub kind: OperationKind,
    pub target: ListenTarget,
    pub deadline: Instant,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SessionArtifact {
    Initial(InitialListenArtifact),
    Control(ControlArtifact),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionAction {
    pub transition_id: TransitionId,
    pub connection_epoch: ConnectionEpoch,
    pub target: ListenTarget,
    pub deadline: Instant,
    pub artifact: SessionArtifact,
}

#[derive(Debug)]
pub enum PreparedSessionArtifact<'a> {
    Initial(InitialListenArtifactRef<'a>),
    Control(ControlArtifactRef<'a>),
}

#[derive(Debug)]
pub struct PreparedSessionAction<'a> {
    pub transition_id: TransitionId,
    pub connection_epoch: ConnectionEpoch,
    pub target: ListenTarget,
    pub artifact: PreparedSessionArtifact<'a>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmissionDisposition {
    Accepted,
    NotAccepted,
    PossiblySent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmissionOutcome {
    NoAction,
    Accepted {
        transition_id: TransitionId,
        target: ListenTarget,
        deadline: Instant,
    },
    NotAccepted {
        transition_id: TransitionId,
        target: ListenTarget,
    },
    ReconnectRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EchoField {
    EotThreshold,
    EagerEotThreshold,
    EotTimeoutMs,
    Keyterms,
    LanguageHints,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportFailureKind {
    Disconnected,
    WriteFailed,
    BackpressureTimeout,
    ProtocolError,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportFailure {
    pub kind: TransportFailureKind,
    pub message: Option<String>,
}

impl TransportFailure {
    pub fn new(kind: TransportFailureKind) -> Self {
        Self {
            kind,
            message: None,
        }
    }

    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReconnectReason {
    AcknowledgementTimeout {
        transition_id: TransitionId,
        target: ListenTarget,
    },
    TransportLost(TransportFailure),
    InitialConfigurationRejected {
        code: Option<String>,
        description: Option<String>,
    },
    FluxEchoMismatch {
        target: ListenTarget,
        fields: Vec<EchoField>,
    },
    ProviderFatal {
        code: Option<String>,
        description: Option<String>,
    },
    AmbiguousSubmission {
        transition_id: TransitionId,
        target: ListenTarget,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionState {
    Ready {
        applied: Option<ListenTarget>,
    },
    AwaitingAcknowledgement {
        applied: Option<ListenTarget>,
        pending: PendingOperation,
    },
    NeedsReconnect {
        reason: ReconnectReason,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStatus {
    Ready,
    AwaitingAcknowledgement,
    NeedsReconnect,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSnapshot {
    pub status: SessionStatus,
    pub connection_epoch: ConnectionEpoch,
    pub applied: Option<ListenTarget>,
    pub desired: ListenTarget,
    pub pending: Option<PendingOperation>,
    pub reconnect_reason: Option<ReconnectReason>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestOutcome {
    AlreadyDesired {
        target: ListenTarget,
    },
    Accepted {
        target: ListenTarget,
        superseded: ListenTarget,
    },
    AppliedLocally {
        target: ListenTarget,
        superseded: ListenTarget,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventOutcome {
    IgnoredStaleEpoch {
        event_epoch: ConnectionEpoch,
        current_epoch: ConnectionEpoch,
    },
    IgnoredUnexpected,
    Acknowledged {
        applied: ListenTarget,
        desired: ListenTarget,
        follow_up_required: bool,
    },
    Rejected {
        rejected: ListenTarget,
        applied: ListenTarget,
        desired: ListenTarget,
        code: Option<String>,
        description: Option<String>,
        follow_up_required: bool,
    },
    ReconnectRequired {
        reason: ReconnectReason,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeoutOutcome {
    IgnoredStale,
    NotDue { deadline: Instant },
    ReconnectRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportOutcome {
    IgnoredStaleEpoch,
    ReconnectRequired,
}

#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error("acknowledgement timeout must be greater than zero")]
    ZeroAcknowledgementTimeout,
    #[error("unknown phase {0:?}")]
    UnknownPhase(String),
    #[error("phase handle {0:?} is not present in the compiled policy")]
    InvalidPhaseHandle(PhaseHandle),
    #[error("generated target handle {0:?} is not valid for this session")]
    InvalidGeneratedTarget(GeneratedTargetHandle),
    #[error("generated targets must be based on baseline or a compiled phase")]
    InvalidGeneratedBase,
    #[error("generated target model or eager-EOT presence does not match the session")]
    InvalidGeneratedConfiguration,
    #[error("the four-slot generated target arena has no reclaimable slot")]
    GeneratedTargetCapacity,
    #[error("generated target generation exhausted")]
    GeneratedTargetGenerationExhausted,
    #[error("the session requires a new provider connection")]
    ReconnectRequired,
    #[error("transition identifier exhausted")]
    TransitionIdExhausted,
    #[error("connection epoch exhausted")]
    ConnectionEpochExhausted,
    #[error("acknowledgement deadline overflowed Instant")]
    DeadlineOverflow,
    #[error("transition {0:?} is not the pending operation")]
    PendingTransitionMismatch(TransitionId),
    #[error(transparent)]
    Adapter(#[from] AdapterError),
}
