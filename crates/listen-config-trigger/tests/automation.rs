#![forbid(unsafe_code)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use listen_config_core::{CompiledRuleLifetime, Compiler, TranscriptSpeaker};
use listen_config_deepgram::{ProviderSignalEvent, RawFluxTurnEvent, RawFluxTurnSignal};
use listen_config_runtime::ListenTarget;
use listen_config_schema::parse_yaml;
use listen_config_trigger::{
    ApplicationEvent, AutomationSession, CommittedTranscript, DecisionSource, DecisionStatus,
    InputSequence, LanguageObservation, RuntimeTerm, TriggerInput, TurnSignal,
};
use proptest::prelude::*;

const POLICY: &str = r#"
schema_version: listen-config/v1
session:
  provider: raw_flux_v2
  model: flux-general-multi
  baseline:
    languages:
      mode: detect_then_lock
      candidates: [en, es]
phases:
  cancel:
    profile: deepgram/high-reliability
  order:
    runtime_context_slots: [active_menu]
  verify:
    profile: deepgram/high-reliability
automation:
  events:
    agent_asked_code: {}
    menu_ready:
      attributes:
        success: boolean
        tool: string
    order_finished: {}
  context_slots:
    active_menu:
      max_terms: 40
      default_priority: 80
  rules:
    collect_code:
      on:
        event: agent_asked_code
      select: verify
      priority: 200
      lifetime: next_user_turn
    menu:
      on:
        event: menu_ready
        where:
          success: { equals: true }
          tool: { equals: menu_lookup }
      select: order
      priority: 150
      lifetime:
        until_event: order_finished
    cancel_intent:
      on:
        transcript:
          speaker: user
          any_phrase: [cancel my account, close my account]
          none_phrase: [do not]
      select: cancel
      priority: 175
      lifetime: persistent
"#;

fn session() -> AutomationSession {
    let policy = Arc::new(
        Compiler::new()
            .compile(&parse_yaml(POLICY).unwrap())
            .unwrap(),
    );
    AutomationSession::new(policy).unwrap()
}

#[test]
fn workflow_event_selects_one_turn_phase_and_then_restores_fallback() {
    let mut session = session();
    let now = Instant::now();
    let event = session.plan().event_handle("agent_asked_code").unwrap();
    let outcome = session
        .process(
            InputSequence(1),
            now,
            TriggerInput::ApplicationEvent(ApplicationEvent {
                event,
                attributes: &[],
            }),
        )
        .unwrap();
    assert_eq!(outcome.status, DecisionStatus::Selected);
    assert_eq!(
        outcome.selected,
        ListenTarget::Phase(session.plan().policy().phase_handle("verify").unwrap())
    );

    session
        .process(
            InputSequence(2),
            now,
            TriggerInput::Turn(TurnSignal::UserStarted),
        )
        .unwrap();
    let outcome = session
        .process(
            InputSequence(3),
            now,
            TriggerInput::Turn(TurnSignal::UserEnded),
        )
        .unwrap();
    assert_eq!(outcome.selected, ListenTarget::Baseline);
}

#[test]
fn handles_explanations_and_explicit_group_clearing_are_complete() {
    let mut session = session();
    let now = Instant::now();
    let event = session.plan().event_handle("agent_asked_code").unwrap();
    assert!(session.plan().rule_handle("collect_code").is_some());
    assert!(session.plan().context_slot_handle("active_menu").is_some());
    let group = session.plan().group_handle("workflow").unwrap();

    session
        .process(
            InputSequence(1),
            now,
            TriggerInput::ApplicationEvent(ApplicationEvent {
                event,
                attributes: &[],
            }),
        )
        .unwrap();
    let explanation = session.explain_last_decision();
    assert_eq!(explanation.source, DecisionSource::ApplicationEvent);
    assert_eq!(explanation.priority, Some(200));
    assert_eq!(
        explanation.lifetime,
        Some(CompiledRuleLifetime::NextUserTurn)
    );
    assert_eq!(explanation.matched_rules, 1);

    let cleared = session.clear_group(group).unwrap();
    assert_eq!(cleared.selected, ListenTarget::Baseline);
    assert_eq!(
        session.explain_last_decision().source,
        DecisionSource::Fallback
    );
}

#[test]
fn duplicate_and_out_of_order_inputs_do_not_mutate_selection() {
    let mut session = session();
    let now = Instant::now();
    let event = session.plan().event_handle("agent_asked_code").unwrap();
    let input = TriggerInput::ApplicationEvent(ApplicationEvent {
        event,
        attributes: &[],
    });
    session.process(InputSequence(5), now, input).unwrap();
    assert_eq!(
        session
            .process(InputSequence(5), now, input)
            .unwrap()
            .status,
        DecisionStatus::IgnoredDuplicate
    );
    assert_eq!(
        session
            .process(InputSequence(4), now, input)
            .unwrap()
            .status,
        DecisionStatus::IgnoredOutOfOrder
    );
}

#[test]
fn turn_end_wins_when_a_batch_contains_both_boundaries() {
    let mut session = session();
    session
        .process_batch(
            InputSequence(1),
            Instant::now(),
            &[
                TriggerInput::Turn(TurnSignal::UserStarted),
                TriggerInput::Turn(TurnSignal::UserEnded),
            ],
        )
        .unwrap();
    assert!(!session.snapshot().user_speaking);
}

#[test]
fn language_lock_requires_a_committed_non_empty_user_transcript() {
    let mut session = session();
    let now = Instant::now();
    session
        .process(
            InputSequence(1),
            now,
            TriggerInput::Language(LanguageObservation { languages: &["es"] }),
        )
        .unwrap();
    assert_eq!(session.snapshot().language_lock, None);

    session
        .process_batch(
            InputSequence(2),
            now,
            &[
                TriggerInput::Transcript(CommittedTranscript {
                    speaker: TranscriptSpeaker::User,
                    text: "hola",
                }),
                TriggerInput::Language(LanguageObservation { languages: &["es"] }),
            ],
        )
        .unwrap();
    assert_eq!(session.snapshot().language_lock.as_deref(), Some("es"));
}

#[test]
fn invalid_language_observation_is_rejected_without_advancing_sequence() {
    let mut session = session();
    assert!(matches!(
        session.process(
            InputSequence(1),
            Instant::now(),
            TriggerInput::Language(LanguageObservation {
                languages: &["EN_us"]
            }),
        ),
        Err(listen_config_trigger::TriggerError::InvalidLanguageObservation(_))
    ));
    assert_eq!(session.snapshot().last_sequence, None);
}

#[test]
fn typed_event_predicates_and_until_event_lifetime_work() {
    use listen_config_trigger::{AttributeValueRef, EventAttribute};

    let mut session = session();
    let now = Instant::now();
    let menu = session.plan().event_handle("menu_ready").unwrap();
    let attributes = [
        EventAttribute {
            name: "tool",
            value: AttributeValueRef::String("menu_lookup"),
        },
        EventAttribute {
            name: "success",
            value: AttributeValueRef::Boolean(true),
        },
    ];
    let outcome = session
        .process(
            InputSequence(1),
            now,
            TriggerInput::ApplicationEvent(ApplicationEvent {
                event: menu,
                attributes: &attributes,
            }),
        )
        .unwrap();
    assert!(matches!(outcome.selected, ListenTarget::Phase(_)));

    let finished = session.plan().event_handle("order_finished").unwrap();
    let outcome = session
        .process(
            InputSequence(2),
            now,
            TriggerInput::ApplicationEvent(ApplicationEvent {
                event: finished,
                attributes: &[],
            }),
        )
        .unwrap();
    assert_eq!(outcome.selected, ListenTarget::Baseline);
}

#[test]
fn committed_transcript_routes_future_turn_and_negative_phrase_blocks_match() {
    let mut session = session();
    let now = Instant::now();
    let blocked = session
        .process(
            InputSequence(1),
            now,
            TriggerInput::Transcript(CommittedTranscript {
                speaker: TranscriptSpeaker::User,
                text: "Please do not cancel my account",
            }),
        )
        .unwrap();
    assert_eq!(blocked.selected, ListenTarget::Baseline);
    let selected = session
        .process(
            InputSequence(2),
            now,
            TriggerInput::Transcript(CommittedTranscript {
                speaker: TranscriptSpeaker::User,
                text: "Please CANCEL MY ACCOUNT today",
            }),
        )
        .unwrap();
    assert_eq!(selected.status, DecisionStatus::Selected);
}

#[test]
fn exact_all_phrase_and_regex_matchers_have_distinct_semantics() {
    let source = r#"
schema_version: listen-config/v1
session:
  provider: raw_flux_v2
  model: flux-general-en
  baseline: {}
phases:
  exact_phase: { profile: deepgram/high-reliability }
  all_phase: { profile: listen-config/pause-tolerant }
  regex_phase: { profile: listen-config/short-value }
allow_experimental_profiles: true
automation:
  rules:
    exact_rule:
      on:
        transcript:
          speaker: user
          case_sensitive: true
          exact: READY
      select: exact_phase
    all_rule:
      on:
        transcript:
          speaker: user
          all_phrases: [account, number]
      select: all_phase
    regex_rule:
      on:
        transcript:
          speaker: user
          regex: ['order [0-9]{4}']
      select: regex_phase
"#;
    let policy = Arc::new(
        Compiler::new()
            .compile(&parse_yaml(source).unwrap())
            .unwrap(),
    );
    let run = |text: &str| {
        let mut session = AutomationSession::new(Arc::clone(&policy)).unwrap();
        session
            .process(
                InputSequence(1),
                Instant::now(),
                TriggerInput::Transcript(CommittedTranscript {
                    speaker: TranscriptSpeaker::User,
                    text,
                }),
            )
            .unwrap()
            .selected
    };
    assert_eq!(
        run("READY"),
        ListenTarget::Phase(policy.phase_handle("exact_phase").unwrap())
    );
    assert_eq!(run("ready"), ListenTarget::Baseline);
    assert_eq!(
        run("my account number"),
        ListenTarget::Phase(policy.phase_handle("all_phase").unwrap())
    );
    assert_eq!(run("account only"), ListenTarget::Baseline);
    assert_eq!(
        run("order 4821"),
        ListenTarget::Phase(policy.phase_handle("regex_phase").unwrap())
    );
}

#[test]
fn context_updates_create_bounded_generated_targets_with_complete_keyterms() {
    let mut session = session();
    let now = Instant::now();
    let menu = session.plan().event_handle("menu_ready").unwrap();
    let attributes = [
        listen_config_trigger::EventAttribute {
            name: "tool",
            value: listen_config_trigger::AttributeValueRef::String("menu_lookup"),
        },
        listen_config_trigger::EventAttribute {
            name: "success",
            value: listen_config_trigger::AttributeValueRef::Boolean(true),
        },
    ];
    session
        .process(
            InputSequence(1),
            now,
            TriggerInput::ApplicationEvent(ApplicationEvent {
                event: menu,
                attributes: &attributes,
            }),
        )
        .unwrap();
    let slot = session
        .plan()
        .policy()
        .context_slot_handle("active_menu")
        .unwrap();
    for index in 0..1_000 {
        session
            .replace_context(
                slot,
                &[RuntimeTerm::with_priority(
                    format!("Seasonal item {index}"),
                    90,
                )],
            )
            .unwrap();
    }
    let ListenTarget::Generated(handle) = session.runtime().desired() else {
        panic!("runtime context should materialize a generated target");
    };
    let generated = session.runtime().generated_target(handle).unwrap();
    assert_eq!(generated.config.keyterms, vec!["Seasonal item 999"]);
    assert_eq!(session.context_snapshot(slot).unwrap().terms.len(), 1);
}

#[test]
fn first_committed_language_observation_locks_and_survives_reconnect() {
    let mut session = session();
    let now = Instant::now();
    let outcome = session
        .process_batch(
            InputSequence(1),
            now,
            &[
                TriggerInput::Transcript(CommittedTranscript {
                    speaker: TranscriptSpeaker::User,
                    text: "hola",
                }),
                TriggerInput::Language(LanguageObservation { languages: &["es"] }),
            ],
        )
        .unwrap();
    assert_eq!(outcome.status, DecisionStatus::Selected);
    let ListenTarget::Generated(handle) = session.runtime().desired() else {
        panic!("language lock should generate a target");
    };
    assert_eq!(
        session
            .runtime()
            .generated_target(handle)
            .unwrap()
            .config
            .language_hints,
        vec!["es"]
    );
    session.transport_lost(
        session.runtime().connection_epoch(),
        listen_config_runtime::TransportFailure::new(
            listen_config_runtime::TransportFailureKind::Disconnected,
        ),
    );
    session.restart_connection().unwrap();
    assert_eq!(session.runtime().desired(), ListenTarget::Generated(handle));
}

#[test]
fn provider_updates_are_ignored_but_end_of_turn_is_committed() {
    let mut session = session();
    let now = Instant::now();
    let epoch = session.runtime().connection_epoch();
    let update = ProviderSignalEvent::RawFluxTurn(RawFluxTurnSignal {
        sequence_id: 1,
        turn_index: 0,
        event: RawFluxTurnEvent::Update,
        transcript: "cancel my account".to_owned(),
        languages: vec!["en".to_owned()],
        word_count: 3,
    });
    assert_eq!(
        session
            .process_provider_signal(epoch, InputSequence(1), now, &update)
            .unwrap()
            .selected,
        ListenTarget::Baseline
    );
    let end = ProviderSignalEvent::RawFluxTurn(RawFluxTurnSignal {
        event: RawFluxTurnEvent::EndOfTurn,
        ..match update {
            ProviderSignalEvent::RawFluxTurn(turn) => turn,
            _ => unreachable!(),
        }
    });
    assert_eq!(
        session
            .process_provider_signal(epoch, InputSequence(2), now, &end)
            .unwrap()
            .status,
        DecisionStatus::Selected
    );
}

#[test]
fn deferred_rule_waits_until_current_user_turn_finishes() {
    let mut document = parse_yaml(POLICY).unwrap();
    document
        .automation
        .rules
        .get_mut("collect_code")
        .unwrap()
        .effective = listen_config_core::RuleEffective::BeforeNextUserTurn;
    let policy = Arc::new(Compiler::new().compile(&document).unwrap());
    let mut session = AutomationSession::new(policy).unwrap();
    let now = Instant::now();
    session
        .process(
            InputSequence(1),
            now,
            TriggerInput::Turn(TurnSignal::UserStarted),
        )
        .unwrap();
    let event = session.plan().event_handle("agent_asked_code").unwrap();
    assert_eq!(
        session
            .process(
                InputSequence(2),
                now,
                TriggerInput::ApplicationEvent(ApplicationEvent {
                    event,
                    attributes: &[],
                }),
            )
            .unwrap()
            .selected,
        ListenTarget::Baseline
    );
    assert!(matches!(
        session
            .process(
                InputSequence(3),
                now + Duration::from_millis(10),
                TriggerInput::Turn(TurnSignal::UserEnded),
            )
            .unwrap()
            .selected,
        ListenTarget::Phase(_)
    ));
}

#[test]
fn dynamic_equal_priority_conflict_preserves_current_target() {
    let mut document = parse_yaml(POLICY).unwrap();
    let mut conflicting = document.automation.rules["cancel_intent"].clone();
    conflicting.select = "order".to_owned();
    conflicting.group = "safety".to_owned();
    document
        .automation
        .rules
        .insert("verify_intent".to_owned(), conflicting);
    let policy = Arc::new(Compiler::new().compile(&document).unwrap());
    let mut session = AutomationSession::new(policy).unwrap();
    let outcome = session
        .process(
            InputSequence(1),
            Instant::now(),
            TriggerInput::Transcript(CommittedTranscript {
                speaker: TranscriptSpeaker::User,
                text: "cancel my account",
            }),
        )
        .unwrap();
    assert_eq!(outcome.status, DecisionStatus::Conflict);
    assert_eq!(outcome.selected, ListenTarget::Baseline);
    assert!(outcome.conflicting_rules.is_some());
}

#[test]
fn duration_deadline_expires_without_an_internal_timer() {
    let mut document = parse_yaml(POLICY).unwrap();
    document
        .automation
        .rules
        .get_mut("collect_code")
        .unwrap()
        .lifetime =
        listen_config_core::RuleLifetime::Duration(listen_config_core::DurationLifetime {
            duration_ms: 50,
        });
    let policy = Arc::new(Compiler::new().compile(&document).unwrap());
    let mut session = AutomationSession::new(policy).unwrap();
    let now = Instant::now();
    let event = session.plan().event_handle("agent_asked_code").unwrap();
    session
        .process(
            InputSequence(1),
            now,
            TriggerInput::ApplicationEvent(ApplicationEvent {
                event,
                attributes: &[],
            }),
        )
        .unwrap();
    let deadline = session.next_trigger_deadline().unwrap();
    assert_eq!(
        session
            .handle_trigger_deadline(deadline, now + Duration::from_millis(49))
            .unwrap()
            .status,
        DecisionStatus::DeadlineNotDue
    );
    assert_eq!(
        session
            .handle_trigger_deadline(deadline, now + Duration::from_millis(50))
            .unwrap()
            .selected,
        ListenTarget::Baseline
    );
}

#[test]
fn overflowing_context_update_is_atomic() {
    let mut document = parse_yaml(POLICY).unwrap();
    let order = document.phases.get_mut("order").unwrap();
    order.vocabulary.add = (0..90)
        .map(|index| listen_config_core::TermDefinition::Simple(format!("static-{index}")))
        .collect();
    let policy = Arc::new(Compiler::new().compile(&document).unwrap());
    let mut session = AutomationSession::new(policy).unwrap();
    let now = Instant::now();
    let menu = session.plan().event_handle("menu_ready").unwrap();
    let attributes = [
        listen_config_trigger::EventAttribute {
            name: "tool",
            value: listen_config_trigger::AttributeValueRef::String("menu_lookup"),
        },
        listen_config_trigger::EventAttribute {
            name: "success",
            value: listen_config_trigger::AttributeValueRef::Boolean(true),
        },
    ];
    session
        .process(
            InputSequence(1),
            now,
            TriggerInput::ApplicationEvent(ApplicationEvent {
                event: menu,
                attributes: &attributes,
            }),
        )
        .unwrap();
    let slot = session
        .plan()
        .policy()
        .context_slot_handle("active_menu")
        .unwrap();
    let before = session.context_snapshot(slot).unwrap();
    let terms: Vec<_> = (0..20)
        .map(|index| RuntimeTerm::new(format!("dynamic-{index}")))
        .collect();
    assert!(matches!(
        session.replace_context(slot, &terms),
        Err(listen_config_trigger::TriggerError::KeytermLimit)
    ));
    assert_eq!(session.context_snapshot(slot).unwrap(), before);
}

#[test]
fn overflowing_generated_selection_preserves_current_target_and_can_recover() {
    let source = r#"
schema_version: listen-config/v1
session:
  provider: raw_flux_v2
  model: flux-general-en
  baseline: {}
phases:
  contextual:
    vocabulary:
      add: [static term]
    runtime_context_slots: [terms]
automation:
  events:
    select: {}
  context_slots:
    terms: { max_terms: 100 }
  rules:
    select:
      on: { event: select }
      select: contextual
"#;
    let policy = Arc::new(
        Compiler::new()
            .compile(&parse_yaml(source).unwrap())
            .unwrap(),
    );
    let mut session = AutomationSession::new(Arc::clone(&policy)).unwrap();
    let slot = session.plan().context_slot_handle("terms").unwrap();
    let terms = (0..100)
        .map(|index| RuntimeTerm::new(format!("term {index}")))
        .collect::<Vec<_>>();
    session.replace_context(slot, &terms).unwrap();
    let event = session.plan().event_handle("select").unwrap();
    assert!(matches!(
        session.process(
            InputSequence(1),
            Instant::now(),
            TriggerInput::ApplicationEvent(ApplicationEvent {
                event,
                attributes: &[],
            }),
        ),
        Err(listen_config_trigger::TriggerError::KeytermLimit)
    ));
    assert_eq!(session.snapshot().selected, ListenTarget::Baseline);

    session.clear_context(slot).unwrap();
    let recovered = session
        .process(
            InputSequence(2),
            Instant::now(),
            TriggerInput::ApplicationEvent(ApplicationEvent {
                event,
                attributes: &[],
            }),
        )
        .unwrap();
    assert_eq!(
        recovered.selected,
        ListenTarget::Phase(policy.phase_handle("contextual").unwrap())
    );
}

#[test]
fn batch_order_does_not_change_the_selected_rule() {
    let mut first = session();
    let mut second = session();
    let now = Instant::now();
    let code = first.plan().event_handle("agent_asked_code").unwrap();
    let menu = first.plan().event_handle("menu_ready").unwrap();
    let attributes = [
        listen_config_trigger::EventAttribute {
            name: "tool",
            value: listen_config_trigger::AttributeValueRef::String("menu_lookup"),
        },
        listen_config_trigger::EventAttribute {
            name: "success",
            value: listen_config_trigger::AttributeValueRef::Boolean(true),
        },
    ];
    let code_input = TriggerInput::ApplicationEvent(ApplicationEvent {
        event: code,
        attributes: &[],
    });
    let menu_input = TriggerInput::ApplicationEvent(ApplicationEvent {
        event: menu,
        attributes: &attributes,
    });
    let left = first
        .process_batch(InputSequence(1), now, &[code_input, menu_input])
        .unwrap();
    let right = second
        .process_batch(InputSequence(1), now, &[menu_input, code_input])
        .unwrap();
    assert_eq!(left.selected, right.selected);
    assert_eq!(left.winning_rule, right.winning_rule);
}

#[test]
fn compiler_reports_independent_automation_errors() {
    let mut document = parse_yaml(POLICY).unwrap();
    document.automation.language_confirmation_turns = 4;
    document
        .phases
        .get_mut("order")
        .unwrap()
        .runtime_context_slots = vec!["missing".to_owned()];
    if let listen_config_core::RuleSourceDefinition::Transcript(source) = &mut document
        .automation
        .rules
        .get_mut("cancel_intent")
        .unwrap()
        .on
    {
        source.transcript.regex.push("(".to_owned());
    }
    let failure = Compiler::new().compile(&document).unwrap_err();
    let codes: Vec<_> = failure
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(codes.contains(&"LANGUAGE_CONFIRMATION_TURNS_OUT_OF_RANGE"));
    assert!(codes.contains(&"UNKNOWN_CONTEXT_SLOT"));
    assert!(codes.contains(&"INVALID_TRANSCRIPT_REGEX"));
}

#[test]
fn compiler_rejects_overlapping_event_predicates_but_accepts_disjoint_ones() {
    let source = |second_predicate: &str| {
        format!(
            r#"
schema_version: listen-config/v1
session:
  provider: raw_flux_v2
  model: flux-general-en
  baseline: {{}}
phases:
  fast: {{ profile: deepgram/default }}
  careful: {{ profile: deepgram/high-reliability }}
automation:
  events:
    routed:
      attributes: {{ accepted: boolean }}
  rules:
    present:
      on:
        event: routed
        where:
          accepted: {{ present: true }}
      select: fast
      group: first
    branch:
      on:
        event: routed
        where:
          accepted: {{ equals: {second_predicate} }}
      select: careful
      group: second
"#
        )
    };
    let error = Compiler::new()
        .compile(&parse_yaml(&source("true")).unwrap())
        .unwrap_err();
    assert!(
        error
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "STATIC_TRIGGER_CONFLICT")
    );

    let disjoint = source("false").replace("{ present: true }", "{ equals: true }");
    Compiler::new()
        .compile(&parse_yaml(&disjoint).unwrap())
        .unwrap();
}

proptest! {
    #[test]
    fn random_serialized_trigger_sequences_remain_bounded(operations in prop::collection::vec(0u8..4, 0..256)) {
        let mut session = session();
        let now = Instant::now();
        let event = session.plan().event_handle("agent_asked_code").unwrap();
        let group_count = session.plan().policy().automation.groups.len();
        for (index, operation) in operations.into_iter().enumerate() {
            let input = match operation {
                0 => TriggerInput::ApplicationEvent(ApplicationEvent { event, attributes: &[] }),
                1 => TriggerInput::Turn(TurnSignal::UserStarted),
                2 => TriggerInput::Turn(TurnSignal::UserEnded),
                _ => TriggerInput::Transcript(CommittedTranscript {
                    speaker: TranscriptSpeaker::User,
                    text: "unmatched text",
                }),
            };
            let _ = session.process(InputSequence(index as u64 + 1), now, input).unwrap();
            let snapshot = session.snapshot();
            prop_assert!(snapshot.active_groups <= group_count);
            prop_assert!(snapshot.deferred_groups <= group_count);
        }
    }
}
