# Performance Baseline

Measured July 21, 2026 on an Apple M2 Pro running arm64 macOS with Rust 1.97.1.
Criterion used 10 samples for Part 1 and 20 samples for the runtime and trigger engine after
its standard warm-up. These are reference measurements, not CI thresholds.

## Workload

The compiler workload contains 1,000 phases, 100 custom profiles, and 100 prioritized
keyterms per phase. Every phase resolves a profile and compiles a complete canonical
configuration. The transition workload changes all three thresholds and replaces the
keyterm list.

| Measurement | Result |
|---|---:|
| Compile 1,000 phases | 89.516-90.533 ms |
| Phase lookup by dense handle | 510.78-538.48 ps |
| Raw Flux transition compilation | 117.34-121.30 ns |
| Voice Agent transition compilation | 112.88-113.18 ns |
| Two latest-wins phase-handle requests | 10.617-10.786 ns |
| Runtime transition with 100 keyterms | 2.128-2.427 us |
| Voice Agent acknowledgement reconciliation | 39.241-39.895 ns |
| Ready-session snapshot | 4.200-4.240 ns |
| Application event selection, 1,000 rules | 529.10-531.54 ns |
| 256-byte transcript, 10,000 literals and 128 regexes | 24.830-24.940 us |

The allocation run for the compiler workload reported:

| Allocation metric | Result |
|---|---:|
| Total allocation calls | 1,063,594 |
| Total allocated bytes | 48,812,086 |
| Peak live allocations | 214,521 |
| Peak live bytes | 10,164,038 |
| Retained allocations in compiled policy | 214,106 |
| Retained bytes in compiled policy | 10,050,414 |

One million alternating phase-handle requests and one million repeated application-event
selections each reported zero allocation calls and zero allocated bytes. The trigger allocation
run kept both an active runtime-context slot and a language lock. The runtime retains one desired
target, and the trigger engine retains one candidate per group, regardless of request burst size.

## Reproduce

```sh
cargo bench -p callphase-core --bench compiler -- --sample-size 10
cargo bench -p callphase-core --bench allocations
cargo bench -p callphase-deepgram --bench transition -- --sample-size 10
cargo bench -p callphase-runtime --bench runtime -- --sample-size 20
cargo bench -p callphase-runtime --bench allocations
cargo bench -p callphase-trigger --bench trigger -- --sample-size 20
cargo bench -p callphase-trigger --bench allocations
```
