import json
from pathlib import Path

import pytest

from listen_config import (
    ControlCommand,
    ControlSubmissionError,
    Policy,
    PolicyCompilationError,
    Session,
    control_sink,
)


POLICY = """
schema_version: listen-config/v1
session:
  provider: raw_flux_v2
  model: flux-general-en
  baseline: {}
"""


def test_raw_flux_startup() -> None:
    commands = []
    session = Session(Policy.from_yaml(POLICY), control_sink(lambda command: commands.append(command) is None))
    plan = session.connection_plan()
    assert plan.kind == "raw_flux_v2"
    opened = session.transport_opened(plan.epoch)
    assert opened.snapshot.status == "awaiting_acknowledgement"


def test_shared_lifecycle_fixture_produces_owned_control() -> None:
    fixture = json.loads((Path(__file__).parents[3] / "sdk-fixtures/raw-flux-lifecycle.json").read_text())
    commands: list[ControlCommand] = []
    session = Session(Policy.from_yaml(fixture["policy_yaml"]), control_sink(commands.append))
    plan = session.connection_plan()
    session.transport_opened(plan.epoch)
    acknowledged = session.provider_message(plan.epoch, fixture["connected"])
    assert acknowledged.provider == "acknowledged"
    selected = session.application_event("asked_code")
    assert selected.snapshot.desired.kind == fixture["expected_desired_kind"]
    assert len(commands) == 1
    assert commands[0].payload["type"] == fixture["expected_control_type"]
    assert isinstance(commands[0].transition_id, int)
    assert session.before_audio().status == "allowed"


def test_ambiguous_submission_requires_reconnect() -> None:
    class AmbiguousSink:
        def readiness(self) -> str: return "ready"
        def submit(self, command: ControlCommand) -> str: return "possibly_sent"

    fixture = json.loads((Path(__file__).parents[3] / "sdk-fixtures/raw-flux-lifecycle.json").read_text())
    session = Session(Policy.from_yaml(fixture["policy_yaml"]), AmbiguousSink())
    plan = session.connection_plan()
    session.transport_opened(plan.epoch)
    session.provider_message(plan.epoch, fixture["connected"])
    outcome = session.application_event("asked_code")
    assert outcome.snapshot.status == "needs_reconnect"
    assert session.before_audio().status == "needs_reconnect"


def test_transcript_and_language_are_processed_atomically() -> None:
    policy = (Path(__file__).parents[3] / "examples/automation.yaml").read_text()
    session = Session(Policy.from_yaml(policy), control_sink(lambda _: True))
    session.committed_transcript("user", "necesito ayuda", ["es"])
    assert session.explain_last_decision()["language_lock"] == "es"


def test_callback_exception_is_ambiguous_and_structured() -> None:
    class FailingSink:
        def readiness(self) -> str: return "ready"
        def submit(self, command: ControlCommand) -> str: raise RuntimeError("writer failed")

    fixture = json.loads((Path(__file__).parents[3] / "sdk-fixtures/raw-flux-lifecycle.json").read_text())
    session = Session(Policy.from_yaml(fixture["policy_yaml"]), FailingSink())
    plan = session.connection_plan()
    session.transport_opened(plan.epoch)
    session.provider_message(plan.epoch, fixture["connected"])
    with pytest.raises(ControlSubmissionError) as raised:
        session.application_event("asked_code")
    assert raised.value.code == "CONTROL_SINK_CALLBACK_ERROR"
    assert session.snapshot().status == "needs_reconnect"


def test_policy_errors_are_typed() -> None:
    with pytest.raises(PolicyCompilationError):
        Policy.from_yaml("schema_version: listen-config/v1\nsession:\n  provider: raw_flux_v2\n  model: flux-general-en\n  baseline:\n    languages: { mode: expected, hints: [es] }")
