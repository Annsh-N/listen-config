import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { Policy, Session, controlSink } from "../dist/index.js";

const fixture = JSON.parse(readFileSync(fileURLToPath(new URL("../../../sdk-fixtures/raw-flux-lifecycle.json", import.meta.url)), "utf8")) as {policy_yaml: string; connected: string};
const session = new Session(Policy.fromYaml(fixture.policy_yaml), controlSink(() => true));
const plan = session.connectionPlan();
session.transportOpened(plan.epoch);
session.providerMessage(plan.epoch, fixture.connected);
for (let index = 0; index < 10_000; index++) session.beforeAudio();
const samples: number[] = [];
for (let index = 0; index < 100_000; index++) {
  const started = process.hrtime.bigint();
  session.beforeAudio();
  samples.push(Number(process.hrtime.bigint() - started));
}
samples.sort((left, right) => left - right);
const result = { operation: "before_audio_no_control", samples: samples.length, p50_us: samples[50_000]! / 1_000, p99_us: samples[99_000]! / 1_000, p999_us: samples[99_900]! / 1_000 };
console.log(JSON.stringify(result));
if (process.env.LISTEN_CONFIG_ENFORCE_PERF === "1" && (result.p99_us > 5 || result.p999_us > 15)) throw new Error(`performance contract failed: ${JSON.stringify(result)}`);
