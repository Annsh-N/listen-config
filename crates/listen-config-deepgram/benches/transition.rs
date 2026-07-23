#![forbid(unsafe_code)]

use criterion::{Criterion, criterion_group, criterion_main};
use listen_config_core::{
    Compiler, Model, PhaseBuilder, PolicyBuilder, ProviderKind, VocabularyBuilder,
};
use listen_config_deepgram::compile_transition;
use std::hint::black_box;

fn benchmark_transition(criterion: &mut Criterion) {
    for provider in [ProviderKind::RawFluxV2, ProviderKind::VoiceAgent] {
        let document = PolicyBuilder::new(provider, Model::FluxGeneralMulti)
            .baseline_profile("deepgram/low-latency")
            .phase(
                "collect_account",
                PhaseBuilder::new()
                    .profile("deepgram/complex-pipeline")
                    .vocabulary(
                        VocabularyBuilder::new()
                            .add_term("account number")
                            .add_term("verification code")
                            .build(),
                    )
                    .build(),
            )
            .build();
        let policy = Compiler::new().compile(&document).unwrap();
        let desired = &policy.phase("collect_account").unwrap().desired;
        let name = match provider {
            ProviderKind::RawFluxV2 => "compile_transition_raw_flux",
            ProviderKind::VoiceAgent => "compile_transition_voice_agent",
        };
        criterion.bench_function(name, |bencher| {
            bencher.iter(|| {
                compile_transition(
                    black_box(&policy),
                    black_box(&policy.baseline),
                    black_box(desired),
                )
                .unwrap()
            })
        });
    }
}

criterion_group!(benches, benchmark_transition);
criterion_main!(benches);
