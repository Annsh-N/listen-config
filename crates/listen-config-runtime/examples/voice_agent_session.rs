#![forbid(unsafe_code)]

use std::sync::Arc;
use std::time::Instant;

use listen_config_core::{Compiler, Model, PhaseBuilder, PolicyBuilder, ProviderKind};
use listen_config_deepgram::{InitialListenArtifact, parse_control_event};
use listen_config_runtime::{RuntimeSession, SessionArtifact};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let document = PolicyBuilder::new(ProviderKind::VoiceAgent, Model::FluxGeneralEn)
        .phase(
            "verify",
            PhaseBuilder::new()
                .profile("deepgram/high-reliability")
                .build(),
        )
        .build();
    let policy = Arc::new(Compiler::new().compile(&document)?);
    let mut session = RuntimeSession::new(policy);
    let now = Instant::now();

    // Call after Welcome; combine this listen fragment with application-owned Settings fields.
    let initial = session
        .next_action(now)?
        .expect("new connection needs settings");
    let SessionArtifact::Initial(InitialListenArtifact::VoiceAgent { listen }) = &initial.artifact
    else {
        unreachable!("the compiled provider is Voice Agent");
    };
    println!("place in Settings.agent.listen: {listen:?}");

    let applied = parse_control_event(ProviderKind::VoiceAgent, r#"{"type":"SettingsApplied"}"#)?
        .expect("SettingsApplied is a control event");
    session.handle_provider_event(initial.connection_epoch, applied, now);

    session.request_phase("verify")?;
    let update = session
        .next_action(now)?
        .expect("phase changes configuration");
    println!("send {:?}", update.artifact);

    let updated = parse_control_event(ProviderKind::VoiceAgent, r#"{"type":"ListenUpdated"}"#)?
        .expect("ListenUpdated is a control event");
    println!(
        "{:?}",
        session.handle_provider_event(update.connection_epoch, updated, now)
    );
    Ok(())
}
