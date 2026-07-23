use std::sync::Arc;

use listen_config_core::{Compiler, Model, PolicyBuilder, ProviderKind};
use listen_config_driver::RealtimeDriver;
use listen_config_trigger::TriggerPlan;

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn main() {
    let policy = Arc::new(
        Compiler::new()
            .compile(&PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn).build())
            .unwrap(),
    );
    let plan = TriggerPlan::compile(policy).unwrap();
    let profiler = dhat::Profiler::builder().testing().build();
    let drivers: Vec<_> = (0..10_000)
        .map(|_| RealtimeDriver::with_plan(Arc::clone(&plan), Default::default()).unwrap())
        .collect();
    let stats = dhat::HeapStats::get();
    println!(
        "10000_driver_sessions current_bytes={} current_blocks={} peak_bytes={}",
        stats.curr_bytes, stats.curr_blocks, stats.max_bytes
    );
    assert!(
        stats.curr_bytes <= 512 * 1024 * 1024,
        "10,000 driver sessions must retain at most 512 MiB"
    );
    drop(drivers);
    drop(profiler);
}
