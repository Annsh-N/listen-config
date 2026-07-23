#![forbid(unsafe_code)]

use listen_config_core::{Compiler, Model, PolicyBuilder, ProviderKind};
use listen_config_deepgram::{ControlArtifact, compile_transition};

fn compile_example(provider: ProviderKind) -> serde_json::Value {
    let document = PolicyBuilder::new(provider, Model::FluxGeneralMulti)
        .baseline_profile("deepgram/low-latency")
        .build();
    let policy = Compiler::new().compile(&document).unwrap();
    let mut desired = policy.baseline.clone();
    desired.eot_threshold = 0.8;
    desired.eager_eot_threshold = Some(0.5);
    desired.eot_timeout_ms = 3_000;
    desired.keyterms = vec!["Deepgram".to_owned(), "speech-to-text".to_owned()];
    desired.language_hints = vec!["en".to_owned(), "es".to_owned()];

    serde_json::to_value(
        compile_transition(&policy, &policy.baseline, &desired)
            .unwrap()
            .unwrap(),
    )
    .unwrap()
}

#[test]
fn raw_configure_matches_the_official_example_shape() {
    let expected: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/raw-configure.json")).unwrap();
    let actual = compile_example(ProviderKind::RawFluxV2);
    assert_eq!(actual, expected);
}

#[test]
fn voice_update_listen_matches_the_official_example_shape() {
    let expected: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/voice-agent-update-listen.json")).unwrap();
    let actual = compile_example(ProviderKind::VoiceAgent);
    assert!(matches!(
        serde_json::from_value::<ControlArtifact>(actual.clone()).unwrap(),
        ControlArtifact::VoiceAgent(_)
    ));
    assert_eq!(actual, expected);
}
