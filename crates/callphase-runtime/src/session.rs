use std::sync::Arc;
use std::time::Instant;

use callphase_core::{CanonicalListenConfig, CompiledPolicy, ProviderKind};
use callphase_deepgram::{
    ProviderControlEvent, ProviderFatalError, RawFluxConfigureFailure, RawFluxConfigureSuccess,
    VoiceAgentWarning, compile_initial_for, compile_transition,
};

use crate::{
    ConnectionEpoch, EchoField, EventOutcome, ListenTarget, OperationKind, PendingOperation,
    ReconnectReason, RequestOutcome, RuntimeError, RuntimeOptions, SessionAction, SessionArtifact,
    SessionSnapshot, SessionState, SessionStatus, Startup, TimeoutOutcome, TransitionId,
    TransportFailure, TransportOutcome, UPDATE_LISTEN_UNSUPPORTED_FIELDS_CHANGED,
};

/// Desired-state controller for one Deepgram connection.
pub struct RuntimeSession {
    policy: Arc<CompiledPolicy>,
    state: SessionState,
    desired: ListenTarget,
    connection_epoch: ConnectionEpoch,
    next_transition_id: u64,
    options: RuntimeOptions,
}

impl RuntimeSession {
    pub fn new(policy: Arc<CompiledPolicy>) -> Self {
        Self::with_startup(policy, Startup::Unapplied, RuntimeOptions::default())
            .expect("default runtime options and baseline are valid")
    }

    pub fn with_options(
        policy: Arc<CompiledPolicy>,
        options: RuntimeOptions,
    ) -> Result<Self, RuntimeError> {
        Self::with_startup(policy, Startup::Unapplied, options)
    }

    pub fn with_startup(
        policy: Arc<CompiledPolicy>,
        startup: Startup,
        options: RuntimeOptions,
    ) -> Result<Self, RuntimeError> {
        if options.acknowledgement_timeout.is_zero() {
            return Err(RuntimeError::ZeroAcknowledgementTimeout);
        }
        let (applied, desired) = match startup {
            Startup::Unapplied => (None, ListenTarget::Baseline),
            Startup::AlreadyApplied(target) => {
                validate_target(&policy, target)?;
                (Some(target), target)
            }
        };
        Ok(Self {
            policy,
            state: SessionState::Ready { applied },
            desired,
            connection_epoch: ConnectionEpoch(1),
            next_transition_id: 1,
            options,
        })
    }

    pub fn policy(&self) -> &Arc<CompiledPolicy> {
        &self.policy
    }

    pub fn state(&self) -> &SessionState {
        &self.state
    }

    pub fn desired(&self) -> ListenTarget {
        self.desired
    }

    pub fn connection_epoch(&self) -> ConnectionEpoch {
        self.connection_epoch
    }

    pub fn request_phase(&mut self, id: &str) -> Result<RequestOutcome, RuntimeError> {
        let handle = self
            .policy
            .phase_handle(id)
            .ok_or_else(|| RuntimeError::UnknownPhase(id.to_owned()))?;
        self.request_target(ListenTarget::Phase(handle))
    }

    pub fn request_handle(
        &mut self,
        handle: callphase_core::PhaseHandle,
    ) -> Result<RequestOutcome, RuntimeError> {
        self.request_target(ListenTarget::Phase(handle))
    }

    pub fn request_baseline(&mut self) -> Result<RequestOutcome, RuntimeError> {
        self.request_target(ListenTarget::Baseline)
    }

    pub fn request_target(&mut self, target: ListenTarget) -> Result<RequestOutcome, RuntimeError> {
        validate_target(&self.policy, target)?;
        if self.desired == target {
            return Ok(RequestOutcome::AlreadyDesired { target });
        }

        let superseded = self.desired;
        self.desired = target;
        let applied = match self.state {
            SessionState::Ready { applied } => applied,
            SessionState::AwaitingAcknowledgement { .. } | SessionState::NeedsReconnect { .. } => {
                None
            }
        };
        if let Some(applied) = applied
            && self.config_for(applied) == self.config_for(target)
        {
            self.state = SessionState::Ready {
                applied: Some(target),
            };
            return Ok(RequestOutcome::AppliedLocally { target, superseded });
        }

        Ok(RequestOutcome::Accepted { target, superseded })
    }

    /// Reserves and returns the next provider artifact, if one is needed.
    ///
    /// The caller must either attempt delivery or call `cancel_unsent`. A write that may have
    /// reached the transport must instead be reported with `transport_lost`.
    pub fn next_action(&mut self, now: Instant) -> Result<Option<SessionAction>, RuntimeError> {
        let applied = match &self.state {
            SessionState::Ready { applied } => *applied,
            SessionState::AwaitingAcknowledgement { .. } => return Ok(None),
            SessionState::NeedsReconnect { .. } => {
                return Err(RuntimeError::ReconnectRequired);
            }
        };

        let artifact = match applied {
            None => SessionArtifact::Initial(compile_initial_for(
                &self.policy,
                self.config_for(self.desired),
            )?),
            Some(current) => {
                if current == self.desired {
                    return Ok(None);
                }
                let Some(artifact) = compile_transition(
                    &self.policy,
                    self.config_for(current),
                    self.config_for(self.desired),
                )?
                else {
                    self.state = SessionState::Ready {
                        applied: Some(self.desired),
                    };
                    return Ok(None);
                };
                SessionArtifact::Control(artifact)
            }
        };

        let transition_id = TransitionId(self.next_transition_id);
        self.next_transition_id = self
            .next_transition_id
            .checked_add(1)
            .ok_or(RuntimeError::TransitionIdExhausted)?;
        let deadline = now
            .checked_add(self.options.acknowledgement_timeout)
            .ok_or(RuntimeError::DeadlineOverflow)?;
        let pending = PendingOperation {
            transition_id,
            connection_epoch: self.connection_epoch,
            kind: if applied.is_some() {
                OperationKind::Transition
            } else {
                OperationKind::Initial
            },
            target: self.desired,
            deadline,
        };
        self.state = SessionState::AwaitingAcknowledgement { applied, pending };

        Ok(Some(SessionAction {
            transition_id,
            connection_epoch: self.connection_epoch,
            target: self.desired,
            deadline,
            artifact,
        }))
    }

    pub fn cancel_unsent(&mut self, transition_id: TransitionId) -> bool {
        let SessionState::AwaitingAcknowledgement { applied, pending } = self.state else {
            return false;
        };
        if pending.transition_id != transition_id {
            return false;
        }
        self.state = SessionState::Ready { applied };
        true
    }

    pub fn handle_provider_event(
        &mut self,
        epoch: ConnectionEpoch,
        event: ProviderControlEvent,
        now: Instant,
    ) -> EventOutcome {
        if epoch != self.connection_epoch {
            return EventOutcome::IgnoredStaleEpoch {
                event_epoch: epoch,
                current_epoch: self.connection_epoch,
            };
        }
        if let SessionState::NeedsReconnect { reason } = &self.state {
            return EventOutcome::ReconnectRequired {
                reason: reason.clone(),
            };
        }
        if let SessionState::AwaitingAcknowledgement { pending, .. } = &self.state
            && now >= pending.deadline
        {
            let reason = ReconnectReason::AcknowledgementTimeout {
                transition_id: pending.transition_id,
                target: pending.target,
            };
            self.state = SessionState::NeedsReconnect {
                reason: reason.clone(),
            };
            return EventOutcome::ReconnectRequired { reason };
        }

        match event {
            ProviderControlEvent::RawFluxFatal(error)
                if self.policy.provider == ProviderKind::RawFluxV2 =>
            {
                self.provider_fatal(error)
            }
            ProviderControlEvent::VoiceAgentFatal(error)
                if self.policy.provider == ProviderKind::VoiceAgent =>
            {
                self.provider_fatal(error)
            }
            ProviderControlEvent::RawFluxFatal(_) | ProviderControlEvent::VoiceAgentFatal(_) => {
                EventOutcome::IgnoredUnexpected
            }
            ProviderControlEvent::RawFluxConnected(_) => {
                if self.policy.provider == ProviderKind::RawFluxV2 {
                    self.acknowledge_simple(OperationKind::Initial)
                } else {
                    EventOutcome::IgnoredUnexpected
                }
            }
            ProviderControlEvent::RawFluxConfigureSuccess(success) => {
                if self.policy.provider == ProviderKind::RawFluxV2 {
                    self.acknowledge_flux(success)
                } else {
                    EventOutcome::IgnoredUnexpected
                }
            }
            ProviderControlEvent::RawFluxConfigureFailure(failure) => {
                if self.policy.provider == ProviderKind::RawFluxV2 {
                    self.reject(OperationKind::Transition, failure)
                } else {
                    EventOutcome::IgnoredUnexpected
                }
            }
            ProviderControlEvent::VoiceAgentSettingsApplied => {
                if self.policy.provider == ProviderKind::VoiceAgent {
                    self.acknowledge_simple(OperationKind::Initial)
                } else {
                    EventOutcome::IgnoredUnexpected
                }
            }
            ProviderControlEvent::VoiceAgentListenUpdated => {
                if self.policy.provider == ProviderKind::VoiceAgent {
                    self.acknowledge_simple(OperationKind::Transition)
                } else {
                    EventOutcome::IgnoredUnexpected
                }
            }
            ProviderControlEvent::VoiceAgentWarning(warning) => {
                if self.policy.provider == ProviderKind::VoiceAgent
                    && warning.code == UPDATE_LISTEN_UNSUPPORTED_FIELDS_CHANGED
                {
                    self.reject_voice(OperationKind::Transition, warning)
                } else {
                    EventOutcome::IgnoredUnexpected
                }
            }
            _ => EventOutcome::IgnoredUnexpected,
        }
    }

    pub fn handle_timeout(&mut self, transition_id: TransitionId, now: Instant) -> TimeoutOutcome {
        let SessionState::AwaitingAcknowledgement { pending, .. } = &self.state else {
            return TimeoutOutcome::IgnoredStale;
        };
        if pending.transition_id != transition_id {
            return TimeoutOutcome::IgnoredStale;
        }
        if now < pending.deadline {
            return TimeoutOutcome::NotDue {
                deadline: pending.deadline,
            };
        }
        let reason = ReconnectReason::AcknowledgementTimeout {
            transition_id,
            target: pending.target,
        };
        self.state = SessionState::NeedsReconnect { reason };
        TimeoutOutcome::ReconnectRequired
    }

    pub fn transport_lost(
        &mut self,
        epoch: ConnectionEpoch,
        failure: TransportFailure,
    ) -> TransportOutcome {
        if epoch != self.connection_epoch {
            return TransportOutcome::IgnoredStaleEpoch;
        }
        if matches!(self.state, SessionState::NeedsReconnect { .. }) {
            return TransportOutcome::ReconnectRequired;
        }
        self.state = SessionState::NeedsReconnect {
            reason: ReconnectReason::TransportLost(failure),
        };
        TransportOutcome::ReconnectRequired
    }

    pub fn restart_connection(&mut self) -> Result<ConnectionEpoch, RuntimeError> {
        let next = self
            .connection_epoch
            .0
            .checked_add(1)
            .ok_or(RuntimeError::ConnectionEpochExhausted)?;
        self.connection_epoch = ConnectionEpoch(next);
        self.state = SessionState::Ready { applied: None };
        Ok(self.connection_epoch)
    }

    pub fn deadline(&self) -> Option<(TransitionId, Instant)> {
        match &self.state {
            SessionState::AwaitingAcknowledgement { pending, .. } => {
                Some((pending.transition_id, pending.deadline))
            }
            SessionState::Ready { .. } | SessionState::NeedsReconnect { .. } => None,
        }
    }

    pub fn snapshot(&self) -> SessionSnapshot {
        match &self.state {
            SessionState::Ready { applied } => SessionSnapshot {
                status: SessionStatus::Ready,
                connection_epoch: self.connection_epoch,
                applied: *applied,
                desired: self.desired,
                pending: None,
                reconnect_reason: None,
            },
            SessionState::AwaitingAcknowledgement { applied, pending } => SessionSnapshot {
                status: SessionStatus::AwaitingAcknowledgement,
                connection_epoch: self.connection_epoch,
                applied: *applied,
                desired: self.desired,
                pending: Some(*pending),
                reconnect_reason: None,
            },
            SessionState::NeedsReconnect { reason } => SessionSnapshot {
                status: SessionStatus::NeedsReconnect,
                connection_epoch: self.connection_epoch,
                applied: None,
                desired: self.desired,
                pending: None,
                reconnect_reason: Some(reason.clone()),
            },
        }
    }

    fn config_for(&self, target: ListenTarget) -> &CanonicalListenConfig {
        match target {
            ListenTarget::Baseline => &self.policy.baseline,
            ListenTarget::Phase(handle) => {
                &self
                    .policy
                    .phase_by_handle(handle)
                    .expect("runtime targets are validated")
                    .desired
            }
        }
    }

    fn acknowledge_simple(&mut self, expected_kind: OperationKind) -> EventOutcome {
        let SessionState::AwaitingAcknowledgement { pending, .. } = self.state else {
            return EventOutcome::IgnoredUnexpected;
        };
        if pending.kind != expected_kind {
            return EventOutcome::IgnoredUnexpected;
        }
        self.complete_success(pending.target)
    }

    fn acknowledge_flux(&mut self, success: RawFluxConfigureSuccess) -> EventOutcome {
        let SessionState::AwaitingAcknowledgement { pending, .. } = self.state else {
            return EventOutcome::IgnoredUnexpected;
        };
        if pending.kind != OperationKind::Transition {
            return EventOutcome::IgnoredUnexpected;
        }
        let expected = self.config_for(pending.target);
        let mut fields = Vec::new();
        if success.thresholds.eot_threshold != expected.eot_threshold {
            fields.push(EchoField::EotThreshold);
        }
        if success.thresholds.eager_eot_threshold != expected.eager_eot_threshold {
            fields.push(EchoField::EagerEotThreshold);
        }
        if success.thresholds.eot_timeout_ms != expected.eot_timeout_ms {
            fields.push(EchoField::EotTimeoutMs);
        }
        if success.keyterms != expected.keyterms {
            fields.push(EchoField::Keyterms);
        }
        if success.language_hints != expected.language_hints {
            fields.push(EchoField::LanguageHints);
        }
        if !fields.is_empty() {
            let reason = ReconnectReason::FluxEchoMismatch {
                target: pending.target,
                fields,
            };
            self.state = SessionState::NeedsReconnect {
                reason: reason.clone(),
            };
            return EventOutcome::ReconnectRequired { reason };
        }
        self.complete_success(pending.target)
    }

    fn complete_success(&mut self, target: ListenTarget) -> EventOutcome {
        let mut applied = target;
        if self.config_for(target) == self.config_for(self.desired) {
            applied = self.desired;
        }
        let follow_up_required = self.config_for(applied) != self.config_for(self.desired);
        self.state = SessionState::Ready {
            applied: Some(applied),
        };
        EventOutcome::Acknowledged {
            applied,
            desired: self.desired,
            follow_up_required,
        }
    }

    fn reject(
        &mut self,
        expected_kind: OperationKind,
        failure: RawFluxConfigureFailure,
    ) -> EventOutcome {
        self.complete_rejection(expected_kind, failure.code, failure.description)
    }

    fn reject_voice(
        &mut self,
        expected_kind: OperationKind,
        warning: VoiceAgentWarning,
    ) -> EventOutcome {
        self.complete_rejection(expected_kind, Some(warning.code), warning.description)
    }

    fn complete_rejection(
        &mut self,
        expected_kind: OperationKind,
        code: Option<String>,
        description: Option<String>,
    ) -> EventOutcome {
        let SessionState::AwaitingAcknowledgement { applied, pending } = self.state else {
            return EventOutcome::IgnoredUnexpected;
        };
        if pending.kind != expected_kind {
            return EventOutcome::IgnoredUnexpected;
        }
        let Some(applied) = applied else {
            let reason = ReconnectReason::InitialConfigurationRejected { code, description };
            self.state = SessionState::NeedsReconnect {
                reason: reason.clone(),
            };
            return EventOutcome::ReconnectRequired { reason };
        };

        if self.desired == pending.target {
            self.desired = applied;
        }
        let follow_up_required = self.config_for(applied) != self.config_for(self.desired);
        self.state = SessionState::Ready {
            applied: Some(applied),
        };
        EventOutcome::Rejected {
            rejected: pending.target,
            applied,
            desired: self.desired,
            code,
            description,
            follow_up_required,
        }
    }

    fn provider_fatal(&mut self, error: ProviderFatalError) -> EventOutcome {
        let reason = ReconnectReason::ProviderFatal {
            code: error.code,
            description: error.description,
        };
        self.state = SessionState::NeedsReconnect {
            reason: reason.clone(),
        };
        EventOutcome::ReconnectRequired { reason }
    }
}

fn validate_target(policy: &CompiledPolicy, target: ListenTarget) -> Result<(), RuntimeError> {
    match target {
        ListenTarget::Baseline => Ok(()),
        ListenTarget::Phase(handle) if policy.phase_by_handle(handle).is_some() => Ok(()),
        ListenTarget::Phase(handle) => Err(RuntimeError::InvalidPhaseHandle(handle)),
    }
}
