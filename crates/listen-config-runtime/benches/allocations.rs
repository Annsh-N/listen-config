#![forbid(unsafe_code)]

use std::hint::black_box;
use std::sync::Arc;

use listen_config_core::{Compiler, Model, PhaseBuilder, PolicyBuilder, ProviderKind};
use listen_config_runtime::{ListenTarget, RuntimeOptions, RuntimeSession, Startup};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn main() {
    let policy = Arc::new(
        Compiler::new()
            .compile(
                &PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
                    .allow_experimental_profiles(true)
                    .phase(
                        "a",
                        PhaseBuilder::new()
                            .profile("listen-config/short-value")
                            .build(),
                    )
                    .phase(
                        "b",
                        PhaseBuilder::new()
                            .profile("deepgram/high-reliability")
                            .build(),
                    )
                    .build(),
            )
            .unwrap(),
    );
    let a = policy.phase_handle("a").unwrap();
    let b = policy.phase_handle("b").unwrap();
    let mut session = RuntimeSession::with_startup(
        policy,
        Startup::AlreadyApplied(ListenTarget::Baseline),
        RuntimeOptions::default(),
    )
    .unwrap();

    let profiler = dhat::Profiler::builder().testing().build();
    for index in 0..1_000_000 {
        let handle = if index % 2 == 0 { a } else { b };
        black_box(session.request_handle(handle).unwrap());
    }
    let stats = dhat::HeapStats::get();
    println!(
        "latest_wins_1000000_requests allocations: total_blocks={} total_bytes={} peak_blocks={} peak_bytes={} retained_blocks={} retained_bytes={}",
        stats.total_blocks,
        stats.total_bytes,
        stats.max_blocks,
        stats.max_bytes,
        stats.curr_blocks,
        stats.curr_bytes
    );
    assert_eq!(
        stats.total_blocks, 0,
        "phase-handle requests must not allocate"
    );
    drop(profiler);
}
