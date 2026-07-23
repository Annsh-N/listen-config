"""Python API for the native Listen Config runtime."""

from __future__ import annotations

import json
from dataclasses import dataclass
from enum import Enum
from typing import Any, Callable, Literal, Mapping, Protocol, Sequence

from . import _native


class SubmissionResult(str, Enum):
    ACCEPTED = "accepted"
    DEFINITELY_NOT_SENT = "definitely_not_sent"
    POSSIBLY_SENT = "possibly_sent"


class SinkReadiness(str, Enum):
    READY = "ready"
    BACKPRESSURED = "backpressured"


class ControlSink(Protocol):
    def readiness(self) -> SinkReadiness | str: ...
    def submit(self, command: "ControlCommand") -> SubmissionResult | str: ...


@dataclass(frozen=True)
class ControlCommand:
    kind: str
    transition_id: int
    epoch: int
    target: Mapping[str, Any] | None
    json: str
    payload: Mapping[str, Any]


@dataclass(frozen=True)
class SessionOptions:
    acknowledgement_timeout_ms: int = 5_000
    control_submission_budget_ms: int = 100
    max_inbound_text_bytes: int = 1_048_576
    max_transcript_bytes: int = 65_536
    max_control_json_bytes: int = 65_536
    max_raw_query_bytes: int = 8_192
    max_runtime_term_bytes: int = 256


@dataclass(frozen=True)
class RuntimeTerm:
    value: str
    priority: int | None = None


@dataclass(frozen=True)
class QueryPair:
    name: str
    value: str


@dataclass(frozen=True)
class ConnectionPlan:
    kind: Literal["raw_flux_v2", "voice_agent"]
    epoch: int
    transition_id: int | None = None
    query_pairs: tuple[QueryPair, ...] = ()
    listen_config_query_bytes: int = 0


@dataclass(frozen=True)
class Target:
    kind: str
    id: str | None = None
    handle: int | None = None
    slot: int | None = None
    generation: int | None = None


@dataclass(frozen=True)
class Deadline:
    kind: str
    delay_ms: int
    transition_id: int | None


@dataclass(frozen=True)
class Snapshot:
    provider: str
    transport: str
    epoch: int
    status: str
    applied: Target | None
    desired: Target
    pending_transition_id: int | None
    reconnect_reason: str | None
    suppressed_groups: int
    manual_selection_suppressed: bool


@dataclass(frozen=True)
class Outcome:
    input: str
    control: str
    decision: str | None
    provider: str | None
    deadline: Deadline | None
    snapshot: Snapshot


@dataclass(frozen=True)
class AudioGate:
    status: Literal["allowed", "blocked", "needs_reconnect"]
    epoch: int | None = None
    reason: str | None = None
    deadline_in_ms: int | None = None


class ListenConfigError(Exception):
    def __init__(self, code: str, message: str, diagnostics: Sequence[Mapping[str, Any]] = ()) -> None:
        super().__init__(message)
        self.code = code
        self.diagnostics = tuple(diagnostics)


class PolicyParseError(ListenConfigError): pass
class PolicyCompilationError(ListenConfigError): pass
class SessionStateError(ListenConfigError): pass
class ControlSubmissionError(ListenConfigError): pass
class ProviderMessageError(ListenConfigError): pass
class LimitExceededError(ListenConfigError): pass
class ReentrantCallError(ListenConfigError): pass


class _ControlSinkCallbackError(Exception): pass


def _translate(error: Exception) -> ListenConfigError:
    if isinstance(error, _ControlSinkCallbackError):
        return ControlSubmissionError("CONTROL_SINK_CALLBACK_ERROR", str(error.__cause__ or error))
    if not isinstance(error, _native.NativeError):
        return ListenConfigError("NATIVE_ERROR", str(error))
    code, message, diagnostics_json = error.args
    cls: type[ListenConfigError]
    if code == "POLICY_PARSE_ERROR": cls = PolicyParseError
    elif code == "POLICY_COMPILATION_ERROR": cls = PolicyCompilationError
    elif code == "PROVIDER_PARSE_ERROR": cls = ProviderMessageError
    elif "LIMIT" in code or "TOO_LARGE" in code: cls = LimitExceededError
    elif code in {"REENTRANT_SESSION_CALL", "CONCURRENT_SESSION_CALL"}: cls = ReentrantCallError
    elif code in {"WIRE_ENCODE_ERROR", "AMBIGUOUS_SUBMISSION"} or code.startswith("CONTROL_SINK"): cls = ControlSubmissionError
    else: cls = SessionStateError
    return cls(code, message, json.loads(diagnostics_json))


_ID_KEYS = {"epoch", "transition_id", "pending_transition_id"}
def _loads(value: str) -> Any:
    def convert(item: dict[str, Any]) -> dict[str, Any]:
        for key in _ID_KEYS:
            if isinstance(item.get(key), str): item[key] = int(item[key])
        return item
    return json.loads(value, object_hook=convert)


def _target(value: Mapping[str, Any] | None) -> Target | None:
    return None if value is None else Target(**value)


def _snapshot(value: Mapping[str, Any]) -> Snapshot:
    return Snapshot(
        provider=value["provider"], transport=value["transport"], epoch=value["epoch"],
        status=value["status"], applied=_target(value["applied"]), desired=_target(value["desired"]),
        pending_transition_id=value["pending_transition_id"], reconnect_reason=value["reconnect_reason"],
        suppressed_groups=value["suppressed_groups"], manual_selection_suppressed=value["manual_selection_suppressed"],
    )


def _outcome(value: Mapping[str, Any]) -> Outcome:
    deadline = Deadline(**value["deadline"]) if value["deadline"] is not None else None
    return Outcome(value["input"], value["control"], value["decision"], value["provider"], deadline, _snapshot(value["snapshot"]))


class Policy:
    def __init__(self, native: _native.NativePolicy) -> None:
        self._native = native

    @classmethod
    def from_yaml(cls, source: str) -> "Policy":
        try: return cls(_native.NativePolicy.from_yaml(source))
        except Exception as error: raise _translate(error) from None

    @classmethod
    def from_json(cls, source: str) -> "Policy":
        try: return cls(_native.NativePolicy.from_json(source))
        except Exception as error: raise _translate(error) from None

    @classmethod
    def from_dict(cls, value: Mapping[str, Any]) -> "Policy":
        return cls.from_json(json.dumps(value, separators=(",", ":")))

    @property
    def report(self) -> Mapping[str, Any]:
        return _loads(self._native.report_json())


class _SinkBridge:
    def __init__(self, sink: ControlSink) -> None:
        self._sink = sink
    def readiness(self) -> str:
        try: return str_value(self._sink.readiness())
        except Exception as error: raise _ControlSinkCallbackError() from error
    def submit_json(self, value: str) -> str:
        command = ControlCommand(**_loads(value))
        try: return str_value(self._sink.submit(command))
        except Exception as error: raise _ControlSinkCallbackError() from error


def str_value(value: str | Enum) -> str:
    return str(value.value if isinstance(value, Enum) else value)


class Session:
    def __init__(self, policy: Policy, control_sink: ControlSink, options: SessionOptions | None = None) -> None:
        self._bridge = _SinkBridge(control_sink)
        config = (options or SessionOptions()).__dict__
        try: self._native = _native.NativeSession(policy._native, self._bridge, json.dumps(config))
        except Exception as error: raise _translate(error) from None

    def _call(self, method: str, *args: Any) -> Mapping[str, Any]:
        try: return _loads(getattr(self._native, method)(*args))
        except Exception as error: raise _translate(error) from None

    def connection_plan(self) -> ConnectionPlan:
        value = self._call("connection_plan_json")
        return ConnectionPlan(kind=value["kind"], epoch=value["epoch"], transition_id=value.get("transition_id"), query_pairs=tuple(QueryPair(**pair) for pair in value.get("query_pairs", ())), listen_config_query_bytes=value.get("listen_config_query_bytes", 0))
    def transport_opened(self, epoch: int) -> Outcome: return _outcome(self._call("transport_opened_json", epoch))
    def provider_message(self, epoch: int, message: str) -> Outcome: return _outcome(self._call("provider_message_json", epoch, message))
    def application_event(self, name: str, attributes: Mapping[str, str | int | bool] | None = None) -> Outcome: return _outcome(self._call("application_event_json", name, json.dumps(attributes or {})))
    def committed_transcript(self, speaker: Literal["user", "assistant"], text: str, detected_languages: Sequence[str] = ()) -> Outcome: return _outcome(self._call("committed_transcript_json", speaker, text, list(detected_languages)))
    def turn_signal(self, signal: Literal["user_started", "user_ended"]) -> Outcome: return _outcome(self._call("turn_signal_json", signal))
    def language_observation(self, languages: Sequence[str]) -> Outcome: return _outcome(self._call("language_observation_json", list(languages)))
    def before_audio(self) -> AudioGate:
        try:
            status, epoch, reason, deadline_in_ms = self._native.before_audio()
            return AudioGate(status, epoch, reason, deadline_in_ms)
        except Exception as error: raise _translate(error) from None
    def handle_deadline(self) -> Outcome: return _outcome(self._call("handle_deadline_json"))
    def set_manual_phase(self, phase: str) -> Outcome: return _outcome(self._call("set_manual_phase_json", phase))
    def set_manual_baseline(self) -> Outcome: return _outcome(self._call("set_manual_baseline_json"))
    def clear_manual_override(self) -> Outcome: return _outcome(self._call("clear_manual_override_json"))
    def clear_group(self, group: str) -> Outcome: return _outcome(self._call("clear_group_json", group))
    def replace_context(self, slot: str, terms: Sequence[RuntimeTerm]) -> Outcome: return _outcome(self._call("replace_context_json", slot, json.dumps([term.__dict__ for term in terms])))
    def clear_context(self, slot: str) -> Outcome: return _outcome(self._call("clear_context_json", slot))
    def reset_language_lock(self) -> Outcome: return _outcome(self._call("reset_language_lock_json"))
    def retry_rejected_selection(self) -> Outcome: return _outcome(self._call("retry_rejected_selection_json"))
    def transport_lost(self, epoch: int, kind: str, message: str | None = None) -> Outcome: return _outcome(self._call("transport_lost_json", epoch, kind, message))
    def restart_connection(self) -> int:
        try: return self._native.restart_connection()
        except Exception as error: raise _translate(error) from None
    def snapshot(self) -> Snapshot: return _snapshot(self._call("snapshot_json"))
    def explain_last_decision(self) -> Mapping[str, Any]: return self._call("explain_last_decision_json")


def control_sink(try_enqueue: Callable[[ControlCommand], bool | None], ready: Callable[[], bool] = lambda: True) -> ControlSink:
    class QueueSink:
        def readiness(self) -> str: return "ready" if ready() else "backpressured"
        def submit(self, command: ControlCommand) -> str: return "accepted" if try_enqueue(command) is not False else "definitely_not_sent"
    return QueueSink()


__all__ = ["AudioGate", "ListenConfigError", "ConnectionPlan", "ControlCommand", "ControlSink", "Deadline", "Outcome", "Policy", "RuntimeTerm", "Session", "SessionOptions", "SinkReadiness", "Snapshot", "SubmissionResult", "Target", "control_sink"]
