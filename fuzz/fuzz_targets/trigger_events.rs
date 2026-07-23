#![no_main]
#![forbid(unsafe_code)]

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use listen_config_schema::parse_yaml;
use listen_config_core::Compiler;
use listen_config_trigger::{
    ApplicationEvent, AutomationSession, CommittedTranscript, InputSequence, LanguageObservation,
    RuntimeTerm, TriggerInput, TurnSignal,
};
use libfuzzer_sys::fuzz_target;

const POLICY: &str = r#"
schema_version: listen-config/v1
session:
  provider: raw_flux_v2
  model: flux-general-multi
  baseline:
    languages: { mode: detect_then_lock, candidates: [en, es] }
phases:
  target:
    runtime_context_slots: [terms]
automation:
  events:
    select: {}
    clear: {}
  context_slots:
    terms: { max_terms: 10 }
  rules:
    select:
      on: { event: select }
      select: target
      lifetime: next_user_turn
"#;

fn policy() -> Arc<listen_config_core::CompiledPolicy> {
    static POLICY_VALUE: OnceLock<Arc<listen_config_core::CompiledPolicy>> = OnceLock::new();
    Arc::clone(POLICY_VALUE.get_or_init(|| {
        Arc::new(
            Compiler::new()
                .compile(&parse_yaml(POLICY).expect("static policy parses"))
                .expect("static policy compiles"),
        )
    }))
}

fuzz_target!(|data: &[u8]| {
    let policy = policy();
    let select = policy.event_handle("select").expect("static event exists");
    let slot = policy
        .context_slot_handle("terms")
        .expect("static slot exists");
    let mut session = AutomationSession::new(policy).expect("static plan compiles");
    let start = Instant::now();
    for (index, byte) in data.iter().copied().enumerate() {
        let sequence = InputSequence(index as u64 + 1);
        let now = start + Duration::from_millis(index as u64);
        match byte % 6 {
            0 => {
                let _ = session.process(
                    sequence,
                    now,
                    TriggerInput::ApplicationEvent(ApplicationEvent {
                        event: select,
                        attributes: &[],
                    }),
                );
            }
            1 => {
                let _ = session.process(
                    sequence,
                    now,
                    TriggerInput::Turn(TurnSignal::UserStarted),
                );
            }
            2 => {
                let _ = session.process(
                    sequence,
                    now,
                    TriggerInput::Turn(TurnSignal::UserEnded),
                );
            }
            3 => {
                let _ = session.process(
                    sequence,
                    now,
                    TriggerInput::Transcript(CommittedTranscript {
                        speaker: listen_config_core::TranscriptSpeaker::User,
                        text: "arbitrary transcript",
                    }),
                );
            }
            4 => {
                let _ = session.process_batch(
                    sequence,
                    now,
                    &[
                        TriggerInput::Transcript(CommittedTranscript {
                            speaker: listen_config_core::TranscriptSpeaker::User,
                            text: "hola",
                        }),
                        TriggerInput::Language(LanguageObservation {
                            languages: &["es"],
                        }),
                    ],
                );
            }
            _ => {
                let _ = session.replace_context(
                    slot,
                    &[RuntimeTerm::new(format!("term-{byte}"))],
                );
            }
        }
    }
});
