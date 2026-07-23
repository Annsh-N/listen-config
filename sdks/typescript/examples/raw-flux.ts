import { readFile } from "node:fs/promises";
import { Policy, Session, controlSink } from "@callphase/sdk";

const writer: unknown[] = [];
const sink = controlSink(command => { writer.push(command); return true; });
const policy = Policy.fromYaml(await readFile("examples/automation.yaml", "utf8"));
const session = new Session(policy, sink);
const plan = session.connectionPlan();
session.transportOpened(plan.epoch);
const gate = session.beforeAudio();
if (gate.status === "allowed") writer.push(Buffer.alloc(1280));
