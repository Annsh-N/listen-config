#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::hint::black_box;
use std::sync::Arc;
use std::time::Instant;

use listen_config_core::{
    ApplicationEventRule, AutomationBuilder, Compiler, ContextSlotDefinition, EventDefinition,
    LanguagePolicy, Model, PhaseBuilder, PolicyBuilder, ProviderKind, RuleBuilder,
    RuleSourceDefinition, TranscriptSpeaker,
};
use listen_config_trigger::{
    ApplicationEvent, AutomationSession, CommittedTranscript, InputSequence, LanguageObservation,
    TriggerInput,
};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn main() {
    let automation = AutomationBuilder::new()
        .event("select", EventDefinition::default())
        .context_slot(
            "runtime_terms",
            ContextSlotDefinition {
                max_terms: 20,
                default_priority: 50,
            },
        )
        .rule(
            "select_target",
            RuleBuilder::new(
                RuleSourceDefinition::ApplicationEvent(ApplicationEventRule {
                    event: "select".to_owned(),
                    predicates: BTreeMap::new(),
                }),
                "target",
            )
            .build(),
        )
        .build();
    let policy = Arc::new(
        Compiler::new()
            .compile(
                &PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralMulti)
                    .baseline_languages(LanguagePolicy::DetectThenLock {
                        candidates: vec!["en".to_owned(), "es".to_owned()],
                    })
                    .phase(
                        "target",
                        PhaseBuilder::new()
                            .profile("deepgram/high-reliability")
                            .runtime_context_slot("runtime_terms")
                            .build(),
                    )
                    .automation(automation)
                    .build(),
            )
            .unwrap(),
    );
    let event = policy.event_handle("select").unwrap();
    let mut session = AutomationSession::new(policy).unwrap();
    session
        .process(
            InputSequence(1),
            Instant::now(),
            TriggerInput::ApplicationEvent(ApplicationEvent {
                event,
                attributes: &[],
            }),
        )
        .unwrap();
    session
        .process_batch(
            InputSequence(2),
            Instant::now(),
            &[
                TriggerInput::Transcript(CommittedTranscript {
                    speaker: TranscriptSpeaker::User,
                    text: "hola",
                }),
                TriggerInput::Language(LanguageObservation { languages: &["es"] }),
            ],
        )
        .unwrap();

    let profiler = dhat::Profiler::builder().testing().build();
    for sequence in 3..=1_000_002 {
        black_box(
            session
                .process(
                    InputSequence(sequence),
                    Instant::now(),
                    TriggerInput::ApplicationEvent(ApplicationEvent {
                        event,
                        attributes: &[],
                    }),
                )
                .unwrap(),
        );
    }
    let stats = dhat::HeapStats::get();
    assert_eq!(
        stats.total_blocks, 0,
        "application events must not allocate"
    );
    drop(profiler);
}
