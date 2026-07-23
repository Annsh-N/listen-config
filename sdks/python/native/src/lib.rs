#![forbid(unsafe_code)]

use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::Duration;

use listen_config_sdk_core::{
    SdkAttributeValue, SdkAudioGate, SdkControlCommand, SdkControlSink, SdkError,
    SdkEventAttribute, SdkPolicy, SdkRuntimeTerm, SdkSession, SdkSessionOptions, SdkSinkReadiness,
    SdkSpeaker, SdkSubmissionResult, SdkTransportFailureKind, SdkTurnSignal,
};
use pyo3::create_exception;
use pyo3::exceptions::{PyException, PyValueError};
use pyo3::prelude::*;
use serde::Deserialize;

create_exception!(_native, NativeError, PyException);

type AudioGateTuple = (String, Option<u64>, Option<String>, Option<u64>);

#[pyclass(name = "NativePolicy")]
struct NativePolicy {
    inner: SdkPolicy,
}

#[pymethods]
impl NativePolicy {
    #[staticmethod]
    fn from_yaml(source: &str) -> PyResult<Self> {
        Ok(Self {
            inner: SdkPolicy::from_yaml(source).map_err(py_error)?,
        })
    }

    #[staticmethod]
    fn from_json(source: &str) -> PyResult<Self> {
        Ok(Self {
            inner: SdkPolicy::from_json(source).map_err(py_error)?,
        })
    }

    fn report_json(&self) -> PyResult<String> {
        serde_json::to_string(&self.inner.report()).map_err(json_error)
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

#[pyclass(name = "NativeSession")]
struct NativeSession {
    inner: Mutex<SdkSession>,
    sink: Py<PyAny>,
}

#[pymethods]
impl NativeSession {
    #[new]
    #[pyo3(signature = (policy, sink, options_json=None))]
    fn new(policy: &NativePolicy, sink: Py<PyAny>, options_json: Option<&str>) -> PyResult<Self> {
        let options = options_json
            .map(serde_json::from_str::<OptionsInput>)
            .transpose()
            .map_err(json_error)?
            .unwrap_or_default()
            .into_sdk();
        Ok(Self {
            inner: Mutex::new(SdkSession::new(policy.inner.clone(), options).map_err(py_error)?),
            sink,
        })
    }

    fn connection_plan_json(&self) -> PyResult<String> {
        encode(self.lock()?.connection_plan().map_err(py_error)?)
    }

    fn transport_opened_json(&self, epoch: u64) -> PyResult<String> {
        encode(self.lock()?.transport_opened(epoch).map_err(py_error)?)
    }

    fn provider_message_json(&self, py: Python<'_>, epoch: u64, message: &str) -> PyResult<String> {
        self.with_sink(py, |session, sink| {
            session.provider_message(epoch, message, sink)
        })
    }

    #[pyo3(signature = (name, attributes_json="{}"))]
    fn application_event_json(
        &self,
        py: Python<'_>,
        name: &str,
        attributes_json: &str,
    ) -> PyResult<String> {
        let values: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(attributes_json).map_err(json_error)?;
        let mut attributes = Vec::with_capacity(values.len());
        for (name, value) in values {
            let value = match value {
                serde_json::Value::String(value) => SdkAttributeValue::String(value),
                serde_json::Value::Bool(value) => SdkAttributeValue::Boolean(value),
                serde_json::Value::Number(value) => {
                    SdkAttributeValue::Integer(value.as_i64().ok_or_else(|| {
                        PyValueError::new_err("event integers must fit signed 64-bit")
                    })?)
                }
                _ => {
                    return Err(PyValueError::new_err(
                        "event attributes must be strings, integers, or booleans",
                    ));
                }
            };
            attributes.push(SdkEventAttribute { name, value });
        }
        self.with_sink(py, |session, sink| {
            session.application_event(name, &attributes, sink)
        })
    }

    fn committed_transcript_json(
        &self,
        py: Python<'_>,
        speaker: &str,
        text: &str,
        detected_languages: Vec<String>,
    ) -> PyResult<String> {
        let speaker = match speaker {
            "user" => SdkSpeaker::User,
            "assistant" => SdkSpeaker::Assistant,
            _ => {
                return Err(PyValueError::new_err(
                    "speaker must be 'user' or 'assistant'",
                ));
            }
        };
        self.with_sink(py, |session, sink| {
            session.committed_transcript(speaker, text, &detected_languages, sink)
        })
    }

    fn turn_signal_json(&self, py: Python<'_>, signal: &str) -> PyResult<String> {
        let signal = match signal {
            "user_started" => SdkTurnSignal::UserStarted,
            "user_ended" => SdkTurnSignal::UserEnded,
            _ => {
                return Err(PyValueError::new_err(
                    "signal must be 'user_started' or 'user_ended'",
                ));
            }
        };
        self.with_sink(py, |session, sink| session.turn_signal(signal, sink))
    }

    fn language_observation_json(
        &self,
        py: Python<'_>,
        languages: Vec<String>,
    ) -> PyResult<String> {
        self.with_sink(py, |session, sink| {
            session.language_observation(&languages, sink)
        })
    }

    fn before_audio_json(&self, py: Python<'_>) -> PyResult<String> {
        let mut guard = self.lock()?;
        let mut sink = PythonSink {
            py,
            sink: self.sink.bind(py),
            error: None,
        };
        let result = guard.before_audio(&mut sink).map_err(py_error);
        if let Some(error) = sink.error {
            return Err(NativeError::new_err((
                "CONTROL_SINK_CALLBACK_ERROR",
                error.to_string(),
                "[]",
            )));
        }
        encode(result?)
    }

    fn before_audio(&self, py: Python<'_>) -> PyResult<AudioGateTuple> {
        let mut guard = self.lock()?;
        let mut sink = PythonSink {
            py,
            sink: self.sink.bind(py),
            error: None,
        };
        let result = guard.before_audio(&mut sink).map_err(py_error);
        if let Some(error) = sink.error {
            return Err(NativeError::new_err((
                "CONTROL_SINK_CALLBACK_ERROR",
                error.to_string(),
                "[]",
            )));
        }
        Ok(match result? {
            SdkAudioGate::Allowed { epoch } => ("allowed".to_owned(), Some(epoch), None, None),
            SdkAudioGate::Blocked {
                reason,
                deadline_in_ms,
            } => ("blocked".to_owned(), None, Some(reason), deadline_in_ms),
            SdkAudioGate::NeedsReconnect => ("needs_reconnect".to_owned(), None, None, None),
        })
    }

    fn handle_deadline_json(&self, py: Python<'_>) -> PyResult<String> {
        self.with_sink(py, |session, sink| session.handle_deadline(sink))
    }

    fn set_manual_phase_json(&self, py: Python<'_>, phase: &str) -> PyResult<String> {
        self.with_sink(py, |session, sink| session.set_manual_phase(phase, sink))
    }

    fn set_manual_baseline_json(&self, py: Python<'_>) -> PyResult<String> {
        self.with_sink(py, |session, sink| session.set_manual_baseline(sink))
    }

    fn clear_manual_override_json(&self, py: Python<'_>) -> PyResult<String> {
        self.with_sink(py, |session, sink| session.clear_manual_override(sink))
    }

    fn clear_group_json(&self, py: Python<'_>, group: &str) -> PyResult<String> {
        self.with_sink(py, |session, sink| session.clear_group(group, sink))
    }

    fn replace_context_json(
        &self,
        py: Python<'_>,
        slot: &str,
        terms_json: &str,
    ) -> PyResult<String> {
        let terms = serde_json::from_str::<Vec<SdkRuntimeTerm>>(terms_json).map_err(json_error)?;
        self.with_sink(py, |session, sink| {
            session.replace_context(slot, terms, sink)
        })
    }

    fn clear_context_json(&self, py: Python<'_>, slot: &str) -> PyResult<String> {
        self.with_sink(py, |session, sink| session.clear_context(slot, sink))
    }

    fn reset_language_lock_json(&self, py: Python<'_>) -> PyResult<String> {
        self.with_sink(py, |session, sink| session.reset_language_lock(sink))
    }

    fn retry_rejected_selection_json(&self, py: Python<'_>) -> PyResult<String> {
        self.with_sink(py, |session, sink| session.retry_rejected_selection(sink))
    }

    #[pyo3(signature = (epoch, kind, message=None))]
    fn transport_lost_json(
        &self,
        py: Python<'_>,
        epoch: u64,
        kind: &str,
        message: Option<String>,
    ) -> PyResult<String> {
        let kind = failure_kind(kind)?;
        self.with_sink(py, |session, sink| {
            session.transport_lost(epoch, kind, message, sink)
        })
    }

    fn restart_connection(&self) -> PyResult<u64> {
        self.lock()?.restart_connection().map_err(py_error)
    }

    fn snapshot_json(&self) -> PyResult<String> {
        encode(self.lock()?.snapshot())
    }

    fn explain_last_decision_json(&self) -> PyResult<String> {
        encode(self.lock()?.explain_last_decision())
    }
}

impl NativeSession {
    fn lock(&self) -> PyResult<MutexGuard<'_, SdkSession>> {
        match self.inner.try_lock() {
            Ok(guard) => Ok(guard),
            Err(TryLockError::WouldBlock) => Err(NativeError::new_err((
                "CONCURRENT_SESSION_CALL",
                "session calls must be serialized",
                "[]",
            ))),
            Err(TryLockError::Poisoned(_)) => Err(NativeError::new_err((
                "SESSION_POISONED",
                "session is unavailable after an unexpected native failure",
                "[]",
            ))),
        }
    }

    fn with_sink<T: serde::Serialize>(
        &self,
        py: Python<'_>,
        call: impl FnOnce(&mut SdkSession, &mut PythonSink<'_>) -> Result<T, SdkError>,
    ) -> PyResult<String> {
        let mut guard = self.lock()?;
        let mut sink = PythonSink {
            py,
            sink: self.sink.bind(py),
            error: None,
        };
        let result = call(&mut guard, &mut sink).map_err(py_error);
        if let Some(error) = sink.error {
            return Err(error);
        }
        encode(result?)
    }
}

struct PythonSink<'py> {
    py: Python<'py>,
    sink: &'py Bound<'py, PyAny>,
    error: Option<PyErr>,
}

impl SdkControlSink for PythonSink<'_> {
    fn readiness(&mut self) -> SdkSinkReadiness {
        match self
            .sink
            .call_method0("readiness")
            .and_then(|value| value.extract::<String>())
        {
            Ok(value) if value == "ready" => SdkSinkReadiness::Ready,
            Ok(_) => SdkSinkReadiness::Backpressured,
            Err(error) => {
                self.error = Some(error);
                SdkSinkReadiness::Backpressured
            }
        }
    }

    fn submit(&mut self, command: SdkControlCommand) -> SdkSubmissionResult {
        let Ok(command) = serde_json::to_string(&command) else {
            return SdkSubmissionResult::PossiblySent;
        };
        match self
            .sink
            .call_method1("submit_json", (command,))
            .and_then(|value| value.extract::<String>())
        {
            Ok(value) if value == "accepted" => SdkSubmissionResult::Accepted,
            Ok(value) if value == "definitely_not_sent" => SdkSubmissionResult::DefinitelyNotSent,
            Ok(_) => SdkSubmissionResult::PossiblySent,
            Err(error) => {
                self.error = Some(error);
                let _ = self.py.check_signals();
                SdkSubmissionResult::PossiblySent
            }
        }
    }
}

fn failure_kind(value: &str) -> PyResult<SdkTransportFailureKind> {
    match value {
        "disconnected" => Ok(SdkTransportFailureKind::Disconnected),
        "write_failed" => Ok(SdkTransportFailureKind::WriteFailed),
        "backpressure_timeout" => Ok(SdkTransportFailureKind::BackpressureTimeout),
        "protocol_error" => Ok(SdkTransportFailureKind::ProtocolError),
        _ => Err(PyValueError::new_err("unknown transport failure kind")),
    }
}

fn encode(value: impl serde::Serialize) -> PyResult<String> {
    serde_json::to_string(&value).map_err(json_error)
}

fn py_error(error: SdkError) -> PyErr {
    let diagnostics =
        serde_json::to_string(error.diagnostics()).unwrap_or_else(|_| "[]".to_owned());
    NativeError::new_err((error.code(), error.to_string(), diagnostics))
}

fn json_error(error: impl std::fmt::Display) -> PyErr {
    PyValueError::new_err(error.to_string())
}

#[pymodule]
fn _native(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add("NativeError", module.py().get_type::<NativeError>())?;
    module.add_class::<NativePolicy>()?;
    module.add_class::<NativeSession>()?;
    Ok(())
}
