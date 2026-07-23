use std::hint::black_box;
use std::sync::Arc;
use std::time::Instant;

use listen_config_core::{
    ApplicationEventRule, AutomationBuilder, Compiler, EventDefinition, Model, PhaseBuilder,
    PolicyBuilder, ProviderKind, RuleBuilder, RuleSourceDefinition, VocabularyBuilder,
};
use listen_config_driver::{
    ConnectionPlan, ControlSink, DriverCommand, DriverInput, RealtimeDriver, SinkReadiness,
    SubmissionResult,
};
use listen_config_trigger::{ApplicationEvent, TriggerInput};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

struct ReadySink;

impl ControlSink for ReadySink {
    fn readiness(&mut self) -> SinkReadiness {
        SinkReadiness::Ready
    }

    fn submit(&mut self, _command: DriverCommand<'_>) -> SubmissionResult {
        SubmissionResult::Accepted
    }
}

fn main() {
    let automation = AutomationBuilder::new()
        .event("select", EventDefinition::default())
        .rule(
            "select",
            RuleBuilder::new(
                RuleSourceDefinition::ApplicationEvent(ApplicationEventRule {
                    event: "select".to_owned(),
                    predicates: Default::default(),
                }),
                "target",
            )
            .build(),
        )
        .build();
    let mut baseline_vocabulary = VocabularyBuilder::new();
    for index in 0..100 {
        baseline_vocabulary = baseline_vocabulary.add_term(format!("baseline keyterm {index}"));
    }
    let policy = Arc::new(
        Compiler::new()
            .compile(
                &PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
                    .baseline_vocabulary(baseline_vocabulary.build())
                    .phase(
                        "target",
                        PhaseBuilder::new()
                            .profile("deepgram/high-reliability")
                            .build(),
                    )
                    .automation(automation)
                    .build(),
            )
            .unwrap(),
    );
    let event = policy.event_handle("select").unwrap();
    let mut driver = RealtimeDriver::new(policy).unwrap();
    let ConnectionPlan::RawFluxV2 { epoch, .. } = driver.connection_plan(Instant::now()).unwrap()
    else {
        unreachable!()
    };
    let _ = driver.transport_opened(epoch, Instant::now()).unwrap();
    let mut sink = ReadySink;
    let _ = driver
        .step(
            Instant::now(),
            DriverInput::ProviderText {
                epoch,
                json: r#"{"type":"Connected","request_id":"allocation","sequence_id":0}"#,
            },
            &mut sink,
        )
        .unwrap();

    let profiler = dhat::Profiler::builder().testing().build();
    for _ in 0..1_000_000 {
        let _ = black_box(driver.before_audio(Instant::now(), &mut sink).unwrap());
    }
    let stats = dhat::HeapStats::get();
    assert_eq!(stats.total_blocks, 0, "audio permits must not allocate");
    drop(profiler);

    let _ = driver
        .step(
            Instant::now(),
            DriverInput::Trigger(TriggerInput::ApplicationEvent(ApplicationEvent {
                event,
                attributes: &[],
            })),
            &mut sink,
        )
        .unwrap();
    let profiler = dhat::Profiler::builder().testing().build();
    for _ in 0..1_000_000 {
        let _ = black_box(
            driver
                .step(
                    Instant::now(),
                    DriverInput::Trigger(TriggerInput::ApplicationEvent(ApplicationEvent {
                        event,
                        attributes: &[],
                    })),
                    &mut sink,
                )
                .unwrap(),
        );
    }
    let stats = dhat::HeapStats::get();
    assert_eq!(
        stats.total_blocks, 0,
        "latest-wins request bursts must not allocate"
    );
    drop(profiler);
}
