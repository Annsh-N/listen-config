#![forbid(unsafe_code)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use listen_config_core::{Compiler, Model, PolicyBuilder, ProviderKind};
use listen_config_deepgram::VoiceAgentListenVersion;
use listen_config_driver::{
    AudioGate, BlockReason, ConnectionPlan, ControlSink, DriverCommand, DriverControlEvent,
    DriverInput, DriverInputEvent, DriverOptions, RealtimeDriver, SinkReadiness, SubmissionResult,
    TransportStatus,
};
use listen_config_runtime::{ConnectionEpoch, ListenTarget, SessionStatus};
use listen_config_schema::parse_yaml;
use listen_config_trigger::{ApplicationEvent, RuntimeTerm, TriggerInput};

const RAW_POLICY: &str = r#"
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
    collect: {}
  rules:
    collect:
      on:
        event: collect
      select: verify
      priority: 100
      lifetime: persistent
"#;

const LATEST_WINS_POLICY: &str = r#"
schema_version: listen-config/v1
session:
  provider: raw_flux_v2
  model: flux-general-en
  baseline: {}
phases:
  phase_a:
    overrides:
      eot_threshold: 0.8
      eot_timeout_ms: 7000
  phase_b:
    overrides:
      eot_threshold: 0.9
      eot_timeout_ms: 9000
automation:
  events:
    select_a: {}
    select_b: {}
  rules:
    select_a:
      on: { event: select_a }
      select: phase_a
      group: workflow
      priority: 100
      lifetime: persistent
    select_b:
      on: { event: select_b }
      select: phase_b
      group: workflow
      priority: 100
      lifetime: persistent
"#;

const CONTEXT_POLICY: &str = r#"
schema_version: listen-config/v1
session:
  provider: raw_flux_v2
  model: flux-general-en
  baseline: {}
phases:
  lookup:
    runtime_context_slots: [catalog]
automation:
  context_slots:
    catalog:
      max_terms: 10
"#;

const MULTI_GROUP_POLICY: &str = r#"
schema_version: listen-config/v1
session:
  provider: raw_flux_v2
  model: flux-general-en
  baseline: {}
phases:
  phase_a:
    overrides: { eot_threshold: 0.8, eot_timeout_ms: 7000 }
  phase_b:
    overrides: { eot_threshold: 0.9, eot_timeout_ms: 9000 }
automation:
  events:
    select_a: {}
    select_b: {}
  rules:
    select_a:
      on: { event: select_a }
      select: phase_a
      group: group_a
      priority: 100
      lifetime: persistent
    select_b:
      on: { event: select_b }
      select: phase_b
      group: group_b
      priority: 200
      lifetime: persistent
"#;

const VOICE_CONTEXT_POLICY: &str = r#"
schema_version: listen-config/v1
session:
  provider: voice_agent
  model: flux-general-en
  baseline: {}
phases:
  lookup:
    runtime_context_slots: [catalog]
automation:
  fallback: lookup
  context_slots:
    catalog:
      max_terms: 100
"#;

const RAW_CONTEXT_LIMIT_POLICY: &str = r#"
schema_version: listen-config/v1
session:
  provider: raw_flux_v2
  model: flux-general-en
  baseline: {}
phases:
  lookup:
    runtime_context_slots: [catalog]
automation:
  fallback: lookup
  context_slots:
    catalog:
      max_terms: 10
"#;

#[derive(Default)]
struct TestSink {
    readiness: Option<SinkReadiness>,
    result: Option<SubmissionResult>,
    json: Vec<String>,
    settings: usize,
}

impl TestSink {
    fn ready() -> Self {
        Self {
            readiness: Some(SinkReadiness::Ready),
            result: Some(SubmissionResult::Accepted),
            ..Self::default()
        }
    }
}

impl ControlSink for TestSink {
    fn readiness(&mut self) -> SinkReadiness {
        self.readiness.unwrap_or(SinkReadiness::Ready)
    }

    fn submit(&mut self, command: DriverCommand<'_>) -> SubmissionResult {
        match command {
            DriverCommand::VoiceAgentSettings { listen, .. } => {
                self.settings += 1;
                assert_eq!(listen.provider.version, VoiceAgentListenVersion::V2);
            }
            DriverCommand::ControlJson { json, .. } => {
                self.json.push(String::from_utf8(json.to_vec()).unwrap());
            }
            _ => unreachable!("test sink received an unsupported command"),
        }
        self.result.unwrap_or(SubmissionResult::Accepted)
    }
}

fn raw_driver() -> RealtimeDriver {
    let policy = Arc::new(
        Compiler::new()
            .compile(&parse_yaml(RAW_POLICY).unwrap())
            .unwrap(),
    );
    RealtimeDriver::new(policy).unwrap()
}

fn open_raw(driver: &mut RealtimeDriver, now: Instant) -> ConnectionEpoch {
    let ConnectionPlan::RawFluxV2 {
        epoch, query_pairs, ..
    } = driver.connection_plan(now).unwrap()
    else {
        unreachable!()
    };
    assert!(query_pairs.iter().any(|pair| pair.name == "model"));
    let _ = driver.transport_opened(epoch, now).unwrap();
    epoch
}

fn acknowledge_raw(driver: &mut RealtimeDriver, epoch: ConnectionEpoch, now: Instant) {
    let mut sink = TestSink::ready();
    let _ = driver
        .step(
            now,
            DriverInput::ProviderText {
                epoch,
                json: r#"{"type":"Connected","request_id":"request","sequence_id":0}"#,
            },
            &mut sink,
        )
        .unwrap();
}

#[test]
fn raw_flux_audio_can_flow_after_open_and_control_precedes_later_audio() {
    let now = Instant::now();
    let mut driver = raw_driver();
    let epoch = open_raw(&mut driver, now);
    let mut sink = TestSink::ready();
    assert!(matches!(
        driver.before_audio(now, &mut sink).unwrap(),
        AudioGate::Allowed(_)
    ));
    acknowledge_raw(&mut driver, epoch, now);

    let event = driver.automation().plan().event_handle("collect").unwrap();
    let outcome = driver
        .step(
            now,
            DriverInput::Trigger(TriggerInput::ApplicationEvent(ApplicationEvent {
                event,
                attributes: &[],
            })),
            &mut sink,
        )
        .unwrap();
    assert_eq!(outcome.input, DriverInputEvent::SelectionProcessed);
    assert_eq!(outcome.control, DriverControlEvent::Submitted);
    assert_eq!(sink.json.len(), 1);
    assert!(sink.json[0].contains("Configure"));
    assert!(matches!(
        driver.before_audio(now, &mut sink).unwrap(),
        AudioGate::Allowed(_)
    ));
}

#[test]
fn raw_flux_acknowledgement_budget_starts_when_transport_opens() {
    let planned_at = Instant::now();
    let opened_at = planned_at + Duration::from_secs(20);
    let mut driver = raw_driver();
    let ConnectionPlan::RawFluxV2 {
        epoch,
        transition_id,
        ..
    } = driver.connection_plan(planned_at).unwrap()
    else {
        unreachable!()
    };
    assert!(driver.next_deadline().is_none());

    let opened = driver.transport_opened(epoch, opened_at).unwrap();
    let pending = driver.snapshot().runtime.pending.unwrap();
    assert_eq!(pending.transition_id, transition_id);
    assert_eq!(pending.deadline, opened_at + Duration::from_secs(5));
    assert_eq!(opened.deadline.unwrap().at(), pending.deadline);
    assert_eq!(
        driver
            .handle_deadline(planned_at + Duration::from_secs(5))
            .unwrap()
            .input,
        DriverInputEvent::Unchanged
    );
}

#[test]
fn provider_frames_cannot_mutate_an_opening_connection() {
    let now = Instant::now();
    let mut driver = raw_driver();
    let ConnectionPlan::RawFluxV2 { epoch, .. } = driver.connection_plan(now).unwrap() else {
        unreachable!()
    };
    let pending = driver.snapshot().runtime.pending;
    let error = driver
        .step(
            now,
            DriverInput::ProviderText {
                epoch,
                json: r#"{"type":"Connected","request_id":"early","sequence_id":0}"#,
            },
            &mut TestSink::ready(),
        )
        .unwrap_err();
    assert!(matches!(
        error,
        listen_config_driver::DriverError::TransportNotOpen
    ));
    assert_eq!(driver.snapshot().runtime.pending, pending);
}

#[test]
fn voice_agent_blocks_audio_until_welcome_settings_and_acknowledgement() {
    let policy = Arc::new(
        Compiler::new()
            .compile(&PolicyBuilder::new(ProviderKind::VoiceAgent, Model::FluxGeneralEn).build())
            .unwrap(),
    );
    let now = Instant::now();
    let mut driver = RealtimeDriver::new(policy).unwrap();
    let ConnectionPlan::VoiceAgent { epoch } = driver.connection_plan(now).unwrap() else {
        unreachable!()
    };
    let _ = driver.transport_opened(epoch, now).unwrap();
    let mut sink = TestSink::ready();
    assert_eq!(
        driver.before_audio(now, &mut sink).unwrap(),
        AudioGate::Blocked {
            reason: BlockReason::WaitingForWelcome,
            deadline: None,
        }
    );

    let outcome = driver
        .step(
            now,
            DriverInput::ProviderText {
                epoch,
                json: r#"{"type":"Welcome","request_id":"request"}"#,
            },
            &mut sink,
        )
        .unwrap();
    assert_eq!(outcome.control, DriverControlEvent::Submitted);
    assert_eq!(sink.settings, 1);
    assert!(matches!(
        driver.before_audio(now, &mut sink).unwrap(),
        AudioGate::Blocked {
            reason: BlockReason::WaitingForSettingsApplied,
            ..
        }
    ));

    let _ = driver
        .step(
            now,
            DriverInput::ProviderText {
                epoch,
                json: r#"{"type":"SettingsApplied"}"#,
            },
            &mut sink,
        )
        .unwrap();
    assert!(matches!(
        driver.before_audio(now, &mut sink).unwrap(),
        AudioGate::Allowed(_)
    ));
}

#[test]
fn backpressure_blocks_audio_and_expires_to_reconnect() {
    let now = Instant::now();
    let mut driver = raw_driver();
    let epoch = open_raw(&mut driver, now);
    acknowledge_raw(&mut driver, epoch, now);
    let event = driver.automation().plan().event_handle("collect").unwrap();
    let mut sink = TestSink {
        readiness: Some(SinkReadiness::Backpressured),
        ..TestSink::default()
    };
    let _ = driver
        .step(
            now,
            DriverInput::Trigger(TriggerInput::ApplicationEvent(ApplicationEvent {
                event,
                attributes: &[],
            })),
            &mut sink,
        )
        .unwrap();
    assert!(matches!(
        driver.before_audio(now, &mut sink).unwrap(),
        AudioGate::Blocked {
            reason: BlockReason::ControlBackpressure,
            ..
        }
    ));
    assert_eq!(
        driver
            .before_audio(now + Duration::from_millis(100), &mut sink)
            .unwrap(),
        AudioGate::ReconnectRequired
    );
    assert_eq!(driver.snapshot().transport, TransportStatus::NeedsReconnect);
}

#[test]
fn possibly_sent_submission_never_retries_blindly() {
    let now = Instant::now();
    let mut driver = raw_driver();
    let epoch = open_raw(&mut driver, now);
    acknowledge_raw(&mut driver, epoch, now);
    let event = driver.automation().plan().event_handle("collect").unwrap();
    let mut sink = TestSink {
        readiness: Some(SinkReadiness::Ready),
        result: Some(SubmissionResult::PossiblySent),
        ..TestSink::default()
    };
    let outcome = driver
        .step(
            now,
            DriverInput::Trigger(TriggerInput::ApplicationEvent(ApplicationEvent {
                event,
                attributes: &[],
            })),
            &mut sink,
        )
        .unwrap();
    assert_eq!(outcome.control, DriverControlEvent::ReconnectRequired);
    assert_eq!(
        driver.snapshot().runtime.status,
        SessionStatus::NeedsReconnect
    );
}

#[test]
fn rejected_automatic_configuration_is_suppressed_until_explicit_retry() {
    let now = Instant::now();
    let mut driver = raw_driver();
    let epoch = open_raw(&mut driver, now);
    acknowledge_raw(&mut driver, epoch, now);
    let event = driver.automation().plan().event_handle("collect").unwrap();
    let mut sink = TestSink::ready();
    let _ = driver
        .step(
            now,
            DriverInput::Trigger(TriggerInput::ApplicationEvent(ApplicationEvent {
                event,
                attributes: &[],
            })),
            &mut sink,
        )
        .unwrap();
    assert!(driver.automation().explain_last_decision().group.is_some());
    let rejected = driver
        .step(
            now,
            DriverInput::ProviderText {
                epoch,
                json: r#"{"type":"ConfigureFailure","sequence_id":1,"code":"INVALID","description":"rejected"}"#,
            },
            &mut sink,
        )
        .unwrap();
    assert_eq!(rejected.input, DriverInputEvent::ProviderRejected);
    assert_eq!(rejected.control, DriverControlEvent::SelectionSuppressed);
    assert_eq!(sink.json.len(), 1);
    assert_eq!(driver.snapshot().suppressed_groups, 1);
    assert!(driver.retry_rejected_selection().unwrap().is_some());
    let retried = driver.drive_control(now, &mut sink).unwrap();
    assert_eq!(retried.control, DriverControlEvent::Submitted);
    assert_eq!(sink.json.len(), 2);
}

#[test]
fn rejection_is_attributed_to_the_pending_group_not_the_newest_group() {
    let now = Instant::now();
    let policy = Arc::new(
        Compiler::new()
            .compile(&parse_yaml(MULTI_GROUP_POLICY).unwrap())
            .unwrap(),
    );
    let mut driver = RealtimeDriver::new(policy).unwrap();
    let epoch = open_raw(&mut driver, now);
    acknowledge_raw(&mut driver, epoch, now);
    let event_a = driver.automation().plan().event_handle("select_a").unwrap();
    let event_b = driver.automation().plan().event_handle("select_b").unwrap();
    let group_b = driver.automation().plan().group_handle("group_b").unwrap();
    let mut sink = TestSink::ready();

    let _ = driver
        .step(
            now,
            DriverInput::Trigger(TriggerInput::ApplicationEvent(ApplicationEvent {
                event: event_a,
                attributes: &[],
            })),
            &mut sink,
        )
        .unwrap();
    let _ = driver
        .step(
            now,
            DriverInput::Trigger(TriggerInput::ApplicationEvent(ApplicationEvent {
                event: event_b,
                attributes: &[],
            })),
            &mut sink,
        )
        .unwrap();

    let rejected = driver
        .step(
            now,
            DriverInput::ProviderText {
                epoch,
                json: r#"{"type":"ConfigureFailure","code":"INVALID"}"#,
            },
            &mut sink,
        )
        .unwrap();
    assert_eq!(rejected.input, DriverInputEvent::ProviderRejected);
    assert_eq!(rejected.control, DriverControlEvent::Submitted);
    assert_eq!(driver.snapshot().suppressed_groups, 1);

    let _ = driver
        .step(
            now,
            DriverInput::ProviderText {
                epoch,
                json: r#"{"type":"ConfigureSuccess","thresholds":{"eot_threshold":0.9,"eot_timeout_ms":9000},"keyterms":[],"language_hints":[]}"#,
            },
            &mut sink,
        )
        .unwrap();
    let revealed = driver.clear_group(group_b, now, &mut sink).unwrap();
    assert_eq!(revealed.control, DriverControlEvent::SelectionSuppressed);
}

#[test]
fn complete_voice_context_wire_limit_is_checked_before_mutation() {
    let policy = Arc::new(
        Compiler::new()
            .compile(&parse_yaml(VOICE_CONTEXT_POLICY).unwrap())
            .unwrap(),
    );
    let mut driver = RealtimeDriver::with_options(
        policy,
        DriverOptions::default().with_max_control_json_bytes(512),
    )
    .unwrap();
    let slot = driver
        .automation()
        .plan()
        .context_slot_handle("catalog")
        .unwrap();
    let before_context = driver.automation().context_snapshot(slot).unwrap();
    let before_runtime = driver.snapshot().runtime;
    let terms = (0..100)
        .map(|index| RuntimeTerm::new(format!("catalog-item-{index:03}-long")))
        .collect();

    assert!(driver.replace_context(slot, terms).is_err());
    assert_eq!(
        driver.automation().context_snapshot(slot).unwrap(),
        before_context
    );
    assert_eq!(driver.snapshot().runtime, before_runtime);
}

#[test]
fn complete_raw_query_limit_is_checked_before_context_mutation() {
    let policy = Arc::new(
        Compiler::new()
            .compile(&parse_yaml(RAW_CONTEXT_LIMIT_POLICY).unwrap())
            .unwrap(),
    );
    let mut driver = RealtimeDriver::with_options(
        policy,
        DriverOptions::default().with_max_raw_query_bytes(512),
    )
    .unwrap();
    let slot = driver
        .automation()
        .plan()
        .context_slot_handle("catalog")
        .unwrap();
    let before_context = driver.automation().context_snapshot(slot).unwrap();
    let before_runtime = driver.snapshot().runtime;
    let terms = vec![
        RuntimeTerm::new("a".repeat(220)),
        RuntimeTerm::new("b".repeat(220)),
    ];

    assert!(matches!(
        driver.replace_context(slot, terms),
        Err(listen_config_driver::DriverError::RawQueryTooLarge { .. })
    ));
    assert_eq!(
        driver.automation().context_snapshot(slot).unwrap(),
        before_context
    );
    assert_eq!(driver.snapshot().runtime, before_runtime);
}

#[test]
fn oversized_provider_frame_is_a_protocol_failure_and_old_epochs_are_rejected() {
    let now = Instant::now();
    let options = DriverOptions::default().with_max_inbound_text_bytes(32);
    let policy = Arc::new(
        Compiler::new()
            .compile(&parse_yaml(RAW_POLICY).unwrap())
            .unwrap(),
    );
    let mut driver = RealtimeDriver::with_options(policy, options).unwrap();
    let epoch = open_raw(&mut driver, now);
    let mut sink = TestSink::ready();
    assert!(
        driver
            .step(
                now,
                DriverInput::ProviderText {
                    epoch,
                    json: r#"{"type":"Connected","request_id":"this-is-too-long","sequence_id":0}"#,
                },
                &mut sink,
            )
            .is_err()
    );
    assert_eq!(driver.snapshot().transport, TransportStatus::NeedsReconnect);
    let new_epoch = driver.restart_connection().unwrap();
    assert_ne!(epoch, new_epoch);
    assert!(
        driver
            .step(
                now,
                DriverInput::ProviderText {
                    epoch,
                    json: r#"{"type":"Connected"}"#,
                },
                &mut sink,
            )
            .is_err()
    );
}

#[test]
fn definitely_unsent_control_stays_replaceable_by_the_latest_target() {
    let now = Instant::now();
    let policy = Arc::new(
        Compiler::new()
            .compile(&parse_yaml(LATEST_WINS_POLICY).unwrap())
            .unwrap(),
    );
    let mut driver = RealtimeDriver::new(policy).unwrap();
    let epoch = open_raw(&mut driver, now);
    acknowledge_raw(&mut driver, epoch, now);
    let event_a = driver.automation().plan().event_handle("select_a").unwrap();
    let event_b = driver.automation().plan().event_handle("select_b").unwrap();

    let mut unsent = TestSink {
        readiness: Some(SinkReadiness::Ready),
        result: Some(SubmissionResult::DefinitelyNotSent),
        ..TestSink::default()
    };
    let first = driver
        .step(
            now,
            DriverInput::Trigger(TriggerInput::ApplicationEvent(ApplicationEvent {
                event: event_a,
                attributes: &[],
            })),
            &mut unsent,
        )
        .unwrap();
    assert_eq!(first.control, DriverControlEvent::Backpressured);
    assert_eq!(driver.snapshot().runtime.status, SessionStatus::Ready);
    assert!(driver.snapshot().runtime.pending.is_none());

    let mut accepted = TestSink::ready();
    let second = driver
        .step(
            now,
            DriverInput::Trigger(TriggerInput::ApplicationEvent(ApplicationEvent {
                event: event_b,
                attributes: &[],
            })),
            &mut accepted,
        )
        .unwrap();
    assert_eq!(second.control, DriverControlEvent::Submitted);
    assert_eq!(accepted.json.len(), 1);
    assert!(accepted.json[0].contains(r#""eot_threshold":0.9"#));
    let phase_b = driver
        .automation()
        .plan()
        .policy()
        .phase_handle("phase_b")
        .unwrap();
    assert_eq!(
        driver.snapshot().runtime.pending.unwrap().target,
        ListenTarget::Phase(phase_b)
    );
}

#[test]
fn oversized_committed_transcript_keeps_turn_boundary_without_matching_text() {
    let policy = Arc::new(
        Compiler::new()
            .compile(&parse_yaml(RAW_POLICY).unwrap())
            .unwrap(),
    );
    let mut driver = RealtimeDriver::with_options(
        policy,
        DriverOptions::default().with_max_transcript_bytes(4),
    )
    .unwrap();
    let now = Instant::now();
    let epoch = open_raw(&mut driver, now);
    acknowledge_raw(&mut driver, epoch, now);
    let mut sink = TestSink::ready();
    let outcome = driver
        .step(
            now,
            DriverInput::ProviderText {
                epoch,
                json: r#"{"type":"TurnInfo","sequence_id":4,"turn_index":1,"event":"EndOfTurn","transcript":"cancel","languages":["en"],"words":[]}"#,
            },
            &mut sink,
        )
        .unwrap();
    assert_eq!(outcome.input, DriverInputEvent::SelectionProcessed);
    assert_eq!(driver.snapshot().runtime.desired, ListenTarget::Baseline);
    assert!(sink.json.is_empty());
}

#[test]
fn oversized_runtime_term_is_rejected_atomically() {
    let policy = Arc::new(
        Compiler::new()
            .compile(&parse_yaml(CONTEXT_POLICY).unwrap())
            .unwrap(),
    );
    let mut driver = RealtimeDriver::with_options(
        policy,
        DriverOptions::default().with_max_runtime_term_bytes(4),
    )
    .unwrap();
    let slot = driver
        .automation()
        .plan()
        .context_slot_handle("catalog")
        .unwrap();
    let before = driver.automation().context_snapshot(slot).unwrap();
    assert!(
        driver
            .replace_context(slot, vec![RuntimeTerm::new("12345")])
            .is_err()
    );
    let after = driver.automation().context_snapshot(slot).unwrap();
    assert_eq!(before, after);
}

#[test]
fn sink_transition_table_matches_the_reference_barrier_model() {
    let cases = [
        (
            SinkReadiness::Backpressured,
            SubmissionResult::Accepted,
            DriverControlEvent::Backpressured,
            SessionStatus::Ready,
            "blocked",
        ),
        (
            SinkReadiness::Ready,
            SubmissionResult::Accepted,
            DriverControlEvent::Submitted,
            SessionStatus::AwaitingAcknowledgement,
            "allowed",
        ),
        (
            SinkReadiness::Ready,
            SubmissionResult::DefinitelyNotSent,
            DriverControlEvent::Backpressured,
            SessionStatus::Ready,
            "blocked",
        ),
        (
            SinkReadiness::Ready,
            SubmissionResult::PossiblySent,
            DriverControlEvent::ReconnectRequired,
            SessionStatus::NeedsReconnect,
            "reconnect",
        ),
    ];

    for (readiness, result, expected_event, expected_status, expected_gate) in cases {
        let now = Instant::now();
        let mut driver = raw_driver();
        let epoch = open_raw(&mut driver, now);
        acknowledge_raw(&mut driver, epoch, now);
        let event = driver.automation().plan().event_handle("collect").unwrap();
        let mut sink = TestSink {
            readiness: Some(readiness),
            result: Some(result),
            ..TestSink::default()
        };
        let outcome = driver
            .step(
                now,
                DriverInput::Trigger(TriggerInput::ApplicationEvent(ApplicationEvent {
                    event,
                    attributes: &[],
                })),
                &mut sink,
            )
            .unwrap();
        assert_eq!(outcome.control, expected_event);
        assert_eq!(driver.snapshot().runtime.status, expected_status);
        let gate = driver.before_audio(now, &mut sink).unwrap();
        match expected_gate {
            "allowed" => assert!(matches!(gate, AudioGate::Allowed(_))),
            "blocked" => assert!(matches!(gate, AudioGate::Blocked { .. })),
            "reconnect" => assert_eq!(gate, AudioGate::ReconnectRequired),
            _ => unreachable!(),
        }
    }
}

#[test]
fn reconnect_plan_freezes_the_newest_target_requested_while_disconnected() {
    let now = Instant::now();
    let policy = Arc::new(
        Compiler::new()
            .compile(&parse_yaml(LATEST_WINS_POLICY).unwrap())
            .unwrap(),
    );
    let mut driver = RealtimeDriver::new(policy).unwrap();
    let epoch = open_raw(&mut driver, now);
    acknowledge_raw(&mut driver, epoch, now);
    let failure = listen_config_runtime::TransportFailure::new(
        listen_config_runtime::TransportFailureKind::Disconnected,
    );
    let _ = driver
        .step(
            now,
            DriverInput::TransportLost {
                epoch,
                failure: &failure,
            },
            &mut TestSink::ready(),
        )
        .unwrap();
    let event_b = driver.automation().plan().event_handle("select_b").unwrap();
    let _ = driver
        .step(
            now,
            DriverInput::Trigger(TriggerInput::ApplicationEvent(ApplicationEvent {
                event: event_b,
                attributes: &[],
            })),
            &mut TestSink::ready(),
        )
        .unwrap();

    let restarted = driver.restart_connection().unwrap();
    let ConnectionPlan::RawFluxV2 {
        epoch, query_pairs, ..
    } = driver.connection_plan(now).unwrap()
    else {
        unreachable!()
    };
    assert_eq!(epoch, restarted);
    assert!(
        query_pairs
            .iter()
            .any(|pair| { pair.name == "eot_threshold" && pair.value == "0.9" })
    );
}

#[test]
fn manual_selection_is_available_without_bypassing_driver_ordering() {
    let now = Instant::now();
    let mut driver = raw_driver();
    let epoch = open_raw(&mut driver, now);
    acknowledge_raw(&mut driver, epoch, now);
    let mut sink = TestSink::ready();
    let outcome = driver.set_manual_phase("verify", now, &mut sink).unwrap();
    assert_eq!(outcome.input, DriverInputEvent::SelectionProcessed);
    assert_eq!(outcome.control, DriverControlEvent::Submitted);
    assert!(outcome.decision.is_some());
    assert_eq!(sink.json.len(), 1);
}
