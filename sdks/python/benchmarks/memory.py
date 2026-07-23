import gc
import json
import os
import resource
import sys
from pathlib import Path

from listen_config import Policy, Session, control_sink


def rss_bytes() -> int:
    if sys.platform.startswith("linux"):
        pages = int(Path("/proc/self/statm").read_text().split()[1])
        return pages * os.sysconf("SC_PAGE_SIZE")
    usage = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
    return usage if sys.platform == "darwin" else usage * 1024


fixture = json.loads((Path(__file__).parents[3] / "sdk-fixtures/raw-flux-lifecycle.json").read_text())
policy = Policy.from_yaml(fixture["policy_yaml"])
sink = control_sink(lambda _: True)
gc.collect()
before = rss_bytes()
sessions = [Session(policy, sink) for _ in range(int(os.environ.get("LISTEN_CONFIG_MEMORY_SESSIONS", "10000")))]
gc.collect()
incremental = rss_bytes() - before
for _ in range(10_000): sessions[0].application_event("asked_code")
gc.collect()
warm = rss_bytes()
for _ in range(int(os.environ.get("LISTEN_CONFIG_MEMORY_REQUESTS", "100000"))):
    sessions[0].application_event("asked_code")
gc.collect()
retained_growth = max(0, rss_bytes() - warm)
result = {"sessions": len(sessions), "incremental_rss_bytes": incremental, "bytes_per_session": incremental / len(sessions), "retained_request_growth_bytes": retained_growth}
print(json.dumps(result, sort_keys=True))
if os.environ.get("LISTEN_CONFIG_ENFORCE_MEMORY") == "1":
    assert incremental <= 512 * 1024 * 1024, result
    assert retained_growth <= 8 * 1024 * 1024, result
