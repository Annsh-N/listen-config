#![no_main]
#![forbid(unsafe_code)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use listen_config_core::{Compiler, Model, PolicyBuilder, ProviderKind};
use listen_config_driver::{
    ConnectionPlan, ControlSink, DriverCommand, DriverInput, RealtimeDriver, SinkReadiness,
    SubmissionResult, TransportStatus,
};
use listen_config_runtime::{TransportFailure, TransportFailureKind};
use libfuzzer_sys::fuzz_target;

struct FuzzSink {
    readiness: SinkReadiness,
    result: SubmissionResult,
}

impl ControlSink for FuzzSink {
    fn readiness(&mut self) -> SinkReadiness {
        self.readiness
    }

    fn submit(&mut self, _command: DriverCommand<'_>) -> SubmissionResult {
        self.result
    }
}

fuzz_target!(|data: &[u8]| {
    let policy = Arc::new(
        Compiler::new()
            .compile(
                &PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn).build(),
            )
            .expect("static fuzz policy is valid"),
    );
    let mut driver = RealtimeDriver::new(policy).expect("static driver is valid");
    let start = Instant::now();
    let mut epoch = driver.snapshot().epoch;
    let mut sink = FuzzSink {
        readiness: SinkReadiness::Ready,
        result: SubmissionResult::Accepted,
    };

    for (index, byte) in data.iter().copied().enumerate() {
        let now = start + Duration::from_millis(index as u64);
        sink.readiness = if byte & 1 == 0 {
            SinkReadiness::Ready
        } else {
            SinkReadiness::Backpressured
        };
        sink.result = match (byte / 2) % 3 {
            0 => SubmissionResult::Accepted,
            1 => SubmissionResult::DefinitelyNotSent,
            _ => SubmissionResult::PossiblySent,
        };
        match byte % 8 {
            0 => {
                if let Ok(ConnectionPlan::RawFluxV2 { epoch: next, .. }) =
                    driver.connection_plan(now)
                {
                    epoch = next;
                }
            }
            1 => {
                let _ = driver.transport_opened(epoch, now);
            }
            2 => {
                let json = if byte & 0x10 == 0 {
                    r#"{"type":"Connected","request_id":"fuzz","sequence_id":0}"#
                } else {
                    r#"{"type":"ConfigureFailure","code":"FUZZ"}"#
                };
                let _ = driver.step(
                    now,
                    DriverInput::ProviderText { epoch, json },
                    &mut sink,
                );
            }
            3 => {
                let _ = driver.before_audio(now, &mut sink);
            }
            4 => {
                let _ = driver.drive_control(now, &mut sink);
            }
            5 => {
                let _ = driver.handle_deadline(now);
            }
            6 => {
                let failure = TransportFailure::new(TransportFailureKind::Disconnected);
                let _ = driver.step(
                    now,
                    DriverInput::TransportLost {
                        epoch,
                        failure: &failure,
                    },
                    &mut sink,
                );
            }
            _ => {
                if driver.snapshot().transport == TransportStatus::NeedsReconnect
                    && let Ok(next) = driver.restart_connection()
                {
                    epoch = next;
                }
            }
        }
    }
});
