#![deny(unsafe_code)]

use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::Duration;

use listen_config_sdk_core::{
    SdkAttributeValue, SdkControlCommand, SdkControlSink, SdkError, SdkEventAttribute, SdkPolicy,
    SdkRuntimeTerm, SdkSession, SdkSessionOptions, SdkSinkReadiness, SdkSpeaker,
    SdkSubmissionResult, SdkTransportFailureKind, SdkTurnSignal,
};
use napi::bindgen_prelude::{BigInt, Function};
use napi::{Error, Result, Status};
use napi_derive::napi;
use serde::Deserialize;

#[napi]
pub struct NativePolicy {
    inner: SdkPolicy,
}

#[napi]
impl NativePolicy {
    #[napi(factory)]
    pub fn from_yaml(source: String) -> Result<Self> {
        Ok(Self {
            inner: SdkPolicy::from_yaml(&source).map_err(js_error)?,
        })
    }

    #[napi(factory)]
    pub fn from_json(source: String) -> Result<Self> {
        Ok(Self {
            inner: SdkPolicy::from_json(&source).map_err(js_error)?,
        })
    }

    #[napi]
    pub fn report_json(&self) -> Result<String> {
        encode(self.inner.report())
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct OptionsInput {
    acknowledgement_timeout_ms: Option<u64>,
    control_submission_budget_ms: Option<u64>,
    max_inbound_text_bytes: Option<usize>,
    max_transcript_bytes: Option<usize>,
    max_control_json_bytes: Option<usize>,
    max_raw_query_bytes: Option<usize>,
    max_runtime_term_bytes: Option<usize>,
}

impl OptionsInput {
    fn into_sdk(self) -> SdkSessionOptions {
        let mut options = SdkSessionOptions::default();
        if let Some(value) = self.acknowledgement_timeout_ms {
            options.acknowledgement_timeout = Duration::from_millis(value);
        }
        if let Some(value) = self.control_submission_budget_ms {
            options.control_submission_budget = Duration::from_millis(value);
        }
        if let Some(value) = self.max_inbound_text_bytes {
            options.max_inbound_text_bytes = value;
        }
        if let Some(value) = self.max_transcript_bytes {
            options.max_transcript_bytes = value;
        }
        if let Some(value) = self.max_control_json_bytes {
            options.max_control_json_bytes = value;
        }
        if let Some(value) = self.max_raw_query_bytes {
            options.max_raw_query_bytes = value;
        }
        if let Some(value) = self.max_runtime_term_bytes {
            options.max_runtime_term_bytes = value;
        }
        options
    }
}

#[napi]
pub struct NativeSession {
    inner: Mutex<SdkSession>,
}

#[napi]
impl NativeSession {
    #[napi(constructor)]
    pub fn new(policy: &NativePolicy, options_json: Option<String>) -> Result<Self> {
        let options = options_json
            .map(|value| serde_json::from_str::<OptionsInput>(&value))
            .transpose()
            .map_err(json_error)?
            .unwrap_or_default()
            .into_sdk();
        Ok(Self {
            inner: Mutex::new(SdkSession::new(policy.inner.clone(), options).map_err(js_error)?),
        })
    }

    #[napi]
    pub fn connection_plan_json(&self) -> Result<String> {
        encode(self.lock()?.connection_plan().map_err(js_error)?)
    }

    #[napi]
    pub fn transport_opened_json(&self, epoch: BigInt) -> Result<String> {
        encode(
            self.lock()?
                .transport_opened(epoch_u64(epoch)?)
                .map_err(js_error)?,
        )
    }

    #[napi]
    pub fn provider_message_json(
        &self,
        epoch: BigInt,
        message: String,
        ready: bool,
        submit: Function<'_, String, String>,
    ) -> Result<String> {
        let epoch = epoch_u64(epoch)?;
        self.with_sink(ready, submit, |session, sink| {
            session.provider_message(epoch, &message, sink)
        })
    }

    #[napi]
    pub fn application_event_json(
        &self,
        name: String,
        attributes_json: String,
        ready: bool,
        submit: Function<'_, String, String>,
    ) -> Result<String> {
        let values: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&attributes_json).map_err(json_error)?;
        let mut attributes = Vec::with_capacity(values.len());
        for (name, value) in values {
            let value = match value {
                serde_json::Value::String(value) => SdkAttributeValue::String(value),
                serde_json::Value::Bool(value) => SdkAttributeValue::Boolean(value),
                serde_json::Value::Number(value) => {
                    SdkAttributeValue::Integer(value.as_i64().ok_or_else(|| {
                        Error::new(Status::InvalidArg, "event integers must fit signed 64-bit")
                    })?)
                }
                _ => {
                    return Err(Error::new(
                        Status::InvalidArg,
                        "event attributes must be strings, integers, or booleans",
                    ));
                }
            };
            attributes.push(SdkEventAttribute { name, value });
        }
        self.with_sink(ready, submit, |session, sink| {
            session.application_event(&name, &attributes, sink)
        })
    }

    #[napi]
    pub fn committed_transcript_json(
        &self,
        speaker: String,
        text: String,
        detected_languages: Vec<String>,
        ready: bool,
        submit: Function<'_, String, String>,
    ) -> Result<String> {
        let speaker = match speaker.as_str() {
            "user" => SdkSpeaker::User,
            "assistant" => SdkSpeaker::Assistant,
            _ => {
                return Err(Error::new(
                    Status::InvalidArg,
                    "speaker must be user or assistant",
                ));
            }
        };
        self.with_sink(ready, submit, |session, sink| {
            session.committed_transcript(speaker, &text, &detected_languages, sink)
        })
    }

    #[napi]
    pub fn turn_signal_json(
        &self,
        signal: String,
        ready: bool,
        submit: Function<'_, String, String>,
    ) -> Result<String> {
        let signal = match signal.as_str() {
            "user_started" => SdkTurnSignal::UserStarted,
            "user_ended" => SdkTurnSignal::UserEnded,
            _ => return Err(Error::new(Status::InvalidArg, "unknown turn signal")),
        };
        self.with_sink(ready, submit, |session, sink| {
            session.turn_signal(signal, sink)
        })
    }

    #[napi]
    pub fn language_observation_json(
        &self,
        languages: Vec<String>,
        ready: bool,
        submit: Function<'_, String, String>,
    ) -> Result<String> {
        self.with_sink(ready, submit, |session, sink| {
            session.language_observation(&languages, sink)
        })
    }

    #[napi]
    pub fn before_audio_json(
        &self,
        ready: bool,
        submit: Function<'_, String, String>,
    ) -> Result<String> {
        self.with_sink(ready, submit, |session, sink| session.before_audio(sink))
    }

    #[napi]
    pub fn handle_deadline_json(
        &self,
        ready: bool,
        submit: Function<'_, String, String>,
    ) -> Result<String> {
        self.with_sink(ready, submit, |session, sink| session.handle_deadline(sink))
    }

    #[napi]
    pub fn set_manual_phase_json(
        &self,
        phase: String,
        ready: bool,
        submit: Function<'_, String, String>,
    ) -> Result<String> {
        self.with_sink(ready, submit, |session, sink| {
            session.set_manual_phase(&phase, sink)
        })
    }

    #[napi]
    pub fn set_manual_baseline_json(
        &self,
        ready: bool,
        submit: Function<'_, String, String>,
    ) -> Result<String> {
        self.with_sink(ready, submit, |session, sink| {
            session.set_manual_baseline(sink)
        })
    }

    #[napi]
    pub fn clear_manual_override_json(
        &self,
        ready: bool,
        submit: Function<'_, String, String>,
    ) -> Result<String> {
        self.with_sink(ready, submit, |session, sink| {
            session.clear_manual_override(sink)
        })
    }

    #[napi]
    pub fn clear_group_json(
        &self,
        group: String,
        ready: bool,
        submit: Function<'_, String, String>,
    ) -> Result<String> {
        self.with_sink(ready, submit, |session, sink| {
            session.clear_group(&group, sink)
        })
    }

    #[napi]
    pub fn replace_context_json(
        &self,
        slot: String,
        terms_json: String,
        ready: bool,
        submit: Function<'_, String, String>,
    ) -> Result<String> {
        let terms = serde_json::from_str::<Vec<SdkRuntimeTerm>>(&terms_json).map_err(json_error)?;
        self.with_sink(ready, submit, |session, sink| {
            session.replace_context(&slot, terms, sink)
        })
    }

    #[napi]
    pub fn clear_context_json(
        &self,
        slot: String,
        ready: bool,
        submit: Function<'_, String, String>,
    ) -> Result<String> {
        self.with_sink(ready, submit, |session, sink| {
            session.clear_context(&slot, sink)
        })
    }

    #[napi]
    pub fn reset_language_lock_json(
        &self,
        ready: bool,
        submit: Function<'_, String, String>,
    ) -> Result<String> {
        self.with_sink(ready, submit, |session, sink| {
            session.reset_language_lock(sink)
        })
    }

    #[napi]
    pub fn retry_rejected_selection_json(
        &self,
        ready: bool,
        submit: Function<'_, String, String>,
    ) -> Result<String> {
        self.with_sink(ready, submit, |session, sink| {
            session.retry_rejected_selection(sink)
        })
    }

    #[napi]
    pub fn transport_lost_json(
        &self,
        epoch: BigInt,
        kind: String,
        message: Option<String>,
        ready: bool,
        submit: Function<'_, String, String>,
    ) -> Result<String> {
        let epoch = epoch_u64(epoch)?;
        let kind = failure_kind(&kind)?;
        self.with_sink(ready, submit, |session, sink| {
            session.transport_lost(epoch, kind, message, sink)
        })
    }

    #[napi]
    pub fn restart_connection(&self) -> Result<BigInt> {
        let epoch = self.lock()?.restart_connection().map_err(js_error)?;
        Ok(BigInt {
            sign_bit: false,
            words: vec![epoch],
        })
    }

    #[napi]
    pub fn snapshot_json(&self) -> Result<String> {
        encode(self.lock()?.snapshot())
    }

    #[napi]
    pub fn explain_last_decision_json(&self) -> Result<String> {
        encode(self.lock()?.explain_last_decision())
    }
}

impl NativeSession {
    fn lock(&self) -> Result<MutexGuard<'_, SdkSession>> {
        match self.inner.try_lock() {
            Ok(guard) => Ok(guard),
            Err(TryLockError::WouldBlock) => Err(coded_error(
                "CONCURRENT_SESSION_CALL",
                "session calls must be serialized",
                "[]",
            )),
            Err(TryLockError::Poisoned(_)) => Err(coded_error(
                "SESSION_POISONED",
                "session is unavailable after an unexpected native failure",
                "[]",
            )),
        }
    }

    fn with_sink<T: serde::Serialize>(
        &self,
        ready: bool,
        submit: Function<'_, String, String>,
        call: impl FnOnce(
            &mut SdkSession,
            &mut JavaScriptSink<'_, '_>,
        ) -> std::result::Result<T, SdkError>,
    ) -> Result<String> {
        let mut guard = self.lock()?;
        let mut sink = JavaScriptSink {
            ready,
            submit: &submit,
            error: None,
        };
        let result = call(&mut guard, &mut sink).map_err(js_error);
        if let Some(error) = sink.error {
            return Err(coded_error(
                "CONTROL_SINK_CALLBACK_ERROR",
                &error.to_string(),
                "[]",
            ));
        }
        encode(result?)
    }
}

struct JavaScriptSink<'function, 'scope> {
    ready: bool,
    submit: &'function Function<'scope, String, String>,
    error: Option<Error>,
}

impl SdkControlSink for JavaScriptSink<'_, '_> {
    fn readiness(&mut self) -> SdkSinkReadiness {
        if self.ready {
            SdkSinkReadiness::Ready
        } else {
            SdkSinkReadiness::Backpressured
        }
    }

    fn submit(&mut self, command: SdkControlCommand) -> SdkSubmissionResult {
        let command = match serde_json::to_string(&command) {
            Ok(command) => command,
            Err(error) => {
                self.error = Some(json_error(error));
                return SdkSubmissionResult::PossiblySent;
            }
        };
        match self.submit.call(command) {
            Ok(value) if value == "accepted" => SdkSubmissionResult::Accepted,
            Ok(value) if value == "definitely_not_sent" => SdkSubmissionResult::DefinitelyNotSent,
            Ok(_) => SdkSubmissionResult::PossiblySent,
            Err(error) => {
                self.error = Some(error);
                SdkSubmissionResult::PossiblySent
            }
        }
    }
}

fn failure_kind(value: &str) -> Result<SdkTransportFailureKind> {
    match value {
        "disconnected" => Ok(SdkTransportFailureKind::Disconnected),
        "write_failed" => Ok(SdkTransportFailureKind::WriteFailed),
        "backpressure_timeout" => Ok(SdkTransportFailureKind::BackpressureTimeout),
        "protocol_error" => Ok(SdkTransportFailureKind::ProtocolError),
        _ => Err(Error::new(
            Status::InvalidArg,
            "unknown transport failure kind",
        )),
    }
}

fn epoch_u64(value: BigInt) -> Result<u64> {
    let (negative, value, lossless) = value.get_u64();
    if negative || !lossless {
        return Err(Error::new(
            Status::InvalidArg,
            "epoch must be an unsigned 64-bit bigint",
        ));
    }
    Ok(value)
}

fn encode(value: impl serde::Serialize) -> Result<String> {
    serde_json::to_string(&value).map_err(json_error)
}

fn js_error(error: SdkError) -> Error {
    let diagnostics =
        serde_json::to_string(error.diagnostics()).unwrap_or_else(|_| "[]".to_owned());
    coded_error(error.code(), &error.to_string(), &diagnostics)
}

fn coded_error(code: &str, message: &str, diagnostics: &str) -> Error {
    Error::new(Status::GenericFailure, serde_json::json!({ "code": code, "message": message, "diagnostics": serde_json::from_str::<serde_json::Value>(diagnostics).unwrap_or_default() }).to_string())
}

fn json_error(error: impl std::fmt::Display) -> Error {
    Error::new(Status::InvalidArg, error.to_string())
}

#[napi]
pub fn native_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
