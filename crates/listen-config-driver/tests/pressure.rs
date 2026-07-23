#![forbid(unsafe_code)]

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use listen_config_core::{
    ApplicationEventRule, AutomationBuilder, Compiler, EventDefinition, EventHandle, Model,
    PhaseBuilder, PolicyBuilder, ProviderKind, RuleBuilder, RuleSourceDefinition,
};
use listen_config_driver::{
    AudioGate, ConnectionPlan, ControlSink, DriverCommand, DriverControlEvent, DriverInput,
    DriverInputEvent, RealtimeDriver, SinkReadiness, SubmissionResult,
};
use listen_config_trigger::{ApplicationEvent, TriggerInput, TriggerPlan, TurnSignal};

const SUCCESS_A: &str = r#"{"type":"ConfigureSuccess","thresholds":{"eot_threshold":0.85,"eot_timeout_ms":8000},"keyterms":[],"language_hints":[]}"#;
const SUCCESS_B: &str = r#"{"type":"ConfigureSuccess","thresholds":{"eot_threshold":0.7,"eot_timeout_ms":5000},"keyterms":[],"language_hints":[]}"#;
const SAMPLE_LIMIT: usize = 100_000;

struct NullSink;

impl ControlSink for NullSink {
    fn readiness(&mut self) -> SinkReadiness {
        SinkReadiness::Ready
    }

    fn submit(&mut self, _command: DriverCommand<'_>) -> SubmissionResult {
        SubmissionResult::Accepted
    }
}

struct QualificationPlan {
    plan: Arc<TriggerPlan>,
    event_a: EventHandle,
    event_b: EventHandle,
}

fn plan() -> QualificationPlan {
    let automation = AutomationBuilder::new()
        .event("select_a", EventDefinition::default())
        .event("select_b", EventDefinition::default())
        .rule(
            "select_a",
            RuleBuilder::new(
                RuleSourceDefinition::ApplicationEvent(ApplicationEventRule {
                    event: "select_a".to_owned(),
                    predicates: BTreeMap::new(),
                }),
                "phase_a",
            )
            .group("workflow")
            .build(),
        )
        .rule(
            "select_b",
            RuleBuilder::new(
                RuleSourceDefinition::ApplicationEvent(ApplicationEventRule {
                    event: "select_b".to_owned(),
                    predicates: BTreeMap::new(),
                }),
                "phase_b",
            )
            .group("workflow")
            .build(),
        )
        .build();
    let policy = Arc::new(
        Compiler::new()
            .compile(
                &PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
                    .phase(
                        "phase_a",
                        PhaseBuilder::new()
                            .profile("deepgram/high-reliability")
                            .build(),
                    )
                    .phase(
                        "phase_b",
                        PhaseBuilder::new().profile("deepgram/default").build(),
                    )
                    .automation(automation)
                    .build(),
            )
            .unwrap(),
    );
    let event_a = policy.event_handle("select_a").unwrap();
    let event_b = policy.event_handle("select_b").unwrap();
    QualificationPlan {
        plan: TriggerPlan::compile(policy).unwrap(),
        event_a,
        event_b,
    }
}

struct WorkerMetrics {
    permits: u64,
    selection_inputs: u64,
    control_updates: u64,
    burst_latencies: Vec<u64>,
    control_latencies: Vec<u64>,
    gate_latencies: Vec<u64>,
}

#[test]
#[ignore = "10,000-session qualification workload; run in the qualification workflow"]
fn ten_thousand_sessions_preserve_ordering_under_steady_load_and_phase_burst() {
    let session_count = environment_number("LISTEN_CONFIG_STRESS_SESSIONS", 10_000_usize);
    let seconds = environment_number("LISTEN_CONFIG_STRESS_SECONDS", 60_u64);
    assert!(session_count > 0);
    assert!(seconds > 0);
    let workers = 8.min(session_count);
    let per_worker = session_count.div_ceil(workers);
    let qualification = plan();
    let barrier = Arc::new(Barrier::new(workers));

    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for worker in 0..workers {
            let plan = Arc::clone(&qualification.plan);
            let barrier = Arc::clone(&barrier);
            let event_a = qualification.event_a;
            let event_b = qualification.event_b;
            handles.push(scope.spawn(move || {
                let count = per_worker.min(session_count.saturating_sub(worker * per_worker));
                let mut sink = NullSink;
                let mut drivers = Vec::with_capacity(count);
                for _ in 0..count {
                    let now = Instant::now();
                    let mut driver =
                        RealtimeDriver::with_plan(Arc::clone(&plan), Default::default()).unwrap();
                    let ConnectionPlan::RawFluxV2 { epoch, .. } =
                        driver.connection_plan(now).unwrap()
                    else {
                        unreachable!()
                    };
                    let _ = driver.transport_opened(epoch, now).unwrap();
                    let _ = driver
                        .step(
                            now,
                            DriverInput::ProviderText {
                                epoch,
                                json: r#"{"type":"Connected","request_id":"load","sequence_id":0}"#,
                            },
                            &mut sink,
                        )
                        .unwrap();
                    drivers.push(driver);
                }

                barrier.wait();
                let mut burst_latencies = Vec::with_capacity(drivers.len());
                for driver in &mut drivers {
                    let started = Instant::now();
                    let outcome = select(driver, event_a, &mut sink);
                    burst_latencies.push(started.elapsed().as_nanos() as u64);
                    assert_eq!(outcome, DriverControlEvent::Submitted);
                }
                for driver in &mut drivers {
                    acknowledge(driver, SUCCESS_A, &mut sink);
                }

                let started = Instant::now();
                let end = started + Duration::from_secs(seconds);
                let control_interval = Duration::from_micros((workers as u64) * 1_000);
                let mut next_audio = started;
                let mut next_selection = started;
                let mut next_control = started;
                let mut selection_started = false;
                let mut control_cursor = 0_usize;
                let mut control_sequence = worker as u64;
                let mut target_b = vec![false; drivers.len()];
                let mut pending = vec![false; drivers.len()];
                let mut acknowledgements = BinaryHeap::new();
                let mut permits = 0_u64;
                let mut selection_inputs = 0_u64;
                let mut control_updates = 0_u64;
                let mut control_latencies = Vec::with_capacity(SAMPLE_LIMIT.min(count * 8));
                let mut gate_latencies = Vec::with_capacity(SAMPLE_LIMIT.min(count * 8));

                while Instant::now() < end {
                    let now = Instant::now();
                    while let Some(Reverse((due, index, selected_b))) =
                        acknowledgements.peek().copied()
                    {
                        if due > now {
                            break;
                        }
                        acknowledgements.pop();
                        acknowledge(
                            &mut drivers[index],
                            if selected_b { SUCCESS_B } else { SUCCESS_A },
                            &mut sink,
                        );
                        pending[index] = false;
                    }

                    if now >= next_control {
                        if let Some(index) = next_available(&pending, &mut control_cursor) {
                            target_b[index] = !target_b[index];
                            let event = if target_b[index] { event_b } else { event_a };
                            let control_started = Instant::now();
                            assert_eq!(
                                select(&mut drivers[index], event, &mut sink),
                                DriverControlEvent::Submitted
                            );
                            if control_latencies.len() < SAMPLE_LIMIT {
                                control_latencies.push(control_started.elapsed().as_nanos() as u64);
                            }
                            pending[index] = true;
                            let global_index = worker * per_worker + index;
                            let delay_ms = 1
                                + (control_sequence
                                    .wrapping_mul(7_919)
                                    .wrapping_add(global_index as u64)
                                    % 4_900);
                            acknowledgements.push(Reverse((
                                now + Duration::from_millis(delay_ms),
                                index,
                                target_b[index],
                            )));
                            control_updates += 1;
                            control_sequence = control_sequence.wrapping_add(workers as u64);
                        }
                        next_control += control_interval;
                    }

                    if now >= next_selection {
                        let turn = if selection_started {
                            TurnSignal::UserEnded
                        } else {
                            TurnSignal::UserStarted
                        };
                        for driver in &mut drivers {
                            let _ = driver
                                .step(
                                    now,
                                    DriverInput::Trigger(TriggerInput::Turn(turn)),
                                    &mut sink,
                                )
                                .unwrap();
                            selection_inputs += 1;
                        }
                        selection_started = !selection_started;
                        next_selection += Duration::from_millis(500);
                    }

                    if now >= next_audio {
                        for driver in &mut drivers {
                            let gate_started = Instant::now();
                            assert!(matches!(
                                driver.before_audio(now, &mut sink).unwrap(),
                                AudioGate::Allowed(_)
                            ));
                            if gate_latencies.len() < SAMPLE_LIMIT {
                                gate_latencies.push(gate_started.elapsed().as_nanos() as u64);
                            }
                            permits += 1;
                        }
                        next_audio += Duration::from_millis(80);
                    }

                    let next_due = acknowledgements
                        .peek()
                        .map(|Reverse((due, _, _))| *due)
                        .unwrap_or(end);
                    let wake = next_audio
                        .min(next_selection)
                        .min(next_control)
                        .min(next_due)
                        .min(end);
                    let current = Instant::now();
                    if wake > current {
                        std::thread::sleep((wake - current).min(Duration::from_millis(1)));
                    }
                }

                WorkerMetrics {
                    permits,
                    selection_inputs,
                    control_updates,
                    burst_latencies,
                    control_latencies,
                    gate_latencies,
                }
            }));
        }

        let mut metrics = WorkerMetrics {
            permits: 0,
            selection_inputs: 0,
            control_updates: 0,
            burst_latencies: Vec::with_capacity(session_count),
            control_latencies: Vec::with_capacity(SAMPLE_LIMIT),
            gate_latencies: Vec::with_capacity(SAMPLE_LIMIT),
        };
        for handle in handles {
            let mut worker = handle.join().unwrap();
            metrics.permits += worker.permits;
            metrics.selection_inputs += worker.selection_inputs;
            metrics.control_updates += worker.control_updates;
            metrics.burst_latencies.append(&mut worker.burst_latencies);
            append_bounded(
                &mut metrics.control_latencies,
                &mut worker.control_latencies,
            );
            append_bounded(&mut metrics.gate_latencies, &mut worker.gate_latencies);
        }

        assert!(metrics.permits >= session_count as u64);
        let expected_selection_inputs = session_count as u64 * seconds * 2;
        assert!(metrics.selection_inputs >= expected_selection_inputs);
        let expected_control_updates = seconds * 1_000;
        assert!(metrics.control_updates >= expected_control_updates.saturating_sub(workers as u64));
        metrics.burst_latencies.sort_unstable();
        metrics.control_latencies.sort_unstable();
        metrics.gate_latencies.sort_unstable();
        let burst_p99 = percentile(&metrics.burst_latencies, 99.0);
        let burst_p999 = percentile(&metrics.burst_latencies, 99.9);
        let control_p99 = percentile(&metrics.control_latencies, 99.0);
        let control_p999 = percentile(&metrics.control_latencies, 99.9);
        let gate_p99 = percentile(&metrics.gate_latencies, 99.0);
        let gate_p999 = percentile(&metrics.gate_latencies, 99.9);
        println!(
            "sessions={session_count} permits={} selection_inputs={} control_updates={} burst_p99_ns={burst_p99} burst_p999_ns={burst_p999} control_p99_ns={control_p99} control_p999_ns={control_p999} gate_p99_ns={gate_p99} gate_p999_ns={gate_p999}",
            metrics.permits, metrics.selection_inputs, metrics.control_updates
        );
        if std::env::var_os("LISTEN_CONFIG_ENFORCE_SLOS").is_some() {
            assert!(burst_p99 <= 500_000, "phase burst p99 exceeds 500 us");
            assert!(burst_p999 <= 1_000_000, "phase burst p99.9 exceeds 1 ms");
            assert!(control_p99 <= 50_000, "steady control p99 exceeds 50 us");
            assert!(
                control_p999 <= 100_000,
                "steady control p99.9 exceeds 100 us"
            );
            assert!(gate_p99 <= 500, "audio gate p99 exceeds 0.5 us");
            assert!(gate_p999 <= 1_000, "audio gate p99.9 exceeds 1 us");
        }
    });
}

fn select(
    driver: &mut RealtimeDriver,
    event: EventHandle,
    sink: &mut NullSink,
) -> DriverControlEvent {
    driver
        .step(
            Instant::now(),
            DriverInput::Trigger(TriggerInput::ApplicationEvent(ApplicationEvent {
                event,
                attributes: &[],
            })),
            sink,
        )
        .unwrap()
        .control
}

fn acknowledge(driver: &mut RealtimeDriver, json: &str, sink: &mut NullSink) {
    let epoch = driver.snapshot().epoch;
    let outcome = driver
        .step(
            Instant::now(),
            DriverInput::ProviderText { epoch, json },
            sink,
        )
        .unwrap();
    assert_eq!(outcome.input, DriverInputEvent::ProviderAcknowledged);
}

fn next_available(pending: &[bool], cursor: &mut usize) -> Option<usize> {
    for _ in 0..pending.len() {
        let index = *cursor;
        *cursor = (*cursor + 1) % pending.len();
        if !pending[index] {
            return Some(index);
        }
    }
    None
}

fn append_bounded(destination: &mut Vec<u64>, source: &mut Vec<u64>) {
    let remaining = SAMPLE_LIMIT.saturating_sub(destination.len());
    destination.extend(source.drain(..remaining.min(source.len())));
}

fn environment_number<T>(name: &str, default: T) -> T
where
    T: std::str::FromStr,
{
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

fn percentile(sorted: &[u64], percentile: f64) -> u64 {
    assert!(!sorted.is_empty());
    let index = ((percentile / 100.0) * sorted.len().saturating_sub(1) as f64).ceil() as usize;
    sorted[index.min(sorted.len() - 1)]
}
