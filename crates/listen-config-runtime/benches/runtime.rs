#![forbid(unsafe_code)]

use std::hint::black_box;
use std::sync::Arc;
use std::time::Instant;

use criterion::{Criterion, criterion_group, criterion_main};
use listen_config_core::{
    Compiler, Model, PhaseBuilder, PolicyBuilder, ProviderKind, VocabularyBuilder,
};
use listen_config_deepgram::ProviderControlEvent;
use listen_config_runtime::{ListenTarget, RuntimeOptions, RuntimeSession, Startup};

fn compiled() -> Arc<listen_config_core::CompiledPolicy> {
    let mut vocabulary = VocabularyBuilder::new();
    for index in 0..100 {
        vocabulary = vocabulary.add_term(format!("keyterm {index}"));
    }
    Arc::new(
        Compiler::new()
            .compile(
                &PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralMulti)
                    .allow_experimental_profiles(true)
                    .phase(
                        "fast",
                        PhaseBuilder::new()
                            .profile("listen-config/short-value")
                            .vocabulary(vocabulary.build())
                            .build(),
                    )
                    .phase(
                        "careful",
                        PhaseBuilder::new()
                            .profile("deepgram/high-reliability")
                            .build(),
                    )
                    .build(),
            )
            .unwrap(),
    )
}

fn benchmark_runtime(criterion: &mut Criterion) {
    let policy = compiled();
    let fast = policy.phase_handle("fast").unwrap();
    let careful = policy.phase_handle("careful").unwrap();

    let mut session = RuntimeSession::with_startup(
        Arc::clone(&policy),
        Startup::AlreadyApplied(ListenTarget::Baseline),
        RuntimeOptions::default(),
    )
    .unwrap();
    criterion.bench_function("two_latest_wins_handle_requests", |bencher| {
        bencher.iter(|| {
            black_box(session.request_handle(fast).unwrap());
            black_box(session.request_handle(careful).unwrap());
        })
    });

    criterion.bench_function("compile_runtime_transition_100_keyterms", |bencher| {
        bencher.iter_batched(
            || {
                let mut session = RuntimeSession::with_startup(
                    Arc::clone(&policy),
                    Startup::AlreadyApplied(ListenTarget::Baseline),
                    RuntimeOptions::default(),
                )
                .unwrap();
                session.request_handle(fast).unwrap();
                session
            },
            |mut session| black_box(session.next_action(Instant::now()).unwrap()),
            criterion::BatchSize::SmallInput,
        )
    });

    let voice_policy = Arc::new(
        Compiler::new()
            .compile(
                &PolicyBuilder::new(ProviderKind::VoiceAgent, Model::FluxGeneralMulti)
                    .allow_experimental_profiles(true)
                    .phase(
                        "fast",
                        PhaseBuilder::new()
                            .profile("listen-config/short-value")
                            .build(),
                    )
                    .build(),
            )
            .unwrap(),
    );
    let voice_fast = voice_policy.phase_handle("fast").unwrap();
    criterion.bench_function("acknowledge_voice_transition", |bencher| {
        bencher.iter_batched(
            || {
                let mut session = RuntimeSession::with_startup(
                    Arc::clone(&voice_policy),
                    Startup::AlreadyApplied(ListenTarget::Baseline),
                    RuntimeOptions::default(),
                )
                .unwrap();
                session.request_handle(voice_fast).unwrap();
                let action = session.next_action(Instant::now()).unwrap().unwrap();
                (session, action.connection_epoch)
            },
            |(mut session, epoch)| {
                black_box(session.handle_provider_event(
                    epoch,
                    ProviderControlEvent::VoiceAgentListenUpdated,
                    Instant::now(),
                ))
            },
            criterion::BatchSize::SmallInput,
        )
    });

    criterion.bench_function("snapshot_ready_session", |bencher| {
        bencher.iter(|| black_box(session.snapshot()))
    });
}

criterion_group!(benches, benchmark_runtime);
criterion_main!(benches);
