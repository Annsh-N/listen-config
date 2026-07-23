#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::hint::black_box;
use std::sync::Arc;
use std::time::Instant;

use criterion::{Criterion, criterion_group, criterion_main};
use listen_config_core::{
    ApplicationEventRule, AutomationBuilder, Compiler, EventDefinition, Model, PhaseBuilder,
    PolicyBuilder, ProviderKind, RuleBuilder, RuleSourceDefinition, TranscriptMatcherDefinition,
    TranscriptRuleSource, TranscriptSpeaker,
};
use listen_config_trigger::{
    ApplicationEvent, AutomationSession, CommittedTranscript, InputSequence, TriggerInput,
};

fn benchmark_session(rule_count: usize) -> (AutomationSession, listen_config_core::EventHandle) {
    let mut automation = AutomationBuilder::new();
    let mut builder = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn).phase(
        "target",
        PhaseBuilder::new()
            .profile("deepgram/high-reliability")
            .build(),
    );
    for index in 0..rule_count {
        let event = format!("event_{index}");
        automation = automation
            .event(event.clone(), EventDefinition::default())
            .rule(
                format!("rule_{index}"),
                RuleBuilder::new(
                    RuleSourceDefinition::ApplicationEvent(ApplicationEventRule {
                        event,
                        predicates: BTreeMap::new(),
                    }),
                    "target",
                )
                .build(),
            );
    }
    builder = builder.automation(automation.build());
    let policy = Arc::new(Compiler::new().compile(&builder.build()).unwrap());
    let event = policy
        .event_handle(&format!("event_{}", rule_count - 1))
        .unwrap();
    (AutomationSession::new(policy).unwrap(), event)
}

fn transcript_benchmark_session() -> AutomationSession {
    let any_phrase = (0..10_000)
        .map(|index| format!("catalog item {index}"))
        .collect();
    let mut regex = (0..127)
        .map(|index| format!(r"unmatched-regex-{index}\b"))
        .collect::<Vec<_>>();
    regex.push(r"confirmation code [0-9]{6}\b".to_owned());

    let source = RuleSourceDefinition::Transcript(TranscriptRuleSource {
        transcript: TranscriptMatcherDefinition {
            speaker: TranscriptSpeaker::User,
            case_sensitive: false,
            exact: None,
            any_phrase,
            all_phrases: Vec::new(),
            none_phrase: Vec::new(),
            regex,
        },
    });
    let automation = AutomationBuilder::new()
        .rule("catalog_match", RuleBuilder::new(source, "target").build())
        .build();
    let policy = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
        .phase(
            "target",
            PhaseBuilder::new()
                .profile("deepgram/high-reliability")
                .build(),
        )
        .automation(automation)
        .build();
    AutomationSession::new(Arc::new(Compiler::new().compile(&policy).unwrap())).unwrap()
}

fn benchmarks(criterion: &mut Criterion) {
    let (mut session, event) = benchmark_session(1_000);
    let mut sequence = 1;
    criterion.bench_function("application_event_1000_rules", |bencher| {
        bencher.iter(|| {
            let outcome = session
                .process(
                    InputSequence(sequence),
                    Instant::now(),
                    TriggerInput::ApplicationEvent(ApplicationEvent {
                        event,
                        attributes: &[],
                    }),
                )
                .unwrap();
            sequence += 1;
            black_box(outcome)
        })
    });

    let mut session = transcript_benchmark_session();
    let mut sequence = 1;
    let transcript = format!(
        "{:<256}",
        format!(
            "{} catalog item 9999 confirmation code 123456",
            "please check the current order details and available alternatives ".repeat(2)
        )
    );
    let transcript = &transcript[..256];
    criterion.bench_function("transcript_10000_literals_128_regexes", |bencher| {
        bencher.iter(|| {
            let outcome = session
                .process(
                    InputSequence(sequence),
                    Instant::now(),
                    TriggerInput::Transcript(CommittedTranscript {
                        speaker: TranscriptSpeaker::User,
                        text: transcript,
                    }),
                )
                .unwrap();
            sequence += 1;
            black_box(outcome)
        })
    });
}

criterion_group!(benches, benchmarks);
criterion_main!(benches);
