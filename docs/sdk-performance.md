# SDK performance contract

Listen Config measures native binding overhead separately from socket writes, queue waiting, network
round-trip time, and Deepgram processing. The reference workload uses a release build, a warmed
process, a CPU-pinned Linux host, and an in-memory sink. Reports retain p50, p99, and p99.9.

| Operation | Python p99 | Node p99 | p99.9 ceiling |
|---|---:|---:|---:|
| Audio permit without control | 8 us | 5 us | 15 us |
| Application event without a provider change | 15 us | 10 us | 30 us |
| Event through accepted 100-keyterm control | 125 us | 100 us | 250 us |
| 2 KiB committed turn through selection | 300 us | 250 us | 500 us |
| Acknowledgement and reconciliation | 75 us | 50 us | 150 us |
| Reconnect plan with 100 keyterms | 150 us | 125 us | 300 us |

`benchmarks/latency.py`, `benchmarks/latency.ts`, and the `listen-config-sdk-core` Criterion benchmark
are the reproducible entry points. Hosted pull-request runners report trends but do not enforce
wall-clock limits. Set `LISTEN_CONFIG_ENFORCE_PERF=1` only on the pinned qualification host.

The SDK memory qualification creates 10,000 sessions sharing one policy. Incremental RSS must
remain below 512 MiB and must not grow after request-burst warm-up. Run the language-specific
`benchmarks/memory` script with `LISTEN_CONFIG_ENFORCE_MEMORY=1` on the reference host.
