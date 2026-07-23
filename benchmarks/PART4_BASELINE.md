# Part 4 Performance Baseline

Recorded July 22, 2026 on an Apple M2 Pro using Rust 1.97.1 in release mode.
These local measurements establish an implementation baseline; the absolute
latency contract is enforced only on the CPU-pinned Linux reference runner.

## Criterion hot paths

| Operation | Workload | Observed interval |
|---|---|---:|
| Audio permit | Raw Flux, open transport, no pending control | 130-139 ns |
| Event through accepted control | 1,000 event rules, 100 keyterms, reusable sink | 31.9-37.6 us |

Criterion intervals are not tail percentiles. They are retained for local
regression comparison.

## Concurrent qualification

The one-second development run used 10,000 sessions over eight workers with one
shared compiled trigger plan, a synchronized phase burst, 80 ms audio permits,
20,000 selection inputs, and 1,000 accepted control updates.

| Operation | p99 | p99.9 |
|---|---:|---:|
| Phase selection burst | 1.958 us | 66.834 us |
| Steady accepted control | 24.166 us | 39.417 us |
| Steady audio permit | 875 ns | 13.5 us |

The p99.9 audio outliers include host thread scheduling. Reference-host runs pin
workers and retain all p50/p95/p99/p99.9 samples as CI artifacts.

## Memory and allocation

- One million steady audio permits and one million latest-wins requests while a control update was
  pending each performed zero allocations.
- 10,000 drivers sharing one trigger plan retained 27.12 MiB across 10,001
  allocation blocks.
- The shared-policy session result is below the 32 KiB per-session production
  target and the 512 MiB 10,000-session RSS envelope. Runtime vocabulary
  strings, caller frames, and transcript scratch are excluded by contract.

## Reproduction

```sh
cargo bench -p listen-config-driver --bench driver
cargo bench -p listen-config-driver --bench allocations
cargo bench -p listen-config-driver --bench memory
LISTEN_CONFIG_STRESS_SECONDS=60 \
  cargo test -p listen-config-driver --test pressure --release -- --ignored
```

On Linux with Valgrind installed:

```sh
cargo build -p listen-config-driver --release --example instruction_probe
valgrind --tool=callgrind --callgrind-out-file=/tmp/current.callgrind \
  target/release/examples/instruction_probe
scripts/check-callgrind-regression.sh /tmp/current.callgrind /tmp/baseline.callgrind
```

Pull requests compare the base and proposed revisions directly. Scheduled
reference runs compare against a persistent result and reject instruction
growth above five percent.
