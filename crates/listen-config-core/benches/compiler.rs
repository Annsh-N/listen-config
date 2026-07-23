#![forbid(unsafe_code)]

use criterion::{Criterion, criterion_group, criterion_main};
use listen_config_core::{
    Compiler, Model, PhaseBuilder, PolicyBuilder, ProfileBuilder, ProviderKind, VocabularyBuilder,
};
use std::hint::black_box;

fn benchmark_compiler(criterion: &mut Criterion) {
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
    let compiler = Compiler::new();
    criterion.bench_function("compile_1000_phases", |bencher| {
        bencher.iter(|| compiler.compile(black_box(&document)).unwrap())
    });

    let compiled = compiler.compile(&document).unwrap();
    let handle = compiled.phase_handle("phase_999").unwrap();
    criterion.bench_function("phase_lookup_by_handle", |bencher| {
        bencher.iter(|| black_box(compiled.phase_by_handle(handle)).unwrap())
    });
}

criterion_group!(benches, benchmark_compiler);
criterion_main!(benches);
