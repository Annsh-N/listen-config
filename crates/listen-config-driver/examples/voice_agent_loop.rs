use std::sync::Arc;
use std::time::Instant;

use listen_config_core::{Compiler, Model, PolicyBuilder, ProviderKind};
use listen_config_driver::{
    AudioGate, ConnectionPlan, ControlSink, DriverCommand, DriverInput, RealtimeDriver,
    SinkReadiness, SubmissionResult,
};

struct VoiceWriter;

impl ControlSink for VoiceWriter {
    fn readiness(&mut self) -> SinkReadiness {
        SinkReadiness::Ready
    }

    fn submit(&mut self, command: DriverCommand<'_>) -> SubmissionResult {
        if let DriverCommand::VoiceAgentSettings { listen, .. } = command {
            let _listen_fragment = listen;
            // Compose this fragment with host-owned audio, Think, and Speak settings.
        }
        SubmissionResult::Accepted
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let policy = Arc::new(
        Compiler::new()
            .compile(&PolicyBuilder::new(ProviderKind::VoiceAgent, Model::FluxGeneralEn).build())?,
    );
    let mut driver = RealtimeDriver::new(policy)?;
    let now = Instant::now();
    let ConnectionPlan::VoiceAgent { epoch } = driver.connection_plan(now)? else {
        unreachable!()
    };
    let _ = driver.transport_opened(epoch, now)?;
    let mut writer = VoiceWriter;
    let _ = driver.step(
        now,
        DriverInput::ProviderText {
            epoch,
            json: r#"{"type":"Welcome","request_id":"request"}"#,
        },
        &mut writer,
    )?;
    let _ = driver.step(
        now,
        DriverInput::ProviderText {
            epoch,
            json: r#"{"type":"SettingsApplied"}"#,
        },
        &mut writer,
    )?;
    assert!(matches!(
        driver.before_audio(now, &mut writer)?,
        AudioGate::Allowed(_)
    ));
    Ok(())
}
