#![forbid(unsafe_code)]

use std::collections::VecDeque;
use std::error::Error;

use listen_config_sdk_core::{
    SdkAudioGate, SdkConnectionPlan, SdkControlCommand, SdkControlSink, SdkOutcome, SdkPolicy,
    SdkRuntimeTerm, SdkSession, SdkSessionOptions, SdkSinkReadiness, SdkSubmissionResult,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

const POLICY: &str = include_str!("../../../demos/account-recovery/policy.yaml");
const SCENARIO: &str = include_str!("../../../demos/account-recovery/scenario.json");
const RECORDING: &str = include_str!("../../../demos/account-recovery/recording.json");

#[derive(Deserialize)]
struct Scenario {
    name: String,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
struct Step {
    action: String,
    event: Option<String>,
    slot: Option<String>,
    #[serde(default)]
    terms: Vec<SdkRuntimeTerm>,
    note: String,
    expect_status: String,
    expect_applied: Option<String>,
    expect_desired: String,
    expect_control: Option<String>,
    expect_commands: Option<usize>,
    expect_audio: Option<String>,
}

#[derive(Serialize)]
struct Recording {
    scenario: String,
    records: Vec<Record>,
}

#[derive(Serialize)]
struct Record {
    step: usize,
    action: String,
    note: String,
    status: String,
    applied: Option<String>,
    desired: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    input: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    control: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    audio: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    query: Vec<QueryPair>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    commands: Vec<Value>,
}

#[derive(Serialize)]
struct QueryPair {
    name: String,
    value: String,
}

#[derive(Default)]
struct RecordingSink {
    pending: VecDeque<SdkControlCommand>,
    emitted: Vec<Value>,
}

impl RecordingSink {
    fn take_emitted(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.emitted)
    }
}

impl SdkControlSink for RecordingSink {
    fn readiness(&mut self) -> SdkSinkReadiness {
        SdkSinkReadiness::Ready
    }

    fn submit(&mut self, command: SdkControlCommand) -> SdkSubmissionResult {
        self.emitted.push(command.payload.clone());
        self.pending.push_back(command);
        SdkSubmissionResult::Accepted
    }
}

#[derive(Default)]
struct ProviderState {
    eot_threshold: f64,
    eager_eot_threshold: Option<f64>,
    eot_timeout_ms: u32,
    keyterms: Vec<String>,
    language_hints: Vec<String>,
}

impl ProviderState {
    fn from_query(query: &[listen_config_sdk_core::SdkQueryPair]) -> Result<Self, Box<dyn Error>> {
        let mut state = Self::default();
        for pair in query {
            match pair.name.as_str() {
                "eot_threshold" => state.eot_threshold = pair.value.parse()?,
                "eager_eot_threshold" => state.eager_eot_threshold = Some(pair.value.parse()?),
                "eot_timeout_ms" => state.eot_timeout_ms = pair.value.parse()?,
                "keyterm" => state.keyterms.push(pair.value.clone()),
                "language_hint" => state.language_hints.push(pair.value.clone()),
                _ => {}
            }
        }
        Ok(state)
    }

    fn acknowledge(&mut self, command: &SdkControlCommand) -> Value {
        if let Some(thresholds) = command.payload.get("thresholds") {
            if let Some(value) = thresholds.get("eot_threshold").and_then(Value::as_f64) {
                self.eot_threshold = value;
            }
            if let Some(value) = thresholds
                .get("eager_eot_threshold")
                .and_then(Value::as_f64)
            {
                self.eager_eot_threshold = Some(value);
            }
            if let Some(value) = thresholds.get("eot_timeout_ms").and_then(Value::as_u64) {
                self.eot_timeout_ms = u32::try_from(value).expect("timeout fits u32");
            }
        }
        if let Some(values) = command.payload.get("keyterms").and_then(Value::as_array) {
            self.keyterms = string_array(values);
        }
        if let Some(values) = command
            .payload
            .get("language_hints")
            .and_then(Value::as_array)
        {
            self.language_hints = string_array(values);
        }

        let mut thresholds = Map::new();
        thresholds.insert("eot_threshold".to_owned(), json!(self.eot_threshold));
        if let Some(eager) = self.eager_eot_threshold {
            thresholds.insert("eager_eot_threshold".to_owned(), json!(eager));
        }
        thresholds.insert("eot_timeout_ms".to_owned(), json!(self.eot_timeout_ms));
        json!({
            "type": "ConfigureSuccess",
            "thresholds": thresholds,
            "keyterms": self.keyterms,
            "language_hints": self.language_hints
        })
    }
}

fn string_array(values: &[Value]) -> Vec<String> {
    values
        .iter()
        .map(|value| {
            value
                .as_str()
                .expect("provider string arrays contain strings")
                .to_owned()
        })
        .collect()
}

fn main() -> Result<(), Box<dyn Error>> {
    let arguments = std::env::args().skip(1).collect::<Vec<_>>();
    let check = arguments.iter().any(|argument| argument == "--check");
    let json_output = arguments.iter().any(|argument| argument == "--json");
    let scenario: Scenario = serde_json::from_str(SCENARIO)?;
    let policy = SdkPolicy::from_yaml(POLICY)?;
    let mut session = SdkSession::new(policy, SdkSessionOptions::default())?;
    let mut sink = RecordingSink::default();
    let mut provider = ProviderState::default();
    let mut epoch = None;
    let mut records = Vec::with_capacity(scenario.steps.len());

    for (index, step) in scenario.steps.into_iter().enumerate() {
        let mut query = Vec::new();
        let mut outcome = None;
        let mut audio = None;

        match step.action.as_str() {
            "connect" => {
                let SdkConnectionPlan::RawFluxV2 {
                    epoch: planned_epoch,
                    query_pairs,
                    ..
                } = session.connection_plan()?
                else {
                    return Err("demo requires Raw Flux".into());
                };
                provider = ProviderState::from_query(&query_pairs)?;
                query = query_pairs
                    .into_iter()
                    .map(|pair| QueryPair {
                        name: pair.name,
                        value: pair.value,
                    })
                    .collect();
                epoch = Some(planned_epoch);
                outcome = Some(session.transport_opened(planned_epoch)?);
            }
            "provider_connected" => {
                outcome = Some(session.provider_message(
                    epoch.expect("connect step establishes epoch"),
                    r#"{"type":"Connected","request_id":"demo","sequence_id":0}"#,
                    &mut sink,
                )?);
            }
            "replace_context" => {
                outcome = Some(session.replace_context(
                    step.slot.as_deref().expect("context step declares slot"),
                    step.terms.clone(),
                    &mut sink,
                )?);
            }
            "application_event" => {
                outcome = Some(session.application_event(
                    step.event.as_deref().expect("event step declares event"),
                    &[],
                    &mut sink,
                )?);
            }
            "before_audio" => {
                audio = Some(match session.before_audio(&mut sink)? {
                    SdkAudioGate::Allowed { .. } => "allowed".to_owned(),
                    SdkAudioGate::Blocked { reason, .. } => format!("blocked:{reason}"),
                    SdkAudioGate::NeedsReconnect => "needs_reconnect".to_owned(),
                });
            }
            "acknowledge" => {
                let command = sink
                    .pending
                    .pop_front()
                    .ok_or("acknowledgement step has no pending provider command")?;
                let message = provider.acknowledge(&command);
                outcome = Some(session.provider_message(
                    epoch.expect("connect step establishes epoch"),
                    &serde_json::to_string(&message)?,
                    &mut sink,
                )?);
            }
            action => return Err(format!("unknown demo action {action:?}").into()),
        }

        let snapshot = outcome
            .as_ref()
            .map(|value| &value.snapshot)
            .cloned()
            .unwrap_or_else(|| session.snapshot());
        let commands = sink.take_emitted();
        assert_step(
            &step,
            outcome.as_ref(),
            audio.as_deref(),
            &snapshot,
            commands.len(),
        )?;
        records.push(Record {
            step: index + 1,
            action: step.action,
            note: step.note,
            status: snapshot.status,
            applied: snapshot.applied.as_ref().map(target_name),
            desired: target_name(&snapshot.desired),
            input: outcome.as_ref().map(|value| value.input.clone()),
            control: outcome.as_ref().map(|value| value.control.clone()),
            audio,
            query,
            commands,
        });
    }

    let actual = serde_json::to_value(Recording {
        scenario: scenario.name,
        records,
    })?;
    if check {
        let expected: Value = serde_json::from_str(RECORDING)?;
        if actual != expected {
            return Err("demo output differs from demos/account-recovery/recording.json".into());
        }
        println!("account recovery replay matches the committed recording");
    } else if json_output {
        println!("{}", serde_json::to_string_pretty(&actual)?);
    } else {
        print_summary(&actual);
    }
    Ok(())
}

fn print_summary(recording: &Value) {
    println!(
        "Listen Config replay: {}\n",
        recording["scenario"].as_str().unwrap_or("unnamed scenario")
    );
    let records = recording["records"]
        .as_array()
        .expect("recording contains records");
    for record in records {
        let applied = record["applied"].as_str().unwrap_or("none");
        println!(
            "{:>2}. {:<20} {:<26} applied={:<16} desired={}",
            record["step"].as_u64().unwrap_or_default(),
            record["action"].as_str().unwrap_or("unknown"),
            record["status"].as_str().unwrap_or("unknown"),
            applied,
            record["desired"].as_str().unwrap_or("unknown")
        );
        println!("    {}", record["note"].as_str().unwrap_or_default());
        if let Some(audio) = record.get("audio").and_then(Value::as_str) {
            println!("    audio: {audio}");
        }
        if let Some(query) = record.get("query").and_then(Value::as_array) {
            println!(
                "    handshake: {}",
                serde_json::to_string(query).expect("query serializes")
            );
        }
        if let Some(commands) = record.get("commands").and_then(Value::as_array) {
            for command in commands {
                println!(
                    "    wire -> {}",
                    serde_json::to_string(command).expect("command serializes")
                );
            }
        }
    }
}

fn assert_step(
    step: &Step,
    outcome: Option<&SdkOutcome>,
    audio: Option<&str>,
    snapshot: &listen_config_sdk_core::SdkSnapshot,
    command_count: usize,
) -> Result<(), Box<dyn Error>> {
    if snapshot.status != step.expect_status {
        return Err(format!(
            "{}: expected status {}, received {}",
            step.action, step.expect_status, snapshot.status
        )
        .into());
    }
    let applied = snapshot.applied.as_ref().map(target_name);
    if applied != step.expect_applied {
        return Err(format!(
            "{}: expected applied {:?}, received {:?}",
            step.action, step.expect_applied, applied
        )
        .into());
    }
    let desired = target_name(&snapshot.desired);
    if desired != step.expect_desired {
        return Err(format!(
            "{}: expected desired {}, received {}",
            step.action, step.expect_desired, desired
        )
        .into());
    }
    if let Some(expected) = &step.expect_control
        && outcome.map(|value| value.control.as_str()) != Some(expected.as_str())
    {
        return Err(format!("{}: expected control {expected}", step.action).into());
    }
    if let Some(expected) = step.expect_commands
        && command_count != expected
    {
        return Err(format!(
            "{}: expected {expected} commands, received {command_count}",
            step.action
        )
        .into());
    }
    if audio != step.expect_audio.as_deref() {
        return Err(format!(
            "{}: expected audio {:?}, received {:?}",
            step.action, step.expect_audio, audio
        )
        .into());
    }
    Ok(())
}

fn target_name(target: &Value) -> String {
    match target.get("kind").and_then(Value::as_str) {
        Some("phase") => target
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("unknown_phase")
            .to_owned(),
        Some(kind) => kind.to_owned(),
        None => "unknown".to_owned(),
    }
}
