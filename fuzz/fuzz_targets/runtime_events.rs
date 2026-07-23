#![no_main]
#![forbid(unsafe_code)]

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use listen_config_core::{CompiledPolicy, Compiler, Model, PhaseBuilder, PolicyBuilder, ProviderKind};
use listen_config_deepgram::{
    ProviderControlEvent, RawFluxConfigureFailure, RawFluxConfigureSuccess, RawFluxThresholdState,
};
use listen_config_runtime::{
    ListenTarget, RuntimeOptions, RuntimeSession, Startup, TransportFailure, TransportFailureKind,
};
use libfuzzer_sys::fuzz_target;

fn policy() -> Arc<CompiledPolicy> {
    static POLICY: OnceLock<Arc<CompiledPolicy>> = OnceLock::new();
    Arc::clone(POLICY.get_or_init(|| {
        Arc::new(
            Compiler::new()
                .compile(
                    &PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
                        .allow_experimental_profiles(true)
                        .phase(
                            "a",
                            PhaseBuilder::new().profile("listen-config/short-value").build(),
                        )
                        .phase(
                            "b",
                            PhaseBuilder::new()
                                .profile("deepgram/high-reliability")
                                .build(),
                        )
                        .build(),
                )
                .expect("static fuzz policy is valid"),
        )
    }))
}

fuzz_target!(|data: &[u8]| {
    let policy = policy();
    let mut session = RuntimeSession::with_startup(
        Arc::clone(&policy),
        Startup::AlreadyApplied(ListenTarget::Baseline),
        RuntimeOptions::default(),
    )
    .expect("static startup is valid");
    let start = Instant::now();

    for (index, operation) in data.iter().copied().enumerate() {
        let now = start + Duration::from_millis(index as u64);
        match operation % 9 {
            0 => {
                let _ = session.request_phase("a");
            }
            1 => {
                let _ = session.request_phase("b");
            }
            2 => {
                let _ = session.request_baseline();
            }
            3 => {
                let _ = session.next_action(now);
            }
            4 => {
                let snapshot = session.snapshot();
                if let Some(pending) = snapshot.pending {
                    let config = match pending.target {
                        ListenTarget::Baseline => &policy.baseline,
                        ListenTarget::Phase(handle) => {
                            &policy
                                .phase_by_handle(handle)
                                .expect("runtime validates handles")
                                .desired
                        }
                        _ => continue,
                    };
                    let event =
                        ProviderControlEvent::RawFluxConfigureSuccess(RawFluxConfigureSuccess {
                            request_id: None,
                            sequence_id: None,
                            thresholds: RawFluxThresholdState {
                                eot_threshold: config.eot_threshold,
                                eager_eot_threshold: config.eager_eot_threshold,
                                eot_timeout_ms: config.eot_timeout_ms,
                            },
                            keyterms: config.keyterms.clone(),
                            language_hints: config.language_hints.clone(),
                        });
                    let _ = session.handle_provider_event(snapshot.connection_epoch, event, now);
                }
            }
            5 => {
                let snapshot = session.snapshot();
                let _ = session.handle_provider_event(
                    snapshot.connection_epoch,
                    ProviderControlEvent::RawFluxConfigureFailure(RawFluxConfigureFailure {
                        request_id: None,
                        sequence_id: None,
                        code: Some("REJECTED".to_owned()),
                        description: None,
                    }),
                    now,
                );
            }
            6 => {
                if let Some((id, deadline)) = session.deadline() {
                    let _ = session.handle_timeout(id, deadline);
                }
            }
            7 => {
                let _ = session.transport_lost(
                    session.connection_epoch(),
                    TransportFailure::new(TransportFailureKind::Disconnected),
                );
            }
            _ => {
                let _ = session.restart_connection();
            }
        }
    }
});
