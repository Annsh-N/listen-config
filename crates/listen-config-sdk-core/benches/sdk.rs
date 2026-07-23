use criterion::{Criterion, criterion_group, criterion_main};
use listen_config_sdk_core::{
    SdkConnectionPlan, SdkControlCommand, SdkControlSink, SdkPolicy, SdkSession, SdkSessionOptions,
    SdkSinkReadiness, SdkSubmissionResult,
};

const POLICY: &str = include_str!("../../../sdk-fixtures/raw-flux-lifecycle.json");

struct Sink;

impl SdkControlSink for Sink {
    fn readiness(&mut self) -> SdkSinkReadiness {
        SdkSinkReadiness::Ready
    }

    fn submit(&mut self, _: SdkControlCommand) -> SdkSubmissionResult {
        SdkSubmissionResult::Accepted
    }
}

fn ready_session() -> (SdkSession, u64) {
    let fixture: serde_json::Value = serde_json::from_str(POLICY).unwrap();
    let policy = SdkPolicy::from_yaml(fixture["policy_yaml"].as_str().unwrap()).unwrap();
    let mut session = SdkSession::new(policy, SdkSessionOptions::default()).unwrap();
    let SdkConnectionPlan::RawFluxV2 { epoch, .. } = session.connection_plan().unwrap() else {
        panic!("expected Raw Flux")
    };
    session.transport_opened(epoch).unwrap();
    let mut sink = Sink;
    session
        .provider_message(epoch, fixture["connected"].as_str().unwrap(), &mut sink)
        .unwrap();
    (session, epoch)
}

fn benchmarks(criterion: &mut Criterion) {
    let (mut session, _) = ready_session();
    let mut sink = Sink;
    criterion.bench_function("sdk_before_audio_no_control", |bencher| {
        bencher.iter(|| session.before_audio(&mut sink).unwrap())
    });

    criterion.bench_function("sdk_compile_policy", |bencher| {
        let fixture: serde_json::Value = serde_json::from_str(POLICY).unwrap();
        let policy = fixture["policy_yaml"].as_str().unwrap();
        bencher.iter(|| SdkPolicy::from_yaml(policy).unwrap())
    });
}

criterion_group!(benches, benchmarks);
criterion_main!(benches);
