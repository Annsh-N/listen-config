use std::collections::BTreeMap;
use std::hint::black_box;
use std::sync::Arc;
use std::time::Instant;

use criterion::{Criterion, criterion_group, criterion_main};
use listen_config_core::{
    ApplicationEventRule, AutomationBuilder, Compiler, EventDefinition, Model, PhaseBuilder,
    PolicyBuilder, ProviderKind, RuleBuilder, RuleSourceDefinition, VocabularyBuilder,
};
use listen_config_driver::{
    AudioGate, ConnectionPlan, ControlSink, DriverCommand, DriverInput, RealtimeDriver,
    SinkReadiness, SubmissionResult,
};
use listen_config_trigger::{ApplicationEvent, TriggerInput, TriggerPlan};

struct ReadySink;

impl ControlSink for ReadySink {
    fn readiness(&mut self) -> SinkReadiness {
        SinkReadiness::Ready
    }

    fn submit(&mut self, _command: DriverCommand<'_>) -> SubmissionResult {
        SubmissionResult::Accepted
    }
}

fn benchmark_plan() -> (Arc<TriggerPlan>, listen_config_core::EventHandle) {
    let mut vocabulary = VocabularyBuilder::new();
    for index in 0..100 {
        vocabulary = vocabulary.add_term(format!("keyterm {index}"));
    }
    let mut automation = AutomationBuilder::new();
    for index in 0..1_000 {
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
    let policy = Arc::new(
        Compiler::new()
            .compile(
                &PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
                    .phase(
                        "target",
                        PhaseBuilder::new()
                            .profile("deepgram/high-reliability")
                            .vocabulary(vocabulary.build())
                            .build(),
                    )
                    .automation(automation.build())
                    .build(),
            )
            .unwrap(),
    );
    let event = policy.event_handle("event_999").unwrap();
    (TriggerPlan::compile(policy).unwrap(), event)
}

fn connected_driver(plan: Arc<TriggerPlan>) -> RealtimeDriver {
    let now = Instant::now();
    let mut driver = RealtimeDriver::with_plan(plan, Default::default()).unwrap();
    let ConnectionPlan::RawFluxV2 { epoch, .. } = driver.connection_plan(now).unwrap() else {
        unreachable!()
    };
    let _ = driver.transport_opened(epoch, now).unwrap();
    let _ = driver
        .step(
            now,
            DriverInput::ProviderText {
                epoch,
                json: r#"{"type":"Connected","request_id":"bench","sequence_id":0}"#,
            },
            &mut ReadySink,
        )
        .unwrap();
    driver
}

fn benchmark_driver(criterion: &mut Criterion) {
    let policy = Arc::new(
        Compiler::new()
            .compile(&PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn).build())
            .unwrap(),
    );
    let mut driver = RealtimeDriver::new(policy).unwrap();
    let ConnectionPlan::RawFluxV2 { epoch, .. } = driver.connection_plan(Instant::now()).unwrap()
    else {
        unreachable!()
    };
    let _ = driver.transport_opened(epoch, Instant::now()).unwrap();
    let mut sink = ReadySink;
    criterion.bench_function("audio_gate_raw_flux", |bencher| {
        bencher.iter(|| {
            let gate = driver.before_audio(Instant::now(), &mut sink).unwrap();
            assert!(matches!(gate, AudioGate::Allowed(_)));
            black_box(gate)
        })
    });

    let (plan, event) = benchmark_plan();
    criterion.bench_function("event_1000_rules_to_control_100_keyterms", |bencher| {
        bencher.iter_batched(
            || connected_driver(Arc::clone(&plan)),
            |mut driver| {
                black_box(
                    driver
                        .step(
                            Instant::now(),
                            DriverInput::Trigger(TriggerInput::ApplicationEvent(
                                ApplicationEvent {
                                    event,
                                    attributes: &[],
                                },
                            )),
                            &mut ReadySink,
                        )
                        .unwrap(),
                )
            },
            criterion::BatchSize::SmallInput,
        )
    });
}

criterion_group!(benches, benchmark_driver);
criterion_main!(benches);
