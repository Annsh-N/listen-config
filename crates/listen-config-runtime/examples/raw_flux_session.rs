#![forbid(unsafe_code)]

use std::sync::Arc;
use std::time::Instant;

use listen_config_core::{Compiler, Model, PhaseBuilder, PolicyBuilder, ProviderKind};
use listen_config_deepgram::{InitialListenArtifact, parse_control_event};
use listen_config_runtime::{RuntimeSession, SessionArtifact};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let document = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
        .phase(
            "verify",
            PhaseBuilder::new()
                .profile("deepgram/high-reliability")
                .build(),
        )
        .build();
    let policy = Arc::new(Compiler::new().compile(&document)?);
    let mut session = RuntimeSession::new(Arc::clone(&policy));
    let now = Instant::now();

    let initial = session
        .next_action(now)?
        .expect("new connection needs settings");
    let SessionArtifact::Initial(InitialListenArtifact::RawFluxV2 { query_pairs }) =
        &initial.artifact
    else {
        unreachable!("the compiled provider is raw Flux");
    };
    println!("open /v2/listen with {query_pairs:?}");

    let connected = parse_control_event(
        ProviderKind::RawFluxV2,
        r#"{"type":"Connected","request_id":"request","sequence_id":0}"#,
    )?
    .expect("Connected is a control event");
    session.handle_provider_event(initial.connection_epoch, connected, now);

    session.request_phase("verify")?;
    let update = session
        .next_action(now)?
        .expect("phase changes configuration");
    println!("send {:?}", update.artifact);

    let success = parse_control_event(
        ProviderKind::RawFluxV2,
        r#"{
            "type":"ConfigureSuccess",
            "thresholds":{"eot_threshold":0.85,"eot_timeout_ms":8000},
            "keyterms":[],
            "language_hints":[]
        }"#,
    )?
    .expect("ConfigureSuccess is a control event");
    println!(
        "{:?}",
        session.handle_provider_event(update.connection_epoch, success, now)
    );
    Ok(())
}
