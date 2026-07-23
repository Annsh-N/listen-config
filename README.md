# Listen Config

Listen Config is a low-latency control plane for Deepgram listening configuration in voice agents.
It turns workflow events, committed transcripts, and runtime vocabulary into ordered Flux or
Voice Agent updates before the next relevant audio.

A voice agent moves between tasks such as open conversation, account-number collection, OTP
verification, product selection, and multilingual support. Those tasks need different endpointing,
keyterms, and language hints. Hand-building each provider message leaves the application responsible
for inheritance, validation, acknowledgement tracking, update ordering, reconnect recovery, and
concurrent phase changes. Listen Config provides that state machine as a synchronous Rust engine.

- **Before the caller answers:** application events select the listening phase early.
- **Latest wins:** rapid workflow changes retain one desired target rather than a message queue.
- **Control stays ahead of audio:** the driver permits audio only after required control enters the
  same ordered writer.
- **Failures are explicit:** rejection, timeout, ambiguous writes, stale connections, and
  backpressure cannot silently corrupt applied state.
- **Bounded hot paths:** no network I/O, audio copies, internal threads, async runtime, or
  request-history growth.
- **One engine:** Rust, Python, and TypeScript surfaces use the same compiler and runtime.

Listen Config is not affiliated with Deepgram. The host application continues to own Deepgram
authentication, WebSockets, audio, LLM configuration, TTS, and reconnect scheduling.

## Replay The System

The account-recovery demo needs no API key or network connection. It replays a committed input
trace through the real compiler, trigger engine, runtime, and driver:

```sh
cargo run --locked -p listen-config-sdk-core --example account_recovery_replay
```

The important section of the replay looks like this:

```text
 4. application_event    awaiting_acknowledgement applied=baseline         desired=collect_account
    wire -> {"keyterms":["account number","customer ID"],"thresholds":{"eot_threshold":0.85,"eot_timeout_ms":8000},"type":"Configure"}
 5. application_event    awaiting_acknowledgement applied=baseline         desired=collect_postal
 6. application_event    awaiting_acknowledgement applied=baseline         desired=collect_code
 7. before_audio         awaiting_acknowledgement applied=baseline         desired=collect_code
    audio: allowed
 8. acknowledge          awaiting_acknowledgement applied=collect_account desired=collect_code
    wire -> {"keyterms":["one-time password","verification code"],"type":"Configure"}
```

The account-number update is already accepted by the ordered writer. Postal code and verification
code arrive while it awaits acknowledgement, but they do not create a queue. When Deepgram
acknowledges the first update, Listen Config skips the obsolete postal-code target and sends only the
newest verification-code configuration.

The same replay later activates customer-specific merchant names that were loaded while inactive,
emitting one complete keyterm replacement only when fraud review becomes active.

The source trace, policy, and expected state-machine output are under
[`demos/account-recovery`](demos/account-recovery). CI verifies the recording:

```sh
cargo run --locked -p listen-config-sdk-core --example account_recovery_replay -- --check
```

## System Boundary

```mermaid
flowchart LR
    A["Workflow events"] --> S["Deterministic selector"]
    B["Committed transcripts"] --> S
    C["Runtime vocabulary"] --> S
    S --> R["Desired / pending / applied runtime"]
    R --> D["Real-time driver"]
    D --> W["Host's ordered writer"]
    W --> G["Deepgram"]
    G --> D
    H["Host-owned audio"] --> P{"Audio permit"}
    D --> P
    P --> W
```

Listen Config owns five dynamically controlled listening fields:

```text
eot_threshold
eager_eot_threshold
eot_timeout_ms
keyterms
language_hints
```

The host gives Listen Config serialized workflow and provider events. Listen Config returns query
parameters, control messages, deadlines, and one-chunk audio permits. It never receives audio
bytes and never waits on a socket.

## Policy

A versioned policy declares reusable profiles and the application events that select them:

```yaml
schema_version: listen-config/v1
session:
  provider: raw_flux_v2
  model: flux-general-en
  baseline:
    profile: deepgram/default

phases:
  collect_code:
    profile: deepgram/high-reliability
    vocabulary:
      add: [one-time password, verification code]

automation:
  events:
    agent_asked_verification_code: {}
  rules:
    collect_code:
      on: { event: agent_asked_verification_code }
      select: collect_code
      group: workflow
      priority: 100
      lifetime: next_user_turn
```

Policies can also declare profile inheritance, prioritized vocabulary packs, language strategies,
typed event predicates, transcript matchers, temporary lifetimes, manual overrides, and bounded
runtime context slots. Compilation returns all independent diagnostics and field-level provenance.

## Runtime Guarantees

- Every phase resolves independently from the session baseline.
- Equivalent YAML, JSON, and typed Rust declarations produce the same canonical output.
- At most one provider operation is pending; newer requests only replace desired state.
- Applied state changes only after a matching provider acknowledgement.
- A possibly-sent write, acknowledgement timeout, or inconsistent provider echo requires reconnect.
- Connection epochs prevent events from an old socket mutating a replacement session.
- Reconnect starts directly in the newest desired configuration.
- Runtime vocabulary replacement is atomic and bounded by declared limits.
- Generated configurations use four generation-checked slots per session.
- Audio cannot cross an unsent control barrier.

## Measured Overhead

Measurements below were recorded on an Apple M2 Pro using release builds. They measure Listen Config
work only and exclude socket waiting, network round-trip time, and Deepgram processing.

| Workload | Measured result |
|---|---:|
| Rust audio permit, no pending control | 41.7-43.1 ns |
| Python audio permit | 1.834 us p99 |
| Node.js audio permit | 2.333 us p99 |
| Application event selection, 1,000 rules | 529-532 ns |
| 256-byte transcript, 10,000 literals and 128 regexes | 24.83-24.94 us |
| Runtime transition with 100 keyterms | 2.13-2.43 us |
| Raw Flux transition compilation | 117-121 ns |
| One million latest-wins phase requests | zero allocations |
| 10,000 Python sessions, incremental RSS | 34.8 MB |
| 10,000 Node.js sessions, incremental RSS | 38.3 MB |

The Python measurement used an x86-64 CPython process under macOS translation; the limitation and
full reproduction commands are recorded in [`benchmarks/BASELINE.md`](benchmarks/BASELINE.md).
Pinned Linux performance targets are defined separately in
[`docs/sdk-performance.md`](docs/sdk-performance.md).

## SDKs

The repository contains native CPython and Node.js bindings over the same owned Rust facade:

- [`sdks/python`](sdks/python): typed CPython 3.10+ API built with PyO3 and maturin.
- [`sdks/typescript`](sdks/typescript): ESM/CJS Node.js 22+ API built with napi-rs.

Both expose policy compilation, session events, context replacement, provider input, reconnect
handling, snapshots, explanations, deadlines, and audio permits. The packages are currently
pre-release and not yet published; the repository includes cross-platform wheel/addon CI and
OIDC-based release workflows.

The sink contract is intentionally small: readiness is checked synchronously, accepted control is
handed to the host's bounded ordered writer, and the next audio write calls `before_audio()`.
See [`docs/SDK.md`](docs/SDK.md) for the lifecycle contract.

## Architecture

The workspace separates policy, protocol, state, and transport responsibilities:

| Crate | Responsibility |
|---|---|
| `listen-config-core` | Canonical policy types, deterministic resolution, validation, provenance |
| `listen-config-schema` | YAML/JSON parsing and the committed versioned JSON Schema |
| `listen-config-deepgram` | Borrowed and owned Raw Flux and Voice Agent wire artifacts |
| `listen-config-runtime` | Desired, pending, and applied state reconciliation |
| `listen-config-trigger` | Event/transcript selection, lifetimes, context, language locking |
| `listen-config-driver` | Handshake ordering, control barriers, limits, unified deadlines |
| `listen-config-sdk-core` | Stable owned boundary used by Python and TypeScript |

Detailed references:

- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)
- [`docs/POLICY.md`](docs/POLICY.md)
- [`docs/RUNTIME.md`](docs/RUNTIME.md)
- [`docs/AUTOMATION.md`](docs/AUTOMATION.md)
- [`docs/DRIVER.md`](docs/DRIVER.md)
- [`docs/SDK.md`](docs/SDK.md)

## Verification

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
cargo check --locked --manifest-path fuzz/Cargo.toml --all-targets
cargo doc --locked --workspace --all-features --no-deps
cargo audit
cargo deny check
```

The test suites cover deterministic compilation, provider fixtures, random serialized event
sequences, latest-wins behavior, acknowledgement and reconnect races, malformed provider frames,
backpressure, bounded generated storage, adapter fragmentation, allocation behavior, and
10,000-session pressure harnesses. Scheduled live canaries are credential-gated.

Listen Config is currently a `0.1.0` pre-release. It is licensed under either Apache-2.0 or MIT, at
your option.
