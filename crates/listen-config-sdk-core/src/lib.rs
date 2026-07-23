#![forbid(unsafe_code)]
//! Owned synchronous facade shared by the Python and TypeScript SDKs.

use std::sync::Arc;
use std::time::{Duration, Instant};

use listen_config_core::{CompiledPolicy, Compiler, Diagnostic, ProviderKind, TranscriptSpeaker};
use listen_config_driver::{
    AudioGate, BlockReason, ConnectionPlan, ControlSink, DriverCommand, DriverDeadline,
    DriverError, DriverInput, DriverOptions, DriverOutcome, RealtimeDriver, SinkReadiness,
    SubmissionResult,
};
use listen_config_runtime::{
    ConnectionEpoch, ListenTarget, ReconnectReason, RuntimeOptions, SessionStatus,
    TransportFailure, TransportFailureKind,
};
use listen_config_trigger::{
    ApplicationEvent, AttributeValueRef, CommittedTranscript, EventAttribute, LanguageObservation,
    RuntimeTerm, TriggerInput, TriggerPlan, TurnSignal,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;

#[derive(Clone)]
pub struct SdkPolicy {
    policy: Arc<CompiledPolicy>,
    plan: Arc<TriggerPlan>,
}

impl SdkPolicy {
    pub fn from_yaml(source: &str) -> Result<Self, SdkError> {
        let document = listen_config_schema::parse_yaml(source)
            .map_err(|error| SdkError::new("POLICY_PARSE_ERROR", error.to_string()))?;
        Self::compile(document)
    }

    pub fn from_json(source: &str) -> Result<Self, SdkError> {
        let document = listen_config_schema::parse_json(source)
            .map_err(|error| SdkError::new("POLICY_PARSE_ERROR", error.to_string()))?;
        Self::compile(document)
    }

    fn compile(document: listen_config_core::PolicyDocument) -> Result<Self, SdkError> {
        let policy =
            Compiler::new()
                .compile(&document)
                .map_err(|failure| SdkError::PolicyCompilation {
                    diagnostics: failure.diagnostics,
                })?;
        let policy = Arc::new(policy);
        let plan = TriggerPlan::compile(Arc::clone(&policy))
            .map_err(|error| SdkError::new("TRIGGER_PLAN_ERROR", error.to_string()))?;
        Ok(Self { policy, plan })
    }

    pub fn report(&self) -> Value {
        json!({
            "provider": provider_code(self.policy.provider),
            "model": self.policy.model.as_str(),
            "metadata": self.policy.metadata,
            "warnings": self.policy.warnings,
            "excluded_terms": self.policy.excluded_terms,
            "phases": self.policy.phases.iter().map(|phase| phase.id.as_str()).collect::<Vec<_>>(),
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SdkSessionOptions {
    pub acknowledgement_timeout: Duration,
    pub control_submission_budget: Duration,
    pub max_inbound_text_bytes: usize,
    pub max_transcript_bytes: usize,
    pub max_control_json_bytes: usize,
    pub max_raw_query_bytes: usize,
    pub max_runtime_term_bytes: usize,
}

impl Default for SdkSessionOptions {
    fn default() -> Self {
        let driver = DriverOptions::default();
        Self {
            acknowledgement_timeout: RuntimeOptions::default().acknowledgement_timeout(),
            control_submission_budget: driver.control_submission_budget(),
            max_inbound_text_bytes: driver.max_inbound_text_bytes(),
            max_transcript_bytes: driver.max_transcript_bytes(),
            max_control_json_bytes: driver.max_control_json_bytes(),
            max_raw_query_bytes: driver.max_raw_query_bytes(),
            max_runtime_term_bytes: driver.max_runtime_term_bytes(),
        }
    }
}

impl SdkSessionOptions {
    fn driver(self) -> DriverOptions {
        DriverOptions::default()
            .with_control_submission_budget(self.control_submission_budget)
            .with_max_inbound_text_bytes(self.max_inbound_text_bytes)
            .with_max_transcript_bytes(self.max_transcript_bytes)
            .with_max_control_json_bytes(self.max_control_json_bytes)
            .with_max_raw_query_bytes(self.max_raw_query_bytes)
            .with_max_runtime_term_bytes(self.max_runtime_term_bytes)
    }

    fn runtime(self) -> RuntimeOptions {
        RuntimeOptions::default().with_acknowledgement_timeout(self.acknowledgement_timeout)
    }
}

pub struct SdkSession {
    policy: SdkPolicy,
    driver: RealtimeDriver,
}

impl SdkSession {
    pub fn new(policy: SdkPolicy, options: SdkSessionOptions) -> Result<Self, SdkError> {
        let driver = RealtimeDriver::with_plan_and_runtime_options(
            Arc::clone(&policy.plan),
            options.driver(),
            options.runtime(),
        )?;
        Ok(Self { policy, driver })
    }

    pub fn connection_plan(&mut self) -> Result<SdkConnectionPlan, SdkError> {
        Ok(match self.driver.connection_plan(Instant::now())? {
            ConnectionPlan::RawFluxV2 {
                epoch,
                transition_id,
                query_pairs,
                listen_config_query_bytes,
            } => SdkConnectionPlan::RawFluxV2 {
                epoch: epoch.get(),
                transition_id: transition_id.get(),
                query_pairs: query_pairs
                    .into_iter()
                    .map(|pair| SdkQueryPair {
                        name: pair.name,
                        value: pair.value,
                    })
                    .collect(),
                listen_config_query_bytes,
            },
            ConnectionPlan::VoiceAgent { epoch } => {
                SdkConnectionPlan::VoiceAgent { epoch: epoch.get() }
            }
            _ => {
                return Err(SdkError::new(
                    "UNSUPPORTED_CONNECTION_PLAN",
                    "unsupported connection plan",
                ));
            }
        })
    }

    pub fn transport_opened(&mut self, epoch: u64) -> Result<SdkOutcome, SdkError> {
        let epoch = self.checked_epoch(epoch)?;
        let outcome = self.driver.transport_opened(epoch, Instant::now())?;
        Ok(self.outcome(outcome))
    }

    pub fn provider_message(
        &mut self,
        epoch: u64,
        message: &str,
        sink: &mut impl SdkControlSink,
    ) -> Result<SdkOutcome, SdkError> {
        let epoch = self.checked_epoch(epoch)?;
        self.step(
            DriverInput::ProviderText {
                epoch,
                json: message,
            },
            sink,
        )
    }

    pub fn application_event(
        &mut self,
        event: &str,
        attributes: &[SdkEventAttribute],
        sink: &mut impl SdkControlSink,
    ) -> Result<SdkOutcome, SdkError> {
        let event = self.policy.plan.event_handle(event).ok_or_else(|| {
            SdkError::new(
                "UNKNOWN_EVENT",
                format!("unknown application event {event:?}"),
            )
        })?;
        let attributes = attributes
            .iter()
            .map(|attribute| EventAttribute {
                name: attribute.name.as_str(),
                value: match &attribute.value {
                    SdkAttributeValue::String(value) => AttributeValueRef::String(value),
                    SdkAttributeValue::Integer(value) => AttributeValueRef::Integer(*value),
                    SdkAttributeValue::Boolean(value) => AttributeValueRef::Boolean(*value),
                },
            })
            .collect::<Vec<_>>();
        self.step(
            DriverInput::Trigger(TriggerInput::ApplicationEvent(ApplicationEvent {
                event,
                attributes: &attributes,
            })),
            sink,
        )
    }

    pub fn committed_transcript(
        &mut self,
        speaker: SdkSpeaker,
        text: &str,
        detected_languages: &[String],
        sink: &mut impl SdkControlSink,
    ) -> Result<SdkOutcome, SdkError> {
        let transcript = TriggerInput::Transcript(CommittedTranscript {
            speaker: match speaker {
                SdkSpeaker::User => TranscriptSpeaker::User,
                SdkSpeaker::Assistant => TranscriptSpeaker::Assistant,
            },
            text,
        });
        if detected_languages.is_empty() {
            return self.step(DriverInput::Trigger(transcript), sink);
        }
        let languages = detected_languages
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        let inputs = [
            transcript,
            TriggerInput::Language(LanguageObservation {
                languages: &languages,
            }),
        ];
        let now = Instant::now();
        let mut sink = SinkAdapter(sink);
        let outcome = self.driver.step_trigger_batch(now, &inputs, &mut sink)?;
        Ok(self.outcome(outcome))
    }

    pub fn turn_signal(
        &mut self,
        signal: SdkTurnSignal,
        sink: &mut impl SdkControlSink,
    ) -> Result<SdkOutcome, SdkError> {
        self.step(
            DriverInput::Trigger(TriggerInput::Turn(match signal {
                SdkTurnSignal::UserStarted => TurnSignal::UserStarted,
                SdkTurnSignal::UserEnded => TurnSignal::UserEnded,
            })),
            sink,
        )
    }

    pub fn language_observation(
        &mut self,
        languages: &[String],
        sink: &mut impl SdkControlSink,
    ) -> Result<SdkOutcome, SdkError> {
        let languages = languages.iter().map(String::as_str).collect::<Vec<_>>();
        self.step(
            DriverInput::Trigger(TriggerInput::Language(LanguageObservation {
                languages: &languages,
            })),
            sink,
        )
    }

    pub fn before_audio(
        &mut self,
        sink: &mut impl SdkControlSink,
    ) -> Result<SdkAudioGate, SdkError> {
        let now = Instant::now();
        let mut sink = SinkAdapter(sink);
        Ok(match self.driver.before_audio(now, &mut sink)? {
            AudioGate::Allowed(permit) => SdkAudioGate::Allowed {
                epoch: permit.epoch().get(),
            },
            AudioGate::Blocked { reason, deadline } => SdkAudioGate::Blocked {
                reason: block_reason_code(reason).to_owned(),
                deadline_in_ms: deadline.map(|at| delay_ms(now, at)),
            },
            AudioGate::ReconnectRequired => SdkAudioGate::NeedsReconnect,
            _ => {
                return Err(SdkError::new(
                    "UNSUPPORTED_AUDIO_GATE",
                    "unsupported audio gate",
                ));
            }
        })
    }

    pub fn handle_deadline(
        &mut self,
        sink: &mut impl SdkControlSink,
    ) -> Result<SdkOutcome, SdkError> {
        let now = Instant::now();
        let outcome = self.driver.handle_deadline(now)?;
        if self.driver.snapshot().runtime.status != SessionStatus::Ready {
            return Ok(self.outcome(outcome));
        }
        let mut sink = SinkAdapter(sink);
        let mut driven = self.driver.drive_control(now, &mut sink)?;
        driven.input = outcome.input;
        driven.decision = outcome.decision;
        driven.provider = outcome.provider;
        Ok(self.outcome(driven))
    }

    pub fn set_manual_phase(
        &mut self,
        phase: &str,
        sink: &mut impl SdkControlSink,
    ) -> Result<SdkOutcome, SdkError> {
        let now = Instant::now();
        let mut sink = SinkAdapter(sink);
        let outcome = self.driver.set_manual_phase(phase, now, &mut sink)?;
        Ok(self.outcome(outcome))
    }

    pub fn set_manual_baseline(
        &mut self,
        sink: &mut impl SdkControlSink,
    ) -> Result<SdkOutcome, SdkError> {
        let now = Instant::now();
        let mut sink = SinkAdapter(sink);
        let outcome = self.driver.set_manual_baseline(now, &mut sink)?;
        Ok(self.outcome(outcome))
    }

    pub fn clear_manual_override(
        &mut self,
        sink: &mut impl SdkControlSink,
    ) -> Result<SdkOutcome, SdkError> {
        let now = Instant::now();
        let mut sink = SinkAdapter(sink);
        let outcome = self.driver.clear_manual_override(now, &mut sink)?;
        Ok(self.outcome(outcome))
    }

    pub fn clear_group(
        &mut self,
        group: &str,
        sink: &mut impl SdkControlSink,
    ) -> Result<SdkOutcome, SdkError> {
        let group = self.policy.plan.group_handle(group).ok_or_else(|| {
            SdkError::new(
                "UNKNOWN_GROUP",
                format!("unknown automation group {group:?}"),
            )
        })?;
        let now = Instant::now();
        let mut sink = SinkAdapter(sink);
        let outcome = self.driver.clear_group(group, now, &mut sink)?;
        Ok(self.outcome(outcome))
    }

    pub fn replace_context(
        &mut self,
        slot: &str,
        terms: Vec<SdkRuntimeTerm>,
        sink: &mut impl SdkControlSink,
    ) -> Result<SdkOutcome, SdkError> {
        let slot = self.policy.plan.context_slot_handle(slot).ok_or_else(|| {
            SdkError::new(
                "UNKNOWN_CONTEXT_SLOT",
                format!("unknown context slot {slot:?}"),
            )
        })?;
        self.driver.replace_context(
            slot,
            terms
                .into_iter()
                .map(|term| RuntimeTerm {
                    value: term.value,
                    priority: term.priority,
                })
                .collect(),
        )?;
        self.drive_control(sink)
    }

    pub fn clear_context(
        &mut self,
        slot: &str,
        sink: &mut impl SdkControlSink,
    ) -> Result<SdkOutcome, SdkError> {
        let slot = self.policy.plan.context_slot_handle(slot).ok_or_else(|| {
            SdkError::new(
                "UNKNOWN_CONTEXT_SLOT",
                format!("unknown context slot {slot:?}"),
            )
        })?;
        self.driver.clear_context(slot)?;
        self.drive_control(sink)
    }

    pub fn reset_language_lock(
        &mut self,
        sink: &mut impl SdkControlSink,
    ) -> Result<SdkOutcome, SdkError> {
        let now = Instant::now();
        let mut sink = SinkAdapter(sink);
        let outcome = self.driver.reset_language_lock(now, &mut sink)?;
        Ok(self.outcome(outcome))
    }

    pub fn retry_rejected_selection(
        &mut self,
        sink: &mut impl SdkControlSink,
    ) -> Result<SdkOutcome, SdkError> {
        self.driver.retry_rejected_selection()?;
        self.drive_control(sink)
    }

    pub fn transport_lost(
        &mut self,
        epoch: u64,
        kind: SdkTransportFailureKind,
        message: Option<String>,
        sink: &mut impl SdkControlSink,
    ) -> Result<SdkOutcome, SdkError> {
        let epoch = self.checked_epoch(epoch)?;
        let mut failure = TransportFailure::new(match kind {
            SdkTransportFailureKind::Disconnected => TransportFailureKind::Disconnected,
            SdkTransportFailureKind::WriteFailed => TransportFailureKind::WriteFailed,
            SdkTransportFailureKind::BackpressureTimeout => {
                TransportFailureKind::BackpressureTimeout
            }
            SdkTransportFailureKind::ProtocolError => TransportFailureKind::ProtocolError,
        });
        if let Some(message) = message {
            failure = failure.with_message(message);
        }
        self.step(
            DriverInput::TransportLost {
                epoch,
                failure: &failure,
            },
            sink,
        )
    }

    pub fn restart_connection(&mut self) -> Result<u64, SdkError> {
        Ok(self.driver.restart_connection()?.get())
    }

    pub fn snapshot(&self) -> SdkSnapshot {
        snapshot_from(&self.policy.policy, self.driver.snapshot())
    }

    pub fn explain_last_decision(&self) -> Value {
        let explanation = self.driver.automation().explain_last_decision();
        json!({
            "status": decision_status_code(explanation.status),
            "source": format!("{:?}", explanation.source).to_ascii_lowercase(),
            "sequence": explanation.sequence.map(|sequence| sequence.0.to_string()),
            "winning_rule_handle": explanation.winning_rule.map(|rule| rule.0),
            "group_handle": explanation.group.map(|group| group.0),
            "lifetime": explanation.lifetime.map(|lifetime| format!("{lifetime:?}").to_ascii_lowercase()),
            "priority": explanation.priority,
            "matched_rules": explanation.matched_rules,
            "language_lock": explanation.language_lock,
            "selected": target_value(&self.policy.policy, explanation.selected),
        })
    }

    fn checked_epoch(&self, epoch: u64) -> Result<ConnectionEpoch, SdkError> {
        let current = self.driver.snapshot().epoch;
        if current.get() != epoch {
            return Err(SdkError::new(
                "STALE_EPOCH",
                format!(
                    "transport epoch {epoch} does not match current epoch {}",
                    current.get()
                ),
            ));
        }
        Ok(current)
    }

    fn step(
        &mut self,
        input: DriverInput<'_>,
        sink: &mut impl SdkControlSink,
    ) -> Result<SdkOutcome, SdkError> {
        let now = Instant::now();
        let mut sink = SinkAdapter(sink);
        let outcome = self.driver.step(now, input, &mut sink)?;
        Ok(self.outcome(outcome))
    }

    fn drive_control(&mut self, sink: &mut impl SdkControlSink) -> Result<SdkOutcome, SdkError> {
        let now = Instant::now();
        let mut sink = SinkAdapter(sink);
        let outcome = self.driver.drive_control(now, &mut sink)?;
        Ok(self.outcome(outcome))
    }

    fn outcome(&self, outcome: DriverOutcome) -> SdkOutcome {
        let now = Instant::now();
        SdkOutcome {
            input: outcome.input.code().to_owned(),
            control: outcome.control.code().to_owned(),
            decision: outcome
                .decision
                .map(|decision| decision_status_code(decision.status).to_owned()),
            provider: outcome
                .provider
                .as_ref()
                .map(provider_outcome_code)
                .map(str::to_owned),
            deadline: outcome.deadline.map(|deadline| sdk_deadline(now, deadline)),
            snapshot: self.snapshot(),
        }
    }
}

pub trait SdkControlSink {
    fn readiness(&mut self) -> SdkSinkReadiness;
    fn submit(&mut self, command: SdkControlCommand) -> SdkSubmissionResult;
}

struct SinkAdapter<'a, S>(&'a mut S);

impl<S: SdkControlSink> ControlSink for SinkAdapter<'_, S> {
    fn readiness(&mut self) -> SinkReadiness {
        match self.0.readiness() {
            SdkSinkReadiness::Ready => SinkReadiness::Ready,
            SdkSinkReadiness::Backpressured => SinkReadiness::Backpressured,
        }
    }

    fn submit(&mut self, command: DriverCommand<'_>) -> SubmissionResult {
        let command = match command {
            DriverCommand::VoiceAgentSettings {
                transition_id,
                epoch,
                listen,
            } => SdkControlCommand {
                kind: SdkControlCommandKind::VoiceAgentSettings,
                transition_id: transition_id.get(),
                epoch: epoch.get(),
                target: None,
                json: serde_json::to_string(&listen).expect("provider artifacts serialize"),
                payload: serde_json::to_value(listen).expect("provider artifacts serialize"),
            },
            DriverCommand::ControlJson {
                transition_id,
                epoch,
                target,
                json,
            } => SdkControlCommand {
                kind: SdkControlCommandKind::ControlJson,
                transition_id: transition_id.get(),
                epoch: epoch.get(),
                target: Some(target_value_unresolved(target)),
                json: String::from_utf8(json.to_vec()).expect("provider JSON is UTF-8"),
                payload: serde_json::from_slice(json).expect("provider JSON is valid"),
            },
            _ => return SubmissionResult::PossiblySent,
        };
        match self.0.submit(command) {
            SdkSubmissionResult::Accepted => SubmissionResult::Accepted,
            SdkSubmissionResult::DefinitelyNotSent => SubmissionResult::DefinitelyNotSent,
            SdkSubmissionResult::PossiblySent => SubmissionResult::PossiblySent,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SdkSinkReadiness {
    Ready,
    Backpressured,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SdkSubmissionResult {
    Accepted,
    DefinitelyNotSent,
    PossiblySent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SdkSpeaker {
    User,
    Assistant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SdkTurnSignal {
    UserStarted,
    UserEnded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SdkTransportFailureKind {
    Disconnected,
    WriteFailed,
    BackpressureTimeout,
    ProtocolError,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdkEventAttribute {
    pub name: String,
    pub value: SdkAttributeValue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SdkAttributeValue {
    String(String),
    Integer(i64),
    Boolean(bool),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SdkRuntimeTerm {
    pub value: String,
    pub priority: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SdkQueryPair {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SdkConnectionPlan {
    RawFluxV2 {
        #[serde(with = "u64_string")]
        epoch: u64,
        #[serde(with = "u64_string")]
        transition_id: u64,
        query_pairs: Vec<SdkQueryPair>,
        listen_config_query_bytes: usize,
    },
    VoiceAgent {
        #[serde(with = "u64_string")]
        epoch: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SdkControlCommandKind {
    VoiceAgentSettings,
    ControlJson,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SdkControlCommand {
    pub kind: SdkControlCommandKind,
    #[serde(with = "u64_string")]
    pub transition_id: u64,
    #[serde(with = "u64_string")]
    pub epoch: u64,
    pub target: Option<Value>,
    pub json: String,
    pub payload: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SdkAudioGate {
    Allowed {
        #[serde(with = "u64_string")]
        epoch: u64,
    },
    Blocked {
        reason: String,
        deadline_in_ms: Option<u64>,
    },
    NeedsReconnect,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SdkDeadline {
    pub kind: String,
    pub delay_ms: u64,
    #[serde(with = "option_u64_string")]
    pub transition_id: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SdkSnapshot {
    pub provider: String,
    pub transport: String,
    #[serde(with = "u64_string")]
    pub epoch: u64,
    pub status: String,
    pub applied: Option<Value>,
    pub desired: Value,
    #[serde(with = "option_u64_string")]
    pub pending_transition_id: Option<u64>,
    pub reconnect_reason: Option<String>,
    pub suppressed_groups: usize,
    pub manual_selection_suppressed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SdkOutcome {
    pub input: String,
    pub control: String,
    pub decision: Option<String>,
    pub provider: Option<String>,
    pub deadline: Option<SdkDeadline>,
    pub snapshot: SdkSnapshot,
}

#[derive(Debug, Error)]
pub enum SdkError {
    #[error("{message}")]
    General { code: &'static str, message: String },
    #[error("policy compilation failed")]
    PolicyCompilation { diagnostics: Vec<Diagnostic> },
}

impl SdkError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self::General {
            code,
            message: message.into(),
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::General { code, .. } => code,
            Self::PolicyCompilation { .. } => "POLICY_COMPILATION_ERROR",
        }
    }

    pub fn diagnostics(&self) -> &[Diagnostic] {
        match self {
            Self::PolicyCompilation { diagnostics } => diagnostics,
            Self::General { .. } => &[],
        }
    }
}

impl From<DriverError> for SdkError {
    fn from(error: DriverError) -> Self {
        Self::new(error.code(), error.to_string())
    }
}

fn sdk_deadline(now: Instant, deadline: DriverDeadline) -> SdkDeadline {
    let (kind, transition_id) = match deadline {
        DriverDeadline::ControlSubmission { .. } => ("control_submission", None),
        DriverDeadline::Acknowledgement { transition_id, .. } => {
            ("acknowledgement", Some(transition_id.get()))
        }
        DriverDeadline::Trigger(_) => ("trigger", None),
        _ => ("unknown", None),
    };
    SdkDeadline {
        kind: kind.to_owned(),
        delay_ms: delay_ms(now, deadline.at()),
        transition_id,
    }
}

fn delay_ms(now: Instant, at: Instant) -> u64 {
    let nanos = at.saturating_duration_since(now).as_nanos();
    u64::try_from(nanos.saturating_add(999_999) / 1_000_000).unwrap_or(u64::MAX)
}

fn snapshot_from(
    policy: &CompiledPolicy,
    snapshot: listen_config_driver::DriverSnapshot,
) -> SdkSnapshot {
    SdkSnapshot {
        provider: provider_code(snapshot.provider).to_owned(),
        transport: format!("{:?}", snapshot.transport).to_ascii_lowercase(),
        epoch: snapshot.epoch.get(),
        status: match snapshot.runtime.status {
            SessionStatus::Ready => "ready",
            SessionStatus::AwaitingAcknowledgement => "awaiting_acknowledgement",
            SessionStatus::NeedsReconnect => "needs_reconnect",
        }
        .to_owned(),
        applied: snapshot
            .runtime
            .applied
            .map(|target| target_value(policy, target)),
        desired: target_value(policy, snapshot.runtime.desired),
        pending_transition_id: snapshot
            .runtime
            .pending
            .map(|pending| pending.transition_id.get()),
        reconnect_reason: snapshot
            .runtime
            .reconnect_reason
            .as_ref()
            .map(reconnect_reason_code)
            .map(str::to_owned),
        suppressed_groups: snapshot.suppressed_groups,
        manual_selection_suppressed: snapshot.manual_selection_suppressed,
    }
}

fn target_value(policy: &CompiledPolicy, target: ListenTarget) -> Value {
    match target {
        ListenTarget::Baseline => json!({"kind": "baseline"}),
        ListenTarget::Phase(handle) => json!({
            "kind": "phase",
            "id": policy.phase_by_handle(handle).map(|phase| phase.id.as_str()),
            "handle": handle.0,
        }),
        ListenTarget::Generated(handle) => json!({
            "kind": "generated",
            "slot": handle.slot,
            "generation": handle.generation,
        }),
        _ => json!({"kind": "unknown"}),
    }
}

fn target_value_unresolved(target: ListenTarget) -> Value {
    match target {
        ListenTarget::Baseline => json!({"kind": "baseline"}),
        ListenTarget::Phase(handle) => json!({"kind": "phase", "handle": handle.0}),
        ListenTarget::Generated(handle) => json!({
            "kind": "generated",
            "slot": handle.slot,
            "generation": handle.generation,
        }),
        _ => json!({"kind": "unknown"}),
    }
}

fn provider_code(provider: ProviderKind) -> &'static str {
    match provider {
        ProviderKind::RawFluxV2 => "raw_flux_v2",
        ProviderKind::VoiceAgent => "voice_agent",
    }
}

fn block_reason_code(reason: BlockReason) -> &'static str {
    match reason {
        BlockReason::TransportClosed => "transport_closed",
        BlockReason::WaitingForWelcome => "waiting_for_welcome",
        BlockReason::WaitingForSettingsApplied => "waiting_for_settings_applied",
        BlockReason::ControlBackpressure => "control_backpressure",
        _ => "unknown",
    }
}

fn decision_status_code(status: listen_config_trigger::DecisionStatus) -> &'static str {
    use listen_config_trigger::DecisionStatus;
    match status {
        DecisionStatus::Selected => "selected",
        DecisionStatus::Unchanged => "unchanged",
        DecisionStatus::Conflict => "conflict",
        DecisionStatus::IgnoredDuplicate => "ignored_duplicate",
        DecisionStatus::IgnoredOutOfOrder => "ignored_out_of_order",
        DecisionStatus::IgnoredStaleEpoch => "ignored_stale_epoch",
        DecisionStatus::DeadlineNotDue => "deadline_not_due",
        DecisionStatus::DeadlineStale => "deadline_stale",
    }
}

fn provider_outcome_code(outcome: &listen_config_runtime::EventOutcome) -> &'static str {
    use listen_config_runtime::EventOutcome;
    match outcome {
        EventOutcome::IgnoredStaleEpoch { .. } => "ignored_stale_epoch",
        EventOutcome::IgnoredUnexpected => "ignored_unexpected",
        EventOutcome::Acknowledged { .. } => "acknowledged",
        EventOutcome::Rejected { .. } => "rejected",
        EventOutcome::ReconnectRequired { .. } => "reconnect_required",
    }
}

fn reconnect_reason_code(reason: &ReconnectReason) -> &'static str {
    match reason {
        ReconnectReason::AcknowledgementTimeout { .. } => "acknowledgement_timeout",
        ReconnectReason::TransportLost(_) => "transport_lost",
        ReconnectReason::InitialConfigurationRejected { .. } => "initial_configuration_rejected",
        ReconnectReason::FluxEchoMismatch { .. } => "flux_echo_mismatch",
        ReconnectReason::ProviderFatal { .. } => "provider_fatal",
        ReconnectReason::AmbiguousSubmission { .. } => "ambiguous_submission",
        _ => "unknown",
    }
}

mod u64_string {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&value.to_string())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

mod option_u64_string {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &Option<u64>, serializer: S) -> Result<S::Ok, S::Error> {
        match value {
            Some(value) => serializer.serialize_some(&value.to_string()),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<u64>, D::Error> {
        Option::<String>::deserialize(deserializer)?
            .map(|value| value.parse().map_err(serde::de::Error::custom))
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const POLICY: &str = r#"
schema_version: listen-config/v1
session:
  provider: raw_flux_v2
  model: flux-general-en
  baseline: {}
phases:
  verify:
    profile: deepgram/high-reliability
automation:
  events:
    asked_code: { attributes: {} }
  rules:
    collect_code:
      on: { event: asked_code }
      select: verify
      group: workflow
      priority: 100
      lifetime: persistent
"#;

    struct AcceptingSink(Vec<SdkControlCommand>);

    impl SdkControlSink for AcceptingSink {
        fn readiness(&mut self) -> SdkSinkReadiness {
            SdkSinkReadiness::Ready
        }

        fn submit(&mut self, command: SdkControlCommand) -> SdkSubmissionResult {
            self.0.push(command);
            SdkSubmissionResult::Accepted
        }
    }

    #[test]
    fn raw_flux_lifecycle_and_event_are_owned() {
        let policy = SdkPolicy::from_yaml(POLICY).unwrap();
        let mut session = SdkSession::new(policy, SdkSessionOptions::default()).unwrap();
        let plan = session.connection_plan().unwrap();
        let SdkConnectionPlan::RawFluxV2 { epoch, .. } = plan else {
            panic!("expected Raw Flux plan")
        };
        session.transport_opened(epoch).unwrap();
        let mut sink = AcceptingSink(Vec::new());
        let outcome = session
            .application_event("asked_code", &[], &mut sink)
            .unwrap();
        assert_eq!(outcome.control, "UNCHANGED");
        assert_eq!(outcome.snapshot.desired["kind"], "phase");
    }

    #[test]
    fn invalid_policy_preserves_all_diagnostics() {
        let error = match SdkPolicy::from_yaml("schema_version: wrong") {
            Ok(_) => panic!("invalid policy compiled"),
            Err(error) => error,
        };
        assert!(!error.diagnostics().is_empty() || error.code() == "POLICY_PARSE_ERROR");
    }

    #[test]
    fn voice_agent_settings_gate_is_preserved() {
        let policy = SdkPolicy::from_yaml(
            r#"
schema_version: listen-config/v1
session:
  provider: voice_agent
  model: flux-general-en
  baseline: {}
"#,
        )
        .unwrap();
        let mut session = SdkSession::new(policy, SdkSessionOptions::default()).unwrap();
        let SdkConnectionPlan::VoiceAgent { epoch } = session.connection_plan().unwrap() else {
            panic!("expected Voice Agent plan")
        };
        session.transport_opened(epoch).unwrap();
        let mut sink = AcceptingSink(Vec::new());
        assert!(matches!(
            session.before_audio(&mut sink).unwrap(),
            SdkAudioGate::Blocked { ref reason, .. } if reason == "waiting_for_welcome"
        ));
        let welcome = session
            .provider_message(epoch, r#"{"type":"Welcome","request_id":"sdk"}"#, &mut sink)
            .unwrap();
        assert_eq!(welcome.control, "SUBMITTED");
        assert_eq!(sink.0.len(), 1);
        assert_eq!(sink.0[0].kind, SdkControlCommandKind::VoiceAgentSettings);
        assert_eq!(sink.0[0].payload["provider"]["type"], "deepgram");
        assert!(matches!(
            session.before_audio(&mut sink).unwrap(),
            SdkAudioGate::Blocked { ref reason, .. } if reason == "waiting_for_settings_applied"
        ));
        session
            .provider_message(epoch, r#"{"type":"SettingsApplied"}"#, &mut sink)
            .unwrap();
        assert!(matches!(
            session.before_audio(&mut sink).unwrap(),
            SdkAudioGate::Allowed { .. }
        ));
    }
}
