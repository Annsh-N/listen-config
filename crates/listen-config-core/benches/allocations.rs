#![forbid(unsafe_code)]

use listen_config_core::{
    Compiler, Model, PhaseBuilder, PolicyBuilder, ProfileBuilder, ProviderKind, VocabularyBuilder,
};
use std::hint::black_box;

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn main() {
    let mut builder = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn);
    for index in 0..100 {
        builder = builder.profile(
            format!("profile_{index}"),
            ProfileBuilder::new()
                .extends("deepgram/default")
                .eot_timeout_ms(3_000 + index * 10)
                .build(),
        );
    }
    for index in 0..1_000 {
        let mut vocabulary = VocabularyBuilder::new();
        for term in 0..100 {
            vocabulary = vocabulary
                .add_with_priority(format!("phase {index} term {term}"), (term % 101) as u8);
        }
        builder = builder.phase(
            format!("phase_{index}"),
            PhaseBuilder::new()
                .profile(format!("profile_{}", index % 100))
                .vocabulary(vocabulary.build())
                .build(),
        );
    }
    let document = builder.build();
    let profiler = dhat::Profiler::builder().testing().build();
    let compiled = Compiler::new().compile(black_box(&document)).unwrap();
    black_box(&compiled);
    let stats = dhat::HeapStats::get();
    println!(
        "compile_1000_phases allocations: total_blocks={} total_bytes={} peak_blocks={} peak_bytes={} retained_blocks={} retained_bytes={}",
        stats.total_blocks,
        stats.total_bytes,
        stats.max_blocks,
        stats.max_bytes,
        stats.curr_blocks,
        stats.curr_bytes
    );
    drop(profiler);
}
