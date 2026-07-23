use std::sync::Arc;
use std::time::Instant;

use listen_config_core::{Compiler, Model, PolicyBuilder, ProviderKind};
use listen_config_driver::{
    AudioGate, ConnectionPlan, ControlSink, DriverCommand, DriverInput, RealtimeDriver,
    SinkReadiness, SubmissionResult,
};

struct HostWriter;

impl ControlSink for HostWriter {
    fn readiness(&mut self) -> SinkReadiness {
        SinkReadiness::Ready
    }

    fn submit(&mut self, command: DriverCommand<'_>) -> SubmissionResult {
        if let DriverCommand::ControlJson { json, .. } = command {
            let _text_frame = json;
        }
        SubmissionResult::Accepted
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let policy = Arc::new(
        Compiler::new()
            .compile(&PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn).build())?,
    );
    let mut driver = RealtimeDriver::new(policy)?;
    let now = Instant::now();
    let ConnectionPlan::RawFluxV2 {
        epoch, query_pairs, ..
    } = driver.connection_plan(now)?
    else {
        unreachable!()
    };
    let _connection_query = query_pairs;
    let _ = driver.transport_opened(epoch, now)?;

    let mut writer = HostWriter;
    let _ = driver.step(
        now,
        DriverInput::ProviderText {
            epoch,
            json: r#"{"type":"Connected","request_id":"request","sequence_id":0}"#,
        },
        &mut writer,
    )?;
    if let AudioGate::Allowed(_permit) = driver.before_audio(now, &mut writer)? {
        let _host_owned_audio = [0_u8; 2560];
    }
    Ok(())
}
