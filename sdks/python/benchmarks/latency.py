import json
import os
import statistics
import time
from pathlib import Path

from listen_config import Policy, Session, control_sink


fixture = json.loads((Path(__file__).parents[3] / "sdk-fixtures/raw-flux-lifecycle.json").read_text())
session = Session(Policy.from_yaml(fixture["policy_yaml"]), control_sink(lambda _: True))
plan = session.connection_plan()
session.transport_opened(plan.epoch)
session.provider_message(plan.epoch, fixture["connected"])

for _ in range(10_000): session.before_audio()
samples = []
for _ in range(100_000):
    started = time.perf_counter_ns()
    session.before_audio()
    samples.append(time.perf_counter_ns() - started)
samples.sort()

result = {
    "operation": "before_audio_no_control",
    "samples": len(samples),
    "p50_us": statistics.median(samples) / 1_000,
    "p99_us": samples[int(len(samples) * 0.99)] / 1_000,
    "p999_us": samples[int(len(samples) * 0.999)] / 1_000,
}
print(json.dumps(result, sort_keys=True))
if os.environ.get("LISTEN_CONFIG_ENFORCE_PERF") == "1":
    assert result["p99_us"] <= 8 and result["p999_us"] <= 15, result
