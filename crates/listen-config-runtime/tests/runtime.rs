#![forbid(unsafe_code)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use listen_config_core::{
    AutomationBuilder, CompiledPolicy, Compiler, ContextSlotDefinition, Model, PhaseBuilder,
    PolicyBuilder, ProviderKind,
};
use listen_config_deepgram::{
    ProviderControlEvent, RawFluxConfigureFailure, RawFluxConfigureSuccess, RawFluxConnected,
    RawFluxThresholdState, VoiceAgentWarning,
};
use listen_config_runtime::{
    EchoField, EventOutcome, GeneratedTarget, GeneratedTargetExplanation, ListenTarget,
    ReconnectReason, RequestOutcome, RuntimeError, RuntimeOptions, RuntimeSession, SessionArtifact,
    SessionState, SessionStatus, Startup, SubmissionDisposition, SubmissionOutcome, TimeoutOutcome,
    TransportFailure, TransportFailureKind, TransportOutcome,
    UPDATE_LISTEN_UNSUPPORTED_FIELDS_CHANGED,
};
use proptest::prelude::*;

fn policy(provider: ProviderKind) -> Arc<CompiledPolicy> {
    let automation = AutomationBuilder::new()
        .context_slot(
            "terms",
            ContextSlotDefinition {
                max_terms: 100,
                default_priority: 50,
            },
        )
        .build();
    let document = PolicyBuilder::new(provider, Model::FluxGeneralMulti)
        .allow_experimental_profiles(true)
        .phase(
            "a",
            PhaseBuilder::new()
                .profile("deepgram/high-reliability")
                .runtime_context_slot("terms")
                .build(),
        )
        .phase(
            "alias",
            PhaseBuilder::new().profile("deepgram/default").build(),
        )
        .phase(
            "b",
            PhaseBuilder::new()
                .profile("listen-config/short-value")
                .build(),
        )
        .phase(
            "c",
            PhaseBuilder::new()
                .profile("listen-config/pause-tolerant")
                .build(),
        )
        .automation(automation)
        .build();
    Arc::new(Compiler::new().compile(&document).unwrap())
}

fn target(policy: &CompiledPolicy, id: &str) -> ListenTarget {
    ListenTarget::Phase(policy.phase_handle(id).unwrap())
}

fn raw_success(policy: &CompiledPolicy, target: ListenTarget) -> ProviderControlEvent {
    let config = match target {
        ListenTarget::Baseline => &policy.baseline,
        ListenTarget::Phase(handle) => &policy.phase_by_handle(handle).unwrap().desired,
        _ => unreachable!("test policy uses only built-in target variants"),
    };
    ProviderControlEvent::RawFluxConfigureSuccess(RawFluxConfigureSuccess {
        request_id: None,
        sequence_id: Some(2),
        thresholds: RawFluxThresholdState {
            eot_threshold: config.eot_threshold,
            eager_eot_threshold: config.eager_eot_threshold,
            eot_timeout_ms: config.eot_timeout_ms,
        },
        keyterms: config.keyterms.clone(),
        language_hints: config.language_hints.clone(),
    })
}

fn raw_connected() -> ProviderControlEvent {
    ProviderControlEvent::RawFluxConnected(RawFluxConnected {
        request_id: "request".to_owned(),
        sequence_id: 0,
    })
}

fn attached(provider: ProviderKind) -> RuntimeSession {
    RuntimeSession::with_startup(
        policy(provider),
        Startup::AlreadyApplied(ListenTarget::Baseline),
        RuntimeOptions::default(),
    )
    .unwrap()
}

#[test]
fn new_raw_session_requires_initial_handshake_and_connected_acknowledges_it() {
    let policy = policy(ProviderKind::RawFluxV2);
    let mut session = RuntimeSession::new(Arc::clone(&policy));
    let now = Instant::now();
    let action = session.next_action(now).unwrap().unwrap();
    assert!(matches!(action.artifact, SessionArtifact::Initial(_)));
    assert_eq!(action.target, ListenTarget::Baseline);
    assert_eq!(
        session.snapshot().status,
        SessionStatus::AwaitingAcknowledgement
    );

    assert_eq!(
        session.handle_provider_event(action.connection_epoch, raw_connected(), now),
        EventOutcome::Acknowledged {
            applied: ListenTarget::Baseline,
            desired: ListenTarget::Baseline,
            follow_up_required: false,
        }
    );
    assert_eq!(session.snapshot().status, SessionStatus::Ready);
}

#[test]
fn voice_agent_uses_settings_applied_then_listen_updated() {
    let policy = policy(ProviderKind::VoiceAgent);
    let mut session = RuntimeSession::new(Arc::clone(&policy));
    let now = Instant::now();
    let initial = session.next_action(now).unwrap().unwrap();
    assert_eq!(
        session.handle_provider_event(
            initial.connection_epoch,
            ProviderControlEvent::VoiceAgentSettingsApplied,
            now,
        ),
        EventOutcome::Acknowledged {
            applied: ListenTarget::Baseline,
            desired: ListenTarget::Baseline,
            follow_up_required: false,
        }
    );

    session.request_phase("a").unwrap();
    let update = session.next_action(now).unwrap().unwrap();
    assert!(matches!(update.artifact, SessionArtifact::Control(_)));
    assert!(matches!(
        session.handle_provider_event(
            update.connection_epoch,
            ProviderControlEvent::VoiceAgentListenUpdated,
            now,
        ),
        EventOutcome::Acknowledged {
            follow_up_required: false,
            ..
        }
    ));
}

#[test]
fn attached_session_starts_ready_without_an_initial_artifact() {
    let mut session = attached(ProviderKind::RawFluxV2);
    assert_eq!(session.next_action(Instant::now()).unwrap(), None);
    assert_eq!(session.snapshot().applied, Some(ListenTarget::Baseline));
}

#[test]
fn transactional_submission_changes_state_only_after_transport_acceptance() {
    let mut session = attached(ProviderKind::RawFluxV2);
    session.request_phase("a").unwrap();
    let now = Instant::now();

    let rejected = session
        .submit_next(now, |_| SubmissionDisposition::NotAccepted)
        .unwrap();
    assert!(matches!(rejected, SubmissionOutcome::NotAccepted { .. }));
    assert_eq!(session.snapshot().status, SessionStatus::Ready);
    assert!(session.snapshot().pending.is_none());

    let accepted = session
        .submit_next(now, |action| {
            assert!(matches!(
                action.artifact,
                listen_config_runtime::PreparedSessionArtifact::Control(_)
            ));
            SubmissionDisposition::Accepted
        })
        .unwrap();
    assert!(matches!(accepted, SubmissionOutcome::Accepted { .. }));
    assert_eq!(
        session.snapshot().status,
        SessionStatus::AwaitingAcknowledgement
    );
}

#[test]
fn ambiguous_transactional_submission_requires_reconnect() {
    let mut session = attached(ProviderKind::VoiceAgent);
    session.request_phase("a").unwrap();
    assert_eq!(
        session
            .submit_next(Instant::now(), |_| SubmissionDisposition::PossiblySent)
            .unwrap(),
        SubmissionOutcome::ReconnectRequired
    );
    assert!(matches!(
        session.snapshot().reconnect_reason,
        Some(ReconnectReason::AmbiguousSubmission { .. })
    ));
}

#[test]
fn latest_request_wins_without_queueing_intermediate_phases() {
    let policy = policy(ProviderKind::RawFluxV2);
    let mut session = RuntimeSession::with_startup(
        Arc::clone(&policy),
        Startup::AlreadyApplied(ListenTarget::Baseline),
        RuntimeOptions::default(),
    )
    .unwrap();
    let now = Instant::now();
    let a = target(&policy, "a");
    let c = target(&policy, "c");

    session.request_phase("a").unwrap();
    let first = session.next_action(now).unwrap().unwrap();
    session.request_phase("b").unwrap();
    session.request_phase("c").unwrap();
    assert_eq!(session.desired(), c);
    assert_eq!(session.next_action(now).unwrap(), None);

    assert_eq!(
        session.handle_provider_event(first.connection_epoch, raw_success(&policy, a), now),
        EventOutcome::Acknowledged {
            applied: a,
            desired: c,
            follow_up_required: true,
        }
    );
    assert_eq!(session.next_action(now).unwrap().unwrap().target, c);
}

#[test]
fn same_configuration_phase_is_applied_without_wire_output() {
    let policy = policy(ProviderKind::RawFluxV2);
    let alias = target(&policy, "alias");
    let mut session = attached(ProviderKind::RawFluxV2);
    assert_eq!(
        session.request_phase("alias").unwrap(),
        RequestOutcome::AppliedLocally {
            target: alias,
            superseded: ListenTarget::Baseline,
        }
    );
    assert_eq!(session.snapshot().applied, Some(alias));
    assert_eq!(session.next_action(Instant::now()).unwrap(), None);
}

#[test]
fn rejection_of_current_desired_target_rolls_desired_back() {
    let policy = policy(ProviderKind::RawFluxV2);
    let mut session = attached(ProviderKind::RawFluxV2);
    let now = Instant::now();
    let rejected = target(&policy, "a");
    session.request_phase("a").unwrap();
    let action = session.next_action(now).unwrap().unwrap();
    let outcome = session.handle_provider_event(
        action.connection_epoch,
        ProviderControlEvent::RawFluxConfigureFailure(RawFluxConfigureFailure {
            request_id: None,
            sequence_id: Some(3),
            code: Some("INVALID_THRESHOLD".to_owned()),
            description: Some("invalid".to_owned()),
        }),
        now,
    );
    assert_eq!(
        outcome,
        EventOutcome::Rejected {
            rejected,
            applied: ListenTarget::Baseline,
            desired: ListenTarget::Baseline,
            code: Some("INVALID_THRESHOLD".to_owned()),
            description: Some("invalid".to_owned()),
            follow_up_required: false,
        }
    );
    assert_eq!(session.next_action(now).unwrap(), None);
}

#[test]
fn rejection_keeps_a_newer_desired_target() {
    let policy = policy(ProviderKind::VoiceAgent);
    let mut session = attached(ProviderKind::VoiceAgent);
    let now = Instant::now();
    session.request_phase("a").unwrap();
    let action = session.next_action(now).unwrap().unwrap();
    let newer = target(&policy, "c");
    session.request_phase("c").unwrap();
    let outcome = session.handle_provider_event(
        action.connection_epoch,
        ProviderControlEvent::VoiceAgentWarning(VoiceAgentWarning {
            code: UPDATE_LISTEN_UNSUPPORTED_FIELDS_CHANGED.to_owned(),
            description: Some("provider identity changed".to_owned()),
        }),
        now,
    );
    assert!(matches!(
        outcome,
        EventOutcome::Rejected {
            desired,
            follow_up_required: true,
            ..
        } if desired == newer
    ));
    assert_eq!(session.next_action(now).unwrap().unwrap().target, newer);
}

#[test]
fn timeout_uses_an_inclusive_deadline_and_requires_reconnect() {
    let mut session = attached(ProviderKind::RawFluxV2);
    let now = Instant::now();
    session.request_phase("a").unwrap();
    let action = session.next_action(now).unwrap().unwrap();
    assert_eq!(
        session.handle_timeout(
            action.transition_id,
            action.deadline - Duration::from_nanos(1)
        ),
        TimeoutOutcome::NotDue {
            deadline: action.deadline,
        }
    );
    assert_eq!(
        session.handle_timeout(action.transition_id, action.deadline),
        TimeoutOutcome::ReconnectRequired
    );
    assert!(matches!(
        session.state(),
        SessionState::NeedsReconnect {
            reason: ReconnectReason::AcknowledgementTimeout { .. }
        }
    ));
    assert!(matches!(
        session.next_action(now),
        Err(RuntimeError::ReconnectRequired)
    ));
}

#[test]
fn acknowledgement_at_or_after_the_deadline_cannot_restore_trust() {
    let policy = policy(ProviderKind::RawFluxV2);
    let mut session = attached(ProviderKind::RawFluxV2);
    let now = Instant::now();
    session.request_phase("a").unwrap();
    let action = session.next_action(now).unwrap().unwrap();
    assert!(matches!(
        session.handle_provider_event(
            action.connection_epoch,
            raw_success(&policy, action.target),
            action.deadline,
        ),
        EventOutcome::ReconnectRequired {
            reason: ReconnectReason::AcknowledgementTimeout { .. }
        }
    ));
}

#[test]
fn later_events_do_not_replace_the_original_reconnect_reason() {
    let mut session = attached(ProviderKind::VoiceAgent);
    let now = Instant::now();
    session.request_phase("a").unwrap();
    let action = session.next_action(now).unwrap().unwrap();
    session.handle_timeout(action.transition_id, action.deadline);
    let original = session.snapshot().reconnect_reason.unwrap();

    assert_eq!(
        session.transport_lost(
            action.connection_epoch,
            TransportFailure::new(TransportFailureKind::Disconnected),
        ),
        TransportOutcome::ReconnectRequired
    );
    assert_eq!(session.snapshot().reconnect_reason, Some(original.clone()));
    assert_eq!(
        session.handle_provider_event(
            action.connection_epoch,
            ProviderControlEvent::VoiceAgentListenUpdated,
            action.deadline,
        ),
        EventOutcome::ReconnectRequired { reason: original }
    );
}

#[test]
fn reconnect_preserves_latest_desired_and_rejects_old_epoch_events() {
    let policy = policy(ProviderKind::RawFluxV2);
    let mut session = attached(ProviderKind::RawFluxV2);
    let now = Instant::now();
    session.request_phase("a").unwrap();
    let old = session.next_action(now).unwrap().unwrap();
    session.request_phase("c").unwrap();
    assert_eq!(
        session.transport_lost(
            old.connection_epoch,
            TransportFailure::new(TransportFailureKind::Disconnected),
        ),
        TransportOutcome::ReconnectRequired
    );
    let new_epoch = session.restart_connection().unwrap();
    assert_ne!(new_epoch, old.connection_epoch);
    assert!(matches!(
        session.handle_provider_event(old.connection_epoch, raw_success(&policy, old.target), now),
        EventOutcome::IgnoredStaleEpoch { .. }
    ));
    let initial = session.next_action(now).unwrap().unwrap();
    assert_eq!(initial.connection_epoch, new_epoch);
    assert_eq!(initial.target, target(&policy, "c"));
    assert!(matches!(initial.artifact, SessionArtifact::Initial(_)));
}

#[test]
fn flux_echo_mismatch_makes_the_connection_untrustworthy() {
    let policy = policy(ProviderKind::RawFluxV2);
    let mut session = attached(ProviderKind::RawFluxV2);
    let now = Instant::now();
    session.request_phase("a").unwrap();
    let action = session.next_action(now).unwrap().unwrap();
    let mut success = match raw_success(&policy, action.target) {
        ProviderControlEvent::RawFluxConfigureSuccess(success) => success,
        _ => unreachable!(),
    };
    success.thresholds.eot_timeout_ms += 1;
    assert_eq!(
        session.handle_provider_event(
            action.connection_epoch,
            ProviderControlEvent::RawFluxConfigureSuccess(success),
            now,
        ),
        EventOutcome::ReconnectRequired {
            reason: ReconnectReason::FluxEchoMismatch {
                target: action.target,
                fields: vec![EchoField::EotTimeoutMs],
            },
        }
    );
}

#[test]
fn stale_timers_and_unsent_cancellation_do_not_change_applied_state() {
    let mut session = attached(ProviderKind::VoiceAgent);
    let now = Instant::now();
    session.request_phase("a").unwrap();
    let first = session.next_action(now).unwrap().unwrap();
    assert!(session.cancel_unsent(first.transition_id));
    let action = session.next_action(now).unwrap().unwrap();
    assert_eq!(
        session.handle_timeout(first.transition_id, action.deadline),
        TimeoutOutcome::IgnoredStale
    );
    assert!(session.cancel_unsent(action.transition_id));
    assert!(!session.cancel_unsent(action.transition_id));
    assert_eq!(session.snapshot().applied, Some(ListenTarget::Baseline));
    assert_eq!(
        session.next_action(now).unwrap().unwrap().target,
        action.target
    );
}

#[test]
fn validates_options_phase_names_and_handles() {
    let policy = policy(ProviderKind::RawFluxV2);
    assert!(matches!(
        RuntimeSession::with_options(
            Arc::clone(&policy),
            RuntimeOptions::default().with_acknowledgement_timeout(Duration::ZERO),
        ),
        Err(RuntimeError::ZeroAcknowledgementTimeout)
    ));
    let mut session = RuntimeSession::new(policy);
    assert!(matches!(
        session.request_phase("missing"),
        Err(RuntimeError::UnknownPhase(_))
    ));
    assert!(matches!(
        session.request_handle(listen_config_core::PhaseHandle(u32::MAX)),
        Err(RuntimeError::InvalidPhaseHandle(_))
    ));
}

proptest! {
    #[test]
    fn arbitrary_serialized_operations_preserve_state_invariants(operations in prop::collection::vec(0u8..10, 0..256)) {
        let policy = policy(ProviderKind::RawFluxV2);
        let mut session = RuntimeSession::with_startup(
            Arc::clone(&policy),
            Startup::AlreadyApplied(ListenTarget::Baseline),
            RuntimeOptions::default(),
        ).unwrap();
        let now = Instant::now();

        for operation in operations {
            let pending_before = session.snapshot().pending;
            match operation {
                0 => { let _ = session.request_phase("a"); }
                1 => { let _ = session.request_phase("b"); }
                2 => { let _ = session.request_phase("c"); }
                3 => { let _ = session.request_baseline(); }
                4 => { let _ = session.next_action(now); }
                5 => {
                    let snapshot = session.snapshot();
                    if let Some(pending) = snapshot.pending {
                        let event = if pending.kind == listen_config_runtime::OperationKind::Initial {
                            raw_connected()
                        } else {
                            raw_success(&policy, pending.target)
                        };
                        let _ = session.handle_provider_event(snapshot.connection_epoch, event, now);
                    }
                }
                6 => {
                    let snapshot = session.snapshot();
                    if snapshot.pending.is_some() {
                        let _ = session.handle_provider_event(
                            snapshot.connection_epoch,
                            ProviderControlEvent::RawFluxConfigureFailure(RawFluxConfigureFailure {
                                request_id: None,
                                sequence_id: None,
                                code: Some("REJECTED".to_owned()),
                                description: None,
                            }),
                            now,
                        );
                    }
                }
                7 => {
                    if let Some((id, deadline)) = session.deadline() {
                        let _ = session.handle_timeout(id, deadline);
                    }
                }
                8 => {
                    let epoch = session.connection_epoch();
                    let _ = session.transport_lost(
                        epoch,
                        TransportFailure::new(TransportFailureKind::Disconnected),
                    );
                }
                _ => { let _ = session.restart_connection(); }
            }

            let snapshot = session.snapshot();
            if operation <= 3 && pending_before.is_some() {
                prop_assert_eq!(snapshot.pending, pending_before);
            }
            match session.state() {
                SessionState::Ready { .. } => {
                    prop_assert_eq!(snapshot.status, SessionStatus::Ready);
                    prop_assert!(snapshot.pending.is_none());
                }
                SessionState::AwaitingAcknowledgement { pending, .. } => {
                    prop_assert_eq!(snapshot.status, SessionStatus::AwaitingAcknowledgement);
                    prop_assert_eq!(snapshot.pending, Some(*pending));
                    prop_assert_eq!(pending.connection_epoch, snapshot.connection_epoch);
                }
                SessionState::NeedsReconnect { .. } => {
                    prop_assert_eq!(snapshot.status, SessionStatus::NeedsReconnect);
                    prop_assert!(snapshot.pending.is_none());
                    prop_assert!(matches!(session.next_action(now), Err(RuntimeError::ReconnectRequired)));
                }
            }
        }
    }
}

#[test]
fn old_connection_epoch_is_ignored_even_when_event_would_otherwise_acknowledge() {
    let mut session = attached(ProviderKind::VoiceAgent);
    let now = Instant::now();
    let old_epoch = session.connection_epoch();
    session.transport_lost(
        old_epoch,
        TransportFailure::new(TransportFailureKind::Disconnected),
    );
    session.restart_connection().unwrap();
    session.request_phase("a").unwrap();
    let action = session.next_action(now).unwrap().unwrap();
    let outcome = session.handle_provider_event(
        old_epoch,
        ProviderControlEvent::VoiceAgentListenUpdated,
        now,
    );
    assert!(matches!(outcome, EventOutcome::IgnoredStaleEpoch { .. }));
    assert_eq!(session.snapshot().pending.unwrap().target, action.target);
}

#[test]
fn generated_targets_remain_bounded_while_an_older_update_is_pending() {
    let policy = policy(ProviderKind::VoiceAgent);
    let mut session = RuntimeSession::with_startup(
        Arc::clone(&policy),
        Startup::AlreadyApplied(ListenTarget::Baseline),
        RuntimeOptions::default(),
    )
    .unwrap();
    let base = target(&policy, "a");
    let slot = policy.context_slot_handle("terms").unwrap();
    let generated = |term: String| {
        let mut config = policy.phase("a").unwrap().desired.clone();
        config.keyterms = vec![term];
        GeneratedTarget {
            config,
            explanation: GeneratedTargetExplanation {
                base,
                context: vec![listen_config_runtime::ContextGeneration {
                    slot,
                    generation: 1,
                }],
                language_lock: None,
                excluded_terms: vec![],
            },
        }
    };
    session
        .request_generated(generated("first".to_owned()))
        .unwrap();
    let pending = session.next_action(Instant::now()).unwrap().unwrap();
    for index in 0..10_000 {
        session
            .request_generated(generated(format!("term-{index}")))
            .unwrap();
    }
    let latest = session.desired();
    assert_ne!(latest, pending.target);
    assert!(matches!(latest, ListenTarget::Generated(_)));
    assert!(matches!(
        session.handle_provider_event(
            pending.connection_epoch,
            ProviderControlEvent::VoiceAgentListenUpdated,
            Instant::now(),
        ),
        EventOutcome::Acknowledged {
            follow_up_required: true,
            ..
        }
    ));
    assert_eq!(
        session.next_action(Instant::now()).unwrap().unwrap().target,
        latest
    );
}

#[test]
fn generated_targets_cannot_change_static_thresholds() {
    let policy = policy(ProviderKind::VoiceAgent);
    let mut session = RuntimeSession::new(Arc::clone(&policy));
    let mut config = policy.baseline.clone();
    config.eot_threshold = 0.9;
    assert!(matches!(
        session.request_generated(GeneratedTarget {
            config,
            explanation: GeneratedTargetExplanation {
                base: ListenTarget::Baseline,
                context: vec![],
                language_lock: None,
                excluded_terms: vec![],
            },
        }),
        Err(RuntimeError::InvalidGeneratedConfiguration)
    ));
}

#[test]
fn generated_targets_validate_context_language_and_normalization() {
    let policy = policy(ProviderKind::VoiceAgent);
    let mut session = RuntimeSession::new(Arc::clone(&policy));

    let mut language = policy.baseline.clone();
    language.language_hints = vec!["es".to_owned()];
    assert!(matches!(
        session.request_generated(GeneratedTarget {
            config: language,
            explanation: GeneratedTargetExplanation {
                base: ListenTarget::Baseline,
                context: vec![],
                language_lock: Some("es".to_owned()),
                excluded_terms: vec![],
            },
        }),
        Err(RuntimeError::InvalidGeneratedConfiguration)
    ));

    let mut keyterms = policy.phase("a").unwrap().desired.clone();
    keyterms.keyterms = vec!["e\u{301}".to_owned()];
    assert!(matches!(
        session.request_generated(GeneratedTarget {
            config: keyterms,
            explanation: GeneratedTargetExplanation {
                base: target(&policy, "a"),
                context: vec![listen_config_runtime::ContextGeneration {
                    slot: policy.context_slot_handle("terms").unwrap(),
                    generation: 1,
                }],
                language_lock: None,
                excluded_terms: vec![],
            },
        }),
        Err(RuntimeError::InvalidGeneratedConfiguration)
    ));
}
