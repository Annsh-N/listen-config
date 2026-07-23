use std::sync::Arc;
use std::time::Instant;

use language_tags::LanguageTag;
use listen_config_core::{
    CanonicalListenConfig, CompiledPolicy, ContextSlotHandle, LanguageStrategy, ProviderKind,
};
use listen_config_deepgram::{
    ProviderControlEvent, ProviderFatalError, RawFluxConfigureFailure, RawFluxConfigureSuccess,
    VoiceAgentWarning, compile_initial_for, compile_initial_ref, compile_transition,
    compile_transition_ref,
};
use unicode_normalization::UnicodeNormalization;

use crate::{
    ConnectionEpoch, EchoField, EventOutcome, GeneratedTarget, GeneratedTargetHandle, ListenTarget,
    OperationKind, PendingOperation, PreparedSessionAction, PreparedSessionArtifact,
    ReconnectReason, RequestOutcome, RuntimeError, RuntimeOptions, SessionAction, SessionArtifact,
    SessionSnapshot, SessionState, SessionStatus, Startup, SubmissionDisposition,
    SubmissionOutcome, TimeoutOutcome, TransitionId, TransportFailure, TransportOutcome,
    UPDATE_LISTEN_UNSUPPORTED_FIELDS_CHANGED,
};

/// Desired-state controller for one Deepgram connection.
pub struct RuntimeSession {
    policy: Arc<CompiledPolicy>,
    state: SessionState,
    desired: ListenTarget,
    connection_epoch: ConnectionEpoch,
    next_transition_id: u64,
    options: RuntimeOptions,
    generated: [GeneratedSlot; 4],
}

struct GeneratedSlot {
    generation: u32,
    target: Option<GeneratedTarget>,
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
            generated: std::array::from_fn(|_| GeneratedSlot {
                generation: 0,
                target: None,
            }),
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
        handle: listen_config_core::PhaseHandle,
    ) -> Result<RequestOutcome, RuntimeError> {
        self.request_target(ListenTarget::Phase(handle))
    }

    pub fn request_baseline(&mut self) -> Result<RequestOutcome, RuntimeError> {
        self.request_target(ListenTarget::Baseline)
    }

    pub fn request_target(&mut self, target: ListenTarget) -> Result<RequestOutcome, RuntimeError> {
        self.validate_target(target)?;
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
            self.collect_generated();
            return Ok(RequestOutcome::AppliedLocally { target, superseded });
        }
        self.collect_generated();
        Ok(RequestOutcome::Accepted { target, superseded })
    }

    /// Restores the last acknowledged target after a higher layer suppresses the desired target.
    pub fn restore_applied(&mut self) -> Option<RequestOutcome> {
        let SessionState::Ready {
            applied: Some(applied),
        } = self.state
        else {
            return None;
        };
        if self.desired == applied {
            return None;
        }
        let superseded = self.desired;
        self.desired = applied;
        self.collect_generated();
        Some(RequestOutcome::Accepted {
            target: applied,
            superseded,
        })
    }

    pub fn request_generated(
        &mut self,
        target: GeneratedTarget,
    ) -> Result<RequestOutcome, RuntimeError> {
        if matches!(target.explanation.base, ListenTarget::Generated(_)) {
            return Err(RuntimeError::InvalidGeneratedBase);
        }
        self.validate_target(target.explanation.base)?;
        if target.config.model != self.policy.model
            || target.config.eager_eot_threshold.is_some()
                != self.policy.baseline.eager_eot_threshold.is_some()
        {
            return Err(RuntimeError::InvalidGeneratedConfiguration);
        }
        let (base, allowed_context) = match target.explanation.base {
            ListenTarget::Baseline => (&self.policy.baseline, &[][..]),
            ListenTarget::Phase(handle) => {
                let phase = self
                    .policy
                    .phase_by_handle(handle)
                    .ok_or(RuntimeError::InvalidPhaseHandle(handle))?;
                (&phase.desired, phase.context_slots.as_slice())
            }
            ListenTarget::Generated(_) => return Err(RuntimeError::InvalidGeneratedBase),
        };
        if target.config.eot_threshold != base.eot_threshold
            || target.config.eager_eot_threshold != base.eager_eot_threshold
            || target.config.eot_timeout_ms != base.eot_timeout_ms
            || target.config.language_strategy != base.language_strategy
            || target.config.keyterms.len() > 100
            || !valid_generated_keyterms(&target.config.keyterms)
            || !valid_generated_context(&target, allowed_context, base)
            || !valid_generated_language(&target, base)
        {
            return Err(RuntimeError::InvalidGeneratedConfiguration);
        }
        if let Some(handle) = self.find_generated(&target) {
            return self.request_target(ListenTarget::Generated(handle));
        }

        let protected = self.protected_generated_slots();
        let slot = self
            .generated
            .iter()
            .enumerate()
            .find(|(index, _)| !protected[*index])
            .map(|(index, _)| index)
            .ok_or(RuntimeError::GeneratedTargetCapacity)?;
        let generation = self.generated[slot]
            .generation
            .checked_add(1)
            .ok_or(RuntimeError::GeneratedTargetGenerationExhausted)?;
        self.generated[slot].generation = generation;
        self.generated[slot].target = Some(target);
        let handle = GeneratedTargetHandle {
            slot: slot as u8,
            generation,
        };
        match self.request_target(ListenTarget::Generated(handle)) {
            Ok(outcome) => Ok(outcome),
            Err(error) => {
                self.generated[slot].target = None;
                Err(error)
            }
        }
    }

    pub fn generated_target(&self, handle: GeneratedTargetHandle) -> Option<&GeneratedTarget> {
        self.generated
            .get(handle.slot as usize)
            .filter(|slot| slot.generation == handle.generation)
            .and_then(|slot| slot.target.as_ref())
    }

    pub fn config_for_target(
        &self,
        target: ListenTarget,
    ) -> Result<&CanonicalListenConfig, RuntimeError> {
        self.validate_target(target)?;
        Ok(self.config_for(target))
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
                    self.collect_generated();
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

    /// Submits the next action without cloning canonical keyterm or language arrays.
    ///
    /// The callback must consume the borrowed artifact before returning. `Accepted` means the
    /// transport owns everything needed to write it; `NotAccepted` guarantees no bytes were
    /// accepted; `PossiblySent` means provider state is ambiguous and forces reconnect.
    pub fn submit_next(
        &mut self,
        now: Instant,
        submit: impl FnOnce(PreparedSessionAction<'_>) -> SubmissionDisposition,
    ) -> Result<SubmissionOutcome, RuntimeError> {
        let applied = match &self.state {
            SessionState::Ready { applied } => *applied,
            SessionState::AwaitingAcknowledgement { .. } => {
                return Ok(SubmissionOutcome::NoAction);
            }
            SessionState::NeedsReconnect { .. } => {
                return Err(RuntimeError::ReconnectRequired);
            }
        };

        if let Some(current) = applied
            && self.config_for(current) == self.config_for(self.desired)
        {
            self.state = SessionState::Ready {
                applied: Some(self.desired),
            };
            self.collect_generated();
            return Ok(SubmissionOutcome::NoAction);
        }

        let transition_id = TransitionId(self.next_transition_id);
        let next_transition_id = self
            .next_transition_id
            .checked_add(1)
            .ok_or(RuntimeError::TransitionIdExhausted)?;
        let deadline = now
            .checked_add(self.options.acknowledgement_timeout)
            .ok_or(RuntimeError::DeadlineOverflow)?;
        let target = self.desired;
        let artifact = match applied {
            None => PreparedSessionArtifact::Initial(compile_initial_ref(
                &self.policy,
                self.config_for(target),
            )?),
            Some(current) => {
                let Some(artifact) = compile_transition_ref(
                    &self.policy,
                    self.config_for(current),
                    self.config_for(target),
                )?
                else {
                    return Ok(SubmissionOutcome::NoAction);
                };
                PreparedSessionArtifact::Control(artifact)
            }
        };
        let disposition = submit(PreparedSessionAction {
            transition_id,
            connection_epoch: self.connection_epoch,
            target,
            artifact,
        });
        self.next_transition_id = next_transition_id;

        match disposition {
            SubmissionDisposition::NotAccepted => Ok(SubmissionOutcome::NotAccepted {
                transition_id,
                target,
            }),
            SubmissionDisposition::PossiblySent => {
                self.state = SessionState::NeedsReconnect {
                    reason: ReconnectReason::AmbiguousSubmission {
                        transition_id,
                        target,
                    },
                };
                self.collect_generated();
                Ok(SubmissionOutcome::ReconnectRequired)
            }
            SubmissionDisposition::Accepted => {
                let pending = PendingOperation {
                    transition_id,
                    connection_epoch: self.connection_epoch,
                    kind: if applied.is_some() {
                        OperationKind::Transition
                    } else {
                        OperationKind::Initial
                    },
                    target,
                    deadline,
                };
                self.state = SessionState::AwaitingAcknowledgement { applied, pending };
                Ok(SubmissionOutcome::Accepted {
                    transition_id,
                    target,
                    deadline,
                })
            }
        }
    }

    pub fn cancel_unsent(&mut self, transition_id: TransitionId) -> bool {
        let SessionState::AwaitingAcknowledgement { applied, pending } = self.state else {
            return false;
        };
        if pending.transition_id != transition_id {
            return false;
        }
        self.state = SessionState::Ready { applied };
        self.collect_generated();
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
            ProviderControlEvent::VoiceAgentWelcome => EventOutcome::IgnoredUnexpected,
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
        self.collect_generated();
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
        self.collect_generated();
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
        self.collect_generated();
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

    /// Starts a fresh acknowledgement window for a prepared initial connection.
    ///
    /// Raw Flux query parameters are frozen before the WebSocket handshake begins. The driver
    /// calls this only after the transport opens so DNS, TLS, and upgrade time do not consume the
    /// provider acknowledgement budget.
    pub fn activate_pending_acknowledgement(
        &mut self,
        transition_id: TransitionId,
        now: Instant,
    ) -> Result<Instant, RuntimeError> {
        let SessionState::AwaitingAcknowledgement { pending, .. } = &mut self.state else {
            return Err(RuntimeError::PendingTransitionMismatch(transition_id));
        };
        if pending.transition_id != transition_id || pending.kind != OperationKind::Initial {
            return Err(RuntimeError::PendingTransitionMismatch(transition_id));
        }
        let deadline = now
            .checked_add(self.options.acknowledgement_timeout)
            .ok_or(RuntimeError::DeadlineOverflow)?;
        pending.deadline = deadline;
        Ok(deadline)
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
            ListenTarget::Generated(handle) => {
                &self
                    .generated_target(handle)
                    .expect("runtime targets are validated")
                    .config
            }
        }
    }

    fn validate_target(&self, target: ListenTarget) -> Result<(), RuntimeError> {
        match target {
            ListenTarget::Baseline => Ok(()),
            ListenTarget::Phase(handle) if self.policy.phase_by_handle(handle).is_some() => Ok(()),
            ListenTarget::Phase(handle) => Err(RuntimeError::InvalidPhaseHandle(handle)),
            ListenTarget::Generated(handle) if self.generated_target(handle).is_some() => Ok(()),
            ListenTarget::Generated(handle) => Err(RuntimeError::InvalidGeneratedTarget(handle)),
        }
    }

    fn find_generated(&self, target: &GeneratedTarget) -> Option<GeneratedTargetHandle> {
        self.generated.iter().enumerate().find_map(|(index, slot)| {
            (slot.target.as_ref() == Some(target)).then_some(GeneratedTargetHandle {
                slot: index as u8,
                generation: slot.generation,
            })
        })
    }

    fn protected_generated_slots(&self) -> [bool; 4] {
        let mut protected = [false; 4];
        let mut protect = |target: ListenTarget| {
            if let ListenTarget::Generated(handle) = target
                && let Some(value) = protected.get_mut(handle.slot as usize)
            {
                *value = true;
            }
        };
        match &self.state {
            SessionState::Ready { applied } => {
                if let Some(target) = applied {
                    protect(*target);
                }
            }
            SessionState::AwaitingAcknowledgement { applied, pending } => {
                if let Some(target) = applied {
                    protect(*target);
                }
                protect(pending.target);
            }
            SessionState::NeedsReconnect { reason } => match reason {
                ReconnectReason::AcknowledgementTimeout { target, .. }
                | ReconnectReason::FluxEchoMismatch { target, .. } => protect(*target),
                _ => {}
            },
        }
        protected
    }

    fn collect_generated(&mut self) {
        let mut protected = self.protected_generated_slots();
        if let ListenTarget::Generated(handle) = self.desired
            && let Some(value) = protected.get_mut(handle.slot as usize)
        {
            *value = true;
        }
        for (index, slot) in self.generated.iter_mut().enumerate() {
            if !protected[index] {
                slot.target = None;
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
        self.collect_generated();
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
            self.collect_generated();
            return EventOutcome::ReconnectRequired { reason };
        };

        if self.desired == pending.target {
            self.desired = applied;
        }
        let follow_up_required = self.config_for(applied) != self.config_for(self.desired);
        self.state = SessionState::Ready {
            applied: Some(applied),
        };
        self.collect_generated();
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
        self.collect_generated();
        EventOutcome::ReconnectRequired { reason }
    }
}

fn validate_target(policy: &CompiledPolicy, target: ListenTarget) -> Result<(), RuntimeError> {
    match target {
        ListenTarget::Baseline => Ok(()),
        ListenTarget::Phase(handle) if policy.phase_by_handle(handle).is_some() => Ok(()),
        ListenTarget::Phase(handle) => Err(RuntimeError::InvalidPhaseHandle(handle)),
        ListenTarget::Generated(handle) => Err(RuntimeError::InvalidGeneratedTarget(handle)),
    }
}

fn valid_generated_keyterms(keyterms: &[String]) -> bool {
    keyterms.iter().enumerate().all(|(index, term)| {
        !term.is_empty()
            && term.trim() == term
            && !term.chars().any(char::is_control)
            && term.nfc().eq(term.chars())
            && !keyterms[..index].contains(term)
    })
}

fn valid_generated_context(
    target: &GeneratedTarget,
    allowed: &[ContextSlotHandle],
    base: &CanonicalListenConfig,
) -> bool {
    let context = &target.explanation.context;
    context.iter().enumerate().all(|(index, generation)| {
        allowed.contains(&generation.slot)
            && !context[..index]
                .iter()
                .any(|previous| previous.slot == generation.slot)
    }) && (target.config.keyterms == base.keyterms || !context.is_empty())
}

fn valid_generated_language(target: &GeneratedTarget, base: &CanonicalListenConfig) -> bool {
    match (
        &base.language_strategy,
        target.explanation.language_lock.as_deref(),
    ) {
        (LanguageStrategy::DetectThenLock { candidates }, Some(language)) => {
            let canonical = language
                .parse::<LanguageTag>()
                .is_ok_and(|tag| tag.to_string() == language);
            canonical
                && (candidates.is_empty() || candidates.iter().any(|value| value == language))
                && target.config.language_hints.len() == 1
                && target.config.language_hints[0] == language
        }
        (_, None) => target.config.language_hints == base.language_hints,
        (_, Some(_)) => false,
    }
}
