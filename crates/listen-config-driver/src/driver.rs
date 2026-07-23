use std::sync::Arc;
use std::time::Instant;

use listen_config_core::{
    CanonicalListenConfig, CompiledPolicy, ContextSlotHandle, GroupHandle, ProviderKind,
};
use listen_config_deepgram::{
    DeepgramInboundRef, InitialListenArtifact, InitialListenArtifactRef, ProviderControlEventRef,
    ProviderSignalEventRef, RawFluxTurnEvent, compile_initial_for, compile_initial_ref,
    compile_transition_ref, encode_control_json, encode_voice_agent_listen_json, parse_inbound_ref,
};
use listen_config_runtime::{
    ConnectionEpoch, EventOutcome, PreparedSessionArtifact, RuntimeOptions, SessionArtifact,
    SessionStatus, SubmissionDisposition, SubmissionOutcome, TimeoutOutcome, TransportFailure,
    TransportFailureKind,
};
use listen_config_trigger::{
    AutomationSession, ContextUpdateOutcome, DecisionOutcome, InputSequence, RuntimeTerm,
    TriggerInput, TriggerPlan, TurnSignal,
};

use crate::{
    AudioGate, AudioPermit, BlockReason, ConnectionPlan, ControlSink, DriverCommand,
    DriverControlEvent, DriverDeadline, DriverError, DriverInput, DriverInputEvent, DriverOptions,
    DriverOutcome, DriverSnapshot, RejectedSelection, SinkReadiness, SubmissionResult,
    TransportStatus, unchanged,
};

/// Single-owner real-time coordinator for one Deepgram connection.
pub struct RealtimeDriver {
    automation: AutomationSession,
    options: DriverOptions,
    provider: ProviderKind,
    transport: TransportStatus,
    voice_welcome_received: bool,
    blocked_since: Option<Instant>,
    next_sequence: u64,
    wire_buffer: Vec<u8>,
    rejected_groups: Vec<Option<RejectedSelection>>,
    rejected_manual: Option<RejectedSelection>,
    pending_selection: Option<listen_config_trigger::SelectionFingerprint>,
}

impl RealtimeDriver {
    /// Builds a driver with default limits and compiles its trigger plan.
    pub fn new(policy: Arc<CompiledPolicy>) -> Result<Self, DriverError> {
        Self::with_options(policy, DriverOptions::default())
    }

    /// Builds a driver with explicit operational limits.
    pub fn with_options(
        policy: Arc<CompiledPolicy>,
        options: DriverOptions,
    ) -> Result<Self, DriverError> {
        let plan = TriggerPlan::compile(policy)?;
        Self::with_plan(plan, options)
    }

    /// Builds a driver from an already compiled, shareable trigger plan.
    pub fn with_plan(plan: Arc<TriggerPlan>, options: DriverOptions) -> Result<Self, DriverError> {
        Self::with_plan_and_runtime_options(plan, options, RuntimeOptions::default())
    }

    /// Builds a driver with explicit transport and acknowledgement options.
    pub fn with_plan_and_runtime_options(
        plan: Arc<TriggerPlan>,
        options: DriverOptions,
        runtime_options: RuntimeOptions,
    ) -> Result<Self, DriverError> {
        validate_options(&options)?;
        validate_static_limits(plan.policy(), &options)?;
        let policy = plan.policy();
        let provider = policy.provider;
        let groups = policy.automation.groups.len();
        Ok(Self {
            automation: AutomationSession::with_plan_and_runtime_options(plan, runtime_options)?,
            options,
            provider,
            transport: TransportStatus::Closed,
            voice_welcome_received: false,
            blocked_since: None,
            next_sequence: 1,
            wire_buffer: Vec::with_capacity(1024),
            rejected_groups: (0..groups).map(|_| None).collect(),
            rejected_manual: None,
            pending_selection: None,
        })
    }

    /// Returns read-only access to selector, policy, and runtime inspection APIs.
    pub fn automation(&self) -> &AutomationSession {
        &self.automation
    }

    /// Freezes the newest desired target into a provider-specific connection plan.
    ///
    /// Raw Flux acknowledgement timing does not begin until [`Self::transport_opened`].
    pub fn connection_plan(&mut self, now: Instant) -> Result<ConnectionPlan, DriverError> {
        if self.transport != TransportStatus::Closed {
            return Err(DriverError::ConnectionAlreadyActive);
        }
        self.suppress_rejected_desired()?;
        let epoch = self.automation.runtime().connection_epoch();
        let plan = match self.provider {
            ProviderKind::RawFluxV2 => {
                let fingerprint = self.automation.selection_fingerprint();
                let action = self
                    .automation
                    .next_action(now)?
                    .ok_or(DriverError::UnexpectedInitialArtifact)?;
                let SessionArtifact::Initial(InitialListenArtifact::RawFluxV2 { query_pairs }) =
                    action.artifact
                else {
                    return Err(DriverError::UnexpectedInitialArtifact);
                };
                let bytes = query_pairs_size(&query_pairs);
                if bytes > self.options.max_raw_query_bytes {
                    self.automation.runtime().snapshot();
                    self.automation.transport_lost(
                        epoch,
                        TransportFailure::new(TransportFailureKind::ProtocolError)
                            .with_message("Raw Flux initial query exceeds driver limit"),
                    );
                    self.transport = TransportStatus::NeedsReconnect;
                    return Err(DriverError::RawQueryTooLarge {
                        actual: bytes,
                        maximum: self.options.max_raw_query_bytes,
                    });
                }
                self.pending_selection = Some(fingerprint);
                ConnectionPlan::RawFluxV2 {
                    epoch,
                    transition_id: action.transition_id,
                    query_pairs,
                    listen_config_query_bytes: bytes,
                }
            }
            ProviderKind::VoiceAgent => ConnectionPlan::VoiceAgent { epoch },
        };
        self.transport = TransportStatus::Opening;
        Ok(plan)
    }

    /// Marks the planned transport open and starts any initial acknowledgement window.
    pub fn transport_opened(
        &mut self,
        epoch: ConnectionEpoch,
        now: Instant,
    ) -> Result<DriverOutcome, DriverError> {
        self.require_epoch(epoch)?;
        if self.transport != TransportStatus::Opening {
            return Err(DriverError::TransportNotOpen);
        }
        if self.provider == ProviderKind::RawFluxV2 {
            let transition_id = self
                .automation
                .runtime_snapshot()
                .pending
                .ok_or(DriverError::UnexpectedInitialArtifact)?
                .transition_id;
            self.automation
                .activate_pending_acknowledgement(transition_id, now)?;
        }
        self.transport = TransportStatus::Open;
        Ok(self.outcome(
            DriverInputEvent::TransportOpened,
            DriverControlEvent::Unchanged,
            None,
            None,
        ))
    }

    /// Processes one serialized host or provider input and attempts immediate reconciliation.
    pub fn step(
        &mut self,
        now: Instant,
        input: DriverInput<'_>,
        sink: &mut impl ControlSink,
    ) -> Result<DriverOutcome, DriverError> {
        let (event, decision, provider) = match input {
            DriverInput::ProviderText { epoch, json } => {
                let (event, decision, provider) = self.process_provider_text(epoch, now, json)?;
                (event, decision, provider)
            }
            DriverInput::Trigger(input) => {
                self.validate_trigger_size(input)?;
                let sequence = self.take_sequence()?;
                let decision = self.automation.process(sequence, now, input)?;
                (DriverInputEvent::SelectionProcessed, Some(decision), None)
            }
            DriverInput::TransportLost { epoch, failure } => {
                self.require_epoch(epoch)?;
                self.automation.transport_lost(epoch, failure.clone());
                self.transport = TransportStatus::NeedsReconnect;
                self.pending_selection = None;
                (DriverInputEvent::ReconnectRequired, None, None)
            }
        };

        if self.transport == TransportStatus::NeedsReconnect {
            return Ok(self.outcome(event, DriverControlEvent::Unchanged, decision, provider));
        }
        let mut driven = self.drive_control(now, sink)?;
        driven.input = event;
        driven.decision = decision;
        driven.provider = provider;
        Ok(driven)
    }

    /// Processes one atomic trigger batch under a single input sequence.
    ///
    /// This is used when a host supplies a committed transcript and its detected languages
    /// together. Every input observes the same pre-batch selector state.
    pub fn step_trigger_batch(
        &mut self,
        now: Instant,
        inputs: &[TriggerInput<'_>],
        sink: &mut impl ControlSink,
    ) -> Result<DriverOutcome, DriverError> {
        for input in inputs {
            self.validate_trigger_size(*input)?;
        }
        let sequence = self.take_sequence()?;
        let decision = self.automation.process_batch(sequence, now, inputs)?;
        let mut outcome = self.drive_control(now, sink)?;
        outcome.input = DriverInputEvent::SelectionProcessed;
        outcome.decision = Some(decision);
        Ok(outcome)
    }

    /// Attempts to hand the newest required control message to the ordered sink.
    pub fn drive_control(
        &mut self,
        now: Instant,
        sink: &mut impl ControlSink,
    ) -> Result<DriverOutcome, DriverError> {
        if self.transport == TransportStatus::NeedsReconnect
            || self.automation.runtime_snapshot().status == SessionStatus::NeedsReconnect
        {
            self.transport = TransportStatus::NeedsReconnect;
            return Ok(self.outcome(
                DriverInputEvent::Unchanged,
                DriverControlEvent::ReconnectRequired,
                None,
                None,
            ));
        }
        if self.transport != TransportStatus::Open {
            return Ok(unchanged(self.next_deadline()));
        }
        if self.provider == ProviderKind::VoiceAgent && !self.voice_welcome_received {
            return Ok(unchanged(self.next_deadline()));
        }
        if self.suppress_rejected_desired()? {
            self.blocked_since = None;
            return Ok(self.outcome(
                DriverInputEvent::Unchanged,
                DriverControlEvent::SelectionSuppressed,
                None,
                None,
            ));
        }
        if !self.action_required()? {
            self.blocked_since = None;
            return Ok(unchanged(self.next_deadline()));
        }
        if self.backpressure_expired(now) {
            return Ok(self.fail_backpressure(now));
        }
        if sink.readiness() == SinkReadiness::Backpressured {
            self.blocked_since.get_or_insert(now);
            return Ok(self.outcome(
                DriverInputEvent::Unchanged,
                DriverControlEvent::Backpressured,
                None,
                None,
            ));
        }

        let maximum = self.options.max_control_json_bytes;
        let buffer = &mut self.wire_buffer;
        let provider = self.provider;
        let mut encode_error = None;
        let fingerprint = self.automation.selection_fingerprint();
        let submission = self.automation.submit_next(now, |action| {
            let result = match action.artifact {
                PreparedSessionArtifact::Initial(InitialListenArtifactRef::VoiceAgent(listen))
                    if provider == ProviderKind::VoiceAgent =>
                {
                    if let Err(error) = encode_voice_agent_listen_json(&listen, buffer, maximum) {
                        encode_error = Some(error);
                        SubmissionResult::DefinitelyNotSent
                    } else {
                        sink.submit(DriverCommand::VoiceAgentSettings {
                            transition_id: action.transition_id,
                            epoch: action.connection_epoch,
                            listen,
                        })
                    }
                }
                PreparedSessionArtifact::Control(artifact) => {
                    if let Err(error) = encode_control_json(&artifact, buffer, maximum) {
                        encode_error = Some(error);
                        SubmissionResult::DefinitelyNotSent
                    } else {
                        sink.submit(DriverCommand::ControlJson {
                            transition_id: action.transition_id,
                            epoch: action.connection_epoch,
                            target: action.target,
                            json: buffer,
                        })
                    }
                }
                PreparedSessionArtifact::Initial(InitialListenArtifactRef::RawFluxV2(_))
                | PreparedSessionArtifact::Initial(InitialListenArtifactRef::VoiceAgent(_)) => {
                    SubmissionResult::PossiblySent
                }
            };
            match result {
                SubmissionResult::Accepted => SubmissionDisposition::Accepted,
                SubmissionResult::DefinitelyNotSent => SubmissionDisposition::NotAccepted,
                SubmissionResult::PossiblySent => SubmissionDisposition::PossiblySent,
            }
        })?;
        if let Some(error) = encode_error {
            return Err(error.into());
        }

        match submission {
            SubmissionOutcome::NoAction => {
                self.blocked_since = None;
                Ok(unchanged(self.next_deadline()))
            }
            SubmissionOutcome::Accepted { .. } => {
                self.blocked_since = None;
                self.pending_selection = Some(fingerprint);
                Ok(self.outcome(
                    DriverInputEvent::Unchanged,
                    DriverControlEvent::Submitted,
                    None,
                    None,
                ))
            }
            SubmissionOutcome::NotAccepted { .. } => {
                self.blocked_since.get_or_insert(now);
                Ok(self.outcome(
                    DriverInputEvent::Unchanged,
                    DriverControlEvent::Backpressured,
                    None,
                    None,
                ))
            }
            SubmissionOutcome::ReconnectRequired => {
                self.pending_selection = None;
                self.transport = TransportStatus::NeedsReconnect;
                Ok(self.outcome(
                    DriverInputEvent::Unchanged,
                    DriverControlEvent::ReconnectRequired,
                    None,
                    None,
                ))
            }
        }
    }

    /// Enforces the control-before-audio barrier and returns a one-chunk permit when safe.
    pub fn before_audio(
        &mut self,
        now: Instant,
        sink: &mut impl ControlSink,
    ) -> Result<AudioGate, DriverError> {
        if self.transport == TransportStatus::NeedsReconnect {
            return Ok(AudioGate::ReconnectRequired);
        }
        if self.transport != TransportStatus::Open {
            return Ok(AudioGate::Blocked {
                reason: BlockReason::TransportClosed,
                deadline: None,
            });
        }
        if self.provider == ProviderKind::VoiceAgent && !self.voice_welcome_received {
            return Ok(AudioGate::Blocked {
                reason: BlockReason::WaitingForWelcome,
                deadline: None,
            });
        }
        let outcome = self.drive_control(now, sink)?;
        match outcome.control {
            DriverControlEvent::Backpressured => {
                return Ok(AudioGate::Blocked {
                    reason: BlockReason::ControlBackpressure,
                    deadline: self.control_submission_deadline(),
                });
            }
            DriverControlEvent::ReconnectRequired => return Ok(AudioGate::ReconnectRequired),
            _ => {}
        }
        if self.provider == ProviderKind::VoiceAgent
            && self.automation.runtime_snapshot().applied.is_none()
        {
            return Ok(AudioGate::Blocked {
                reason: BlockReason::WaitingForSettingsApplied,
                deadline: self.automation.runtime().deadline().map(|(_, at)| at),
            });
        }
        Ok(AudioGate::Allowed(AudioPermit {
            epoch: self.automation.runtime().connection_epoch(),
        }))
    }

    /// Returns the earliest acknowledgement, trigger, or control-submission deadline.
    pub fn next_deadline(&self) -> Option<DriverDeadline> {
        let control = self
            .control_submission_deadline()
            .map(|at| DriverDeadline::ControlSubmission { at });
        let acknowledgement = (self.transport == TransportStatus::Open)
            .then(|| self.automation.runtime().deadline())
            .flatten()
            .map(|(transition_id, at)| DriverDeadline::Acknowledgement { transition_id, at });
        let trigger = self
            .automation
            .next_trigger_deadline()
            .map(DriverDeadline::Trigger);
        [control, acknowledgement, trigger]
            .into_iter()
            .flatten()
            .min_by_key(|deadline| deadline.at())
    }

    /// Processes the earliest due deadline without hiding selector or runtime errors.
    pub fn handle_deadline(&mut self, now: Instant) -> Result<DriverOutcome, DriverError> {
        let Some(deadline) = self.next_deadline() else {
            return Ok(unchanged(None));
        };
        if now < deadline.at() {
            return Ok(unchanged(Some(deadline)));
        }
        Ok(match deadline {
            DriverDeadline::ControlSubmission { .. } => self.fail_backpressure(now),
            DriverDeadline::Acknowledgement { transition_id, .. } => {
                let input = match self.automation.handle_timeout(transition_id, now) {
                    TimeoutOutcome::ReconnectRequired => {
                        self.pending_selection = None;
                        self.transport = TransportStatus::NeedsReconnect;
                        DriverInputEvent::ReconnectRequired
                    }
                    TimeoutOutcome::IgnoredStale | TimeoutOutcome::NotDue { .. } => {
                        DriverInputEvent::InputIgnored
                    }
                };
                self.outcome(input, DriverControlEvent::Unchanged, None, None)
            }
            DriverDeadline::Trigger(deadline) => {
                let decision = self.automation.handle_trigger_deadline(deadline, now)?;
                self.outcome(
                    DriverInputEvent::SelectionProcessed,
                    DriverControlEvent::Unchanged,
                    Some(decision),
                    None,
                )
            }
        })
    }

    /// Atomically replaces a runtime vocabulary slot after complete wire-size preflight.
    pub fn replace_context(
        &mut self,
        slot: ContextSlotHandle,
        terms: Vec<RuntimeTerm>,
    ) -> Result<ContextUpdateOutcome, DriverError> {
        for term in &terms {
            if term.value.len() > self.options.max_runtime_term_bytes {
                return Err(DriverError::RuntimeTermTooLarge {
                    actual: term.value.len(),
                    maximum: self.options.max_runtime_term_bytes,
                });
            }
        }
        let preview = self.automation.preview_context(slot, &terms)?;
        self.validate_dynamic_wire_limits(preview.canonical_config())?;
        Ok(self.automation.commit_context(preview)?)
    }

    /// Atomically clears a runtime vocabulary slot after complete wire-size preflight.
    pub fn clear_context(
        &mut self,
        slot: ContextSlotHandle,
    ) -> Result<ContextUpdateOutcome, DriverError> {
        let preview = self.automation.preview_context(slot, &[])?;
        self.validate_dynamic_wire_limits(preview.canonical_config())?;
        Ok(self.automation.commit_context(preview)?)
    }

    /// Selects a phase manually and drives the resulting control barrier.
    pub fn set_manual_phase(
        &mut self,
        id: &str,
        now: Instant,
        sink: &mut impl ControlSink,
    ) -> Result<DriverOutcome, DriverError> {
        let decision = self.automation.set_manual_phase(id)?;
        self.drive_decision(now, decision, sink)
    }

    /// Selects the compiled baseline manually and drives the resulting control barrier.
    pub fn set_manual_baseline(
        &mut self,
        now: Instant,
        sink: &mut impl ControlSink,
    ) -> Result<DriverOutcome, DriverError> {
        let decision = self.automation.set_manual_baseline()?;
        self.drive_decision(now, decision, sink)
    }

    /// Removes the manual override and reveals the current automatic winner.
    pub fn clear_manual_override(
        &mut self,
        now: Instant,
        sink: &mut impl ControlSink,
    ) -> Result<DriverOutcome, DriverError> {
        let decision = self.automation.clear_manual_override()?;
        self.drive_decision(now, decision, sink)
    }

    /// Clears one automatic group and reconciles the newly revealed winner.
    pub fn clear_group(
        &mut self,
        group: GroupHandle,
        now: Instant,
        sink: &mut impl ControlSink,
    ) -> Result<DriverOutcome, DriverError> {
        let decision = self.automation.clear_group(group)?;
        self.drive_decision(now, decision, sink)
    }

    /// Clears the session language lock and reconciles the selected target.
    pub fn reset_language_lock(
        &mut self,
        now: Instant,
        sink: &mut impl ControlSink,
    ) -> Result<DriverOutcome, DriverError> {
        self.automation.reset_language_lock()?;
        let mut outcome = self.drive_control(now, sink)?;
        outcome.input = DriverInputEvent::SelectionProcessed;
        Ok(outcome)
    }

    /// Explicitly retries the currently suppressed selection fingerprint.
    pub fn retry_rejected_selection(&mut self) -> Result<Option<DecisionOutcome>, DriverError> {
        let manual = self.automation.has_manual_override();
        let group = self.automation.explain_last_decision().group;
        let retryable = if manual {
            self.rejected_manual
                .as_ref()
                .is_some_and(|rejected| self.automation.selection_matches(&rejected.fingerprint))
        } else {
            group
                .and_then(|group| self.rejected_groups.get(group.0 as usize))
                .and_then(Option::as_ref)
                .is_some_and(|rejected| self.automation.selection_matches(&rejected.fingerprint))
        };
        if !retryable {
            return Ok(None);
        }
        if manual {
            self.rejected_manual = None;
        } else if let Some(group) = group
            && let Some(slot) = self.rejected_groups.get_mut(group.0 as usize)
        {
            *slot = None;
        }
        let previous = self.automation.runtime().desired();
        let runtime_outcome = self.automation.reconcile_current_selection()?;
        let selected = self.automation.runtime().desired();
        Ok(runtime_outcome.map(|runtime_outcome| DecisionOutcome {
            status: listen_config_trigger::DecisionStatus::Selected,
            previous,
            selected,
            winning_rule: self.automation.explain_last_decision().winning_rule,
            conflicting_rules: None,
            matched_rules: 0,
            runtime_outcome: Some(runtime_outcome),
            late_for_current_turn: false,
        }))
    }

    /// Advances the connection epoch while preserving the newest desired selection.
    pub fn restart_connection(&mut self) -> Result<ConnectionEpoch, DriverError> {
        let epoch = self.automation.restart_connection()?;
        self.transport = TransportStatus::Closed;
        self.voice_welcome_received = false;
        self.blocked_since = None;
        self.pending_selection = None;
        Ok(epoch)
    }

    /// Returns a read-only snapshot suitable for diagnostics and host scheduling.
    pub fn snapshot(&self) -> DriverSnapshot {
        DriverSnapshot {
            provider: self.provider,
            transport: self.transport,
            epoch: self.automation.runtime().connection_epoch(),
            voice_welcome_received: self.voice_welcome_received,
            blocked_since: self.blocked_since,
            runtime: self.automation.runtime_snapshot(),
            suppressed_groups: self.rejected_groups.iter().flatten().count(),
            manual_selection_suppressed: self.rejected_manual.is_some(),
        }
    }

    fn process_provider_text(
        &mut self,
        epoch: ConnectionEpoch,
        now: Instant,
        json: &str,
    ) -> Result<
        (
            DriverInputEvent,
            Option<DecisionOutcome>,
            Option<EventOutcome>,
        ),
        DriverError,
    > {
        self.require_epoch(epoch)?;
        if self.transport != TransportStatus::Open {
            return Err(DriverError::TransportNotOpen);
        }
        if json.len() > self.options.max_inbound_text_bytes {
            self.protocol_failure(epoch, "provider text frame exceeds driver limit");
            return Err(DriverError::InboundFrameTooLarge {
                actual: json.len(),
                maximum: self.options.max_inbound_text_bytes,
            });
        }
        let inbound = match parse_inbound_ref(self.provider, json) {
            Ok(inbound) => inbound,
            Err(error) => {
                self.protocol_failure(epoch, "malformed known provider message");
                return Err(error.into());
            }
        };
        match inbound {
            DeepgramInboundRef::Other => Ok((DriverInputEvent::InputIgnored, None, None)),
            DeepgramInboundRef::Signal(signal) => {
                let sequence = self.take_sequence()?;
                let decision = self.process_signal(epoch, sequence, now, &signal)?;
                Ok((DriverInputEvent::SelectionProcessed, Some(decision), None))
            }
            DeepgramInboundRef::Control(ProviderControlEventRef::VoiceAgentWelcome) => {
                if self.provider == ProviderKind::VoiceAgent
                    && self.transport == TransportStatus::Open
                {
                    self.voice_welcome_received = true;
                    Ok((DriverInputEvent::Unchanged, None, None))
                } else {
                    Ok((DriverInputEvent::InputIgnored, None, None))
                }
            }
            DeepgramInboundRef::Control(control) => {
                let outcome =
                    self.automation
                        .handle_provider_event(epoch, control.into_owned(), now);
                let event = match &outcome {
                    EventOutcome::Acknowledged { .. } => {
                        self.pending_selection = None;
                        DriverInputEvent::ProviderAcknowledged
                    }
                    EventOutcome::Rejected { .. } => {
                        if let Some(fingerprint) = self.pending_selection.take() {
                            self.record_rejection(fingerprint);
                        }
                        DriverInputEvent::ProviderRejected
                    }
                    EventOutcome::ReconnectRequired { .. } => {
                        self.pending_selection = None;
                        self.transport = TransportStatus::NeedsReconnect;
                        DriverInputEvent::ReconnectRequired
                    }
                    EventOutcome::IgnoredStaleEpoch { .. } | EventOutcome::IgnoredUnexpected => {
                        DriverInputEvent::InputIgnored
                    }
                };
                Ok((event, None, Some(outcome)))
            }
        }
    }

    fn process_signal(
        &mut self,
        epoch: ConnectionEpoch,
        sequence: InputSequence,
        now: Instant,
        signal: &ProviderSignalEventRef<'_>,
    ) -> Result<DecisionOutcome, DriverError> {
        let transcript_len = match signal {
            ProviderSignalEventRef::RawFluxTurn(turn) => turn.transcript.len(),
            ProviderSignalEventRef::VoiceAgentConversation(conversation) => {
                conversation.content.len()
            }
            ProviderSignalEventRef::VoiceAgentUserStartedSpeaking => 0,
            _ => 0,
        };
        if transcript_len <= self.options.max_transcript_bytes {
            return Ok(self
                .automation
                .process_provider_signal_ref(epoch, sequence, now, signal)?);
        }

        let ends_user_turn = matches!(
            signal,
            ProviderSignalEventRef::RawFluxTurn(turn)
                if turn.event == RawFluxTurnEvent::EndOfTurn
        ) || matches!(
            signal,
            ProviderSignalEventRef::VoiceAgentConversation(conversation)
                if conversation.role == listen_config_deepgram::ConversationRole::User
        );
        if ends_user_turn {
            return Ok(self.automation.process(
                sequence,
                now,
                TriggerInput::Turn(TurnSignal::UserEnded),
            )?);
        }
        Err(DriverError::TranscriptTooLarge {
            actual: transcript_len,
            maximum: self.options.max_transcript_bytes,
        })
    }

    fn validate_trigger_size(&self, input: TriggerInput<'_>) -> Result<(), DriverError> {
        if let TriggerInput::Transcript(transcript) = input
            && transcript.text.len() > self.options.max_transcript_bytes
        {
            return Err(DriverError::TranscriptTooLarge {
                actual: transcript.text.len(),
                maximum: self.options.max_transcript_bytes,
            });
        }
        Ok(())
    }

    fn validate_dynamic_wire_limits(
        &mut self,
        desired: &CanonicalListenConfig,
    ) -> Result<(), DriverError> {
        let policy = Arc::clone(self.automation.plan().policy());
        match compile_initial_ref(&policy, desired)? {
            InitialListenArtifactRef::RawFluxV2(_) => {
                let InitialListenArtifact::RawFluxV2 { query_pairs } =
                    compile_initial_for(&policy, desired)?
                else {
                    return Err(DriverError::UnexpectedInitialArtifact);
                };
                let bytes = query_pairs_size(&query_pairs);
                if bytes > self.options.max_raw_query_bytes {
                    return Err(DriverError::RawQueryTooLarge {
                        actual: bytes,
                        maximum: self.options.max_raw_query_bytes,
                    });
                }
            }
            InitialListenArtifactRef::VoiceAgent(listen) => {
                encode_voice_agent_listen_json(
                    &listen,
                    &mut self.wire_buffer,
                    self.options.max_control_json_bytes,
                )?;
            }
        }

        let snapshot = self.automation.runtime_snapshot();
        let possible_currents = [
            snapshot.applied,
            snapshot.pending.map(|pending| pending.target),
        ];
        let mut checked = None;
        for current_target in possible_currents.into_iter().flatten() {
            if checked == Some(current_target) {
                continue;
            }
            checked = Some(current_target);
            let current = self
                .automation
                .runtime()
                .config_for_target(current_target)?
                .clone();
            if let Some(control) = compile_transition_ref(&policy, &current, desired)? {
                encode_control_json(
                    &control,
                    &mut self.wire_buffer,
                    self.options.max_control_json_bytes,
                )?;
            }
        }
        Ok(())
    }

    fn drive_decision(
        &mut self,
        now: Instant,
        decision: DecisionOutcome,
        sink: &mut impl ControlSink,
    ) -> Result<DriverOutcome, DriverError> {
        let mut outcome = self.drive_control(now, sink)?;
        outcome.input = DriverInputEvent::SelectionProcessed;
        outcome.decision = Some(decision);
        Ok(outcome)
    }

    fn take_sequence(&mut self) -> Result<InputSequence, DriverError> {
        let sequence = InputSequence(self.next_sequence);
        self.next_sequence = self
            .next_sequence
            .checked_add(1)
            .ok_or(DriverError::InputSequenceExhausted)?;
        Ok(sequence)
    }

    fn action_required(&self) -> Result<bool, DriverError> {
        let snapshot = self.automation.runtime_snapshot();
        if snapshot.status != SessionStatus::Ready {
            return Ok(false);
        }
        let Some(applied) = snapshot.applied else {
            return Ok(true);
        };
        Ok(self.automation.runtime().config_for_target(applied)?
            != self
                .automation
                .runtime()
                .config_for_target(snapshot.desired)?)
    }

    fn suppress_rejected_desired(&mut self) -> Result<bool, DriverError> {
        let desired = self.automation.runtime().desired();
        let manual = self.automation.has_manual_override();
        let group = self.automation.explain_last_decision().group;
        let rejected = if manual {
            self.rejected_manual.as_ref()
        } else {
            group.and_then(|group| {
                self.rejected_groups
                    .get(group.0 as usize)
                    .and_then(Option::as_ref)
            })
        };
        let Some(rejected) = rejected else {
            return Ok(false);
        };
        if self.automation.selection_matches(&rejected.fingerprint) {
            if self.automation.runtime_snapshot().applied.is_some() {
                self.automation.restore_runtime_applied();
            } else {
                if desired == listen_config_runtime::ListenTarget::Baseline {
                    return Err(DriverError::NoViableInitialTarget);
                }
                self.automation.request_runtime_baseline()?;
            }
            return Ok(true);
        }
        if manual {
            self.rejected_manual = None;
        } else if let Some(group) = group
            && let Some(slot) = self.rejected_groups.get_mut(group.0 as usize)
        {
            *slot = None;
        }
        Ok(false)
    }

    fn record_rejection(&mut self, fingerprint: listen_config_trigger::SelectionFingerprint) {
        let group = fingerprint.group();
        let manual = fingerprint.is_manual();
        let rejected = RejectedSelection { fingerprint };
        if manual {
            self.rejected_manual = Some(rejected);
        } else if let Some(group) = group
            && let Some(slot) = self.rejected_groups.get_mut(group.0 as usize)
        {
            *slot = Some(rejected);
        }
    }

    fn require_epoch(&self, epoch: ConnectionEpoch) -> Result<(), DriverError> {
        let current = self.automation.runtime().connection_epoch();
        if epoch != current {
            return Err(DriverError::StaleEpoch {
                event: epoch,
                current,
            });
        }
        Ok(())
    }

    fn control_submission_deadline(&self) -> Option<Instant> {
        self.blocked_since
            .and_then(|at| at.checked_add(self.options.control_submission_budget))
    }

    fn backpressure_expired(&self, now: Instant) -> bool {
        self.control_submission_deadline()
            .is_some_and(|deadline| now >= deadline)
    }

    fn fail_backpressure(&mut self, _now: Instant) -> DriverOutcome {
        let epoch = self.automation.runtime().connection_epoch();
        self.automation.transport_lost(
            epoch,
            TransportFailure::new(TransportFailureKind::BackpressureTimeout)
                .with_message("control submission budget expired"),
        );
        self.transport = TransportStatus::NeedsReconnect;
        self.pending_selection = None;
        self.outcome(
            DriverInputEvent::Unchanged,
            DriverControlEvent::ReconnectRequired,
            None,
            None,
        )
    }

    fn protocol_failure(&mut self, epoch: ConnectionEpoch, message: &str) {
        self.automation.transport_lost(
            epoch,
            TransportFailure::new(TransportFailureKind::ProtocolError).with_message(message),
        );
        self.pending_selection = None;
        self.transport = TransportStatus::NeedsReconnect;
    }

    fn outcome(
        &self,
        input: DriverInputEvent,
        control: DriverControlEvent,
        decision: Option<DecisionOutcome>,
        provider: Option<EventOutcome>,
    ) -> DriverOutcome {
        DriverOutcome {
            input,
            control,
            decision,
            provider,
            deadline: self.next_deadline(),
        }
    }
}

fn validate_options(options: &DriverOptions) -> Result<(), DriverError> {
    let sizes = [
        ("max_inbound_text_bytes", options.max_inbound_text_bytes),
        ("max_transcript_bytes", options.max_transcript_bytes),
        ("max_control_json_bytes", options.max_control_json_bytes),
        ("max_raw_query_bytes", options.max_raw_query_bytes),
        ("max_runtime_term_bytes", options.max_runtime_term_bytes),
    ];
    if options.control_submission_budget.is_zero() {
        return Err(DriverError::InvalidOption("control_submission_budget"));
    }
    if let Some((name, _)) = sizes.into_iter().find(|(_, value)| *value == 0) {
        return Err(DriverError::InvalidOption(name));
    }
    Ok(())
}

fn validate_static_limits(
    policy: &CompiledPolicy,
    options: &DriverOptions,
) -> Result<(), DriverError> {
    let configs =
        std::iter::once(&policy.baseline).chain(policy.phases.iter().map(|phase| &phase.desired));
    for config in configs {
        for term in &config.keyterms {
            if term.len() > options.max_runtime_term_bytes {
                return Err(DriverError::RuntimeTermTooLarge {
                    actual: term.len(),
                    maximum: options.max_runtime_term_bytes,
                });
            }
        }
        let artifact = compile_initial_for(policy, config)?;
        match artifact {
            InitialListenArtifact::RawFluxV2 { query_pairs } => {
                let actual = query_pairs_size(&query_pairs);
                if actual > options.max_raw_query_bytes {
                    return Err(DriverError::RawQueryTooLarge {
                        actual,
                        maximum: options.max_raw_query_bytes,
                    });
                }
            }
            InitialListenArtifact::VoiceAgent { listen } => {
                let mut buffer = Vec::new();
                let listen_ref = listen_config_deepgram::VoiceAgentListenRef {
                    provider: listen_config_deepgram::VoiceAgentListenProviderRef {
                        provider_type: listen.provider.provider_type,
                        version: listen.provider.version,
                        model: listen.provider.model,
                        eot_threshold: listen.provider.eot_threshold,
                        eager_eot_threshold: listen.provider.eager_eot_threshold,
                        eot_timeout_ms: listen.provider.eot_timeout_ms,
                        keyterms: &listen.provider.keyterms,
                        language_hints: &listen.provider.language_hints,
                    },
                };
                encode_voice_agent_listen_json(
                    &listen_ref,
                    &mut buffer,
                    options.max_control_json_bytes,
                )?;
            }
        }
    }
    Ok(())
}

fn query_pairs_size(pairs: &[listen_config_deepgram::QueryPair]) -> usize {
    pairs
        .iter()
        .map(|pair| encoded_component_len(&pair.name) + 1 + encoded_component_len(&pair.value))
        .sum::<usize>()
        + pairs.len().saturating_sub(1)
}

fn encoded_component_len(value: &str) -> usize {
    value
        .as_bytes()
        .iter()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
                1
            } else {
                3
            }
        })
        .sum()
}
