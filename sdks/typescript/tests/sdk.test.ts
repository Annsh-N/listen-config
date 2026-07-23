import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, test } from "vitest";
import { ControlSubmissionError, type ControlCommand, Policy, PolicyCompilationError, Session, controlSink } from "../src/index.js";

const policy = `schema_version: listen-config/v1
session:
  provider: raw_flux_v2
  model: flux-general-en
  baseline: {}
`;

describe("Listen Config SDK", () => {
  test("creates a Raw Flux plan", () => {
    const session = new Session(Policy.fromYaml(policy), controlSink(() => true));
    expect(session.connectionPlan().kind).toBe("raw_flux_v2");
  });

  test("matches the shared lifecycle fixture", () => {
    const path = fileURLToPath(new URL("../../../sdk-fixtures/raw-flux-lifecycle.json", import.meta.url));
    const fixture = JSON.parse(readFileSync(path, "utf8")) as { policy_yaml: string; connected: string; expected_control_type: string; expected_desired_kind: string };
    const commands: ControlCommand[] = [];
    const session = new Session(Policy.fromYaml(fixture.policy_yaml), controlSink(command => { commands.push(command); return true; }));
    const plan = session.connectionPlan();
    session.transportOpened(plan.epoch);
    expect(session.providerMessage(plan.epoch, fixture.connected).provider).toBe("acknowledged");
    const selected = session.applicationEvent("asked_code");
    expect((selected.snapshot.desired as {kind: string}).kind).toBe(fixture.expected_desired_kind);
    expect(commands).toHaveLength(1);
    expect(commands[0]?.payload.type).toBe(fixture.expected_control_type);
    expect(typeof commands[0]?.transition_id).toBe("bigint");
    expect(session.beforeAudio().status).toBe("allowed");
  });

  test("processes transcript and language as one batch", () => {
    const path = fileURLToPath(new URL("../../../examples/automation.yaml", import.meta.url));
    const session = new Session(Policy.fromYaml(readFileSync(path, "utf8")), controlSink(() => true));
    session.committedTranscript("user", "necesito ayuda", ["es"]);
    expect(session.explainLastDecision().language_lock).toBe("es");
  });

  test("marks callback exceptions as ambiguous", () => {
    const path = fileURLToPath(new URL("../../../sdk-fixtures/raw-flux-lifecycle.json", import.meta.url));
    const fixture = JSON.parse(readFileSync(path, "utf8")) as {policy_yaml: string; connected: string};
    const session = new Session(Policy.fromYaml(fixture.policy_yaml), { readiness: () => "ready", submit: () => { throw new Error("writer failed"); } });
    const plan = session.connectionPlan();
    session.transportOpened(plan.epoch);
    session.providerMessage(plan.epoch, fixture.connected);
    expect(() => session.applicationEvent("asked_code")).toThrow(ControlSubmissionError);
    expect(session.snapshot().status).toBe("needs_reconnect");
  });

  test("maps policy diagnostics to a typed error", () => {
    expect(() => Policy.fromYaml("schema_version: listen-config/v1\nsession:\n  provider: raw_flux_v2\n  model: flux-general-en\n  baseline:\n    languages: { mode: expected, hints: [es] }" )).toThrow(PolicyCompilationError);
  });
});
