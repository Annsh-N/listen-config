# CallPhase

CallPhase compiles conversation phases into deterministic Deepgram Flux listening
configurations. Applications keep ownership of WebSockets, audio, authentication,
LLM configuration, and TTS configuration.

CallPhase provides a pure policy compiler and a synchronous session runtime for:

- session baselines;
- reusable listening profiles;
- phase-specific threshold overrides;
- reusable and prioritized vocabulary packs;
- multilingual hint policies;
- raw Flux and Voice Agent payloads;
- latest-wins phase reconciliation;
- acknowledgement, rejection, timeout, and reconnect handling;
- automatic selection from workflow events and committed transcripts;
- bounded runtime vocabulary and multilingual detect-then-lock.
- transport-neutral handshake ordering, control barriers, and audio permits.

It performs no network I/O and has no asynchronous runtime. Applications retain control of
message delivery, timers, and reconnection.

## Workspace

- `callphase-core`: policy types, deterministic resolution, validation, and diagnostics.
- `callphase-config`: YAML/JSON input and the versioned JSON Schema.
- `callphase-deepgram`: typed raw Flux and Voice Agent artifacts.
- `callphase-runtime`: per-connection desired, pending, and applied state reconciliation.
- `callphase-trigger`: deterministic automatic phase selection and runtime context.
- `callphase-driver`: bounded real-time transport coordination and performance qualification.
- `callphase-sdk-core`: owned, versioned boundary shared by language SDKs.
- `callphase` for Python and `@callphase/sdk` for Node.js: native SDKs over the same Rust engine.

## Example

```yaml
schema_version: callphase/v1
session:
  provider: raw_flux_v2
  model: flux-general-multi
  baseline:
    profile: deepgram/default
    languages:
      mode: expected
      hints: [en, es]
phases:
  collect_account:
    profile: deepgram/high-reliability
    vocabulary:
      add: [account number, verification code]
```

```rust
use callphase_config::parse_yaml;
use callphase_core::Compiler;
use callphase_deepgram::{compile_initial, compile_transition};

let source = std::fs::read_to_string("examples/basic.yaml")?;
let document = parse_yaml(&source)?;
let policy = Compiler::new().compile(&document)?;

let initial = compile_initial(&policy);
let phase = policy.phase("collect_account").expect("compiled phase");
let update = compile_transition(&policy, &policy.baseline, &phase.desired)?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

For a live session, wrap the compiled policy in `Arc` and create one `RuntimeSession` per
Deepgram connection. `next_action()` returns the initial or transition artifact to send; the
application returns normalized provider acknowledgements to `handle_provider_event()`.

Raw Flux initialization is returned as stable query pairs. Voice Agent initialization
is returned as only the `agent.listen` fragment, which the application combines with
its existing audio, Think, and Speak settings.

## Guarantees

- Every phase resolves independently from the session baseline.
- Equivalent YAML, JSON, and typed Rust input has the same canonical output.
- Profiles cannot dynamically enable or clear eager EOT relative to the baseline.
- Unknown fields and unsupported provider behavior fail before producing artifacts.
- Keyterms are normalized, ranked, deduplicated, and emitted as complete replacement lists.
- Every canonical field includes provenance and evidence in `explain()` output.

See [Policy Reference](docs/POLICY.md) and [Architecture](docs/ARCHITECTURE.md).
The [Runtime Reference](docs/RUNTIME.md) defines lifecycle and transport integration behavior.
The [Automation Reference](docs/AUTOMATION.md) defines trigger timing, precedence, and customer
event mappings.
The [Driver Reference](docs/DRIVER.md) defines handshake gates, backpressure, limits, and the
performance contract.
The [SDK Reference](docs/SDK.md) defines Python and TypeScript lifecycle, packaging, and writer
integration behavior.

## Development

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-features
cargo bench -p callphase-core --bench compiler
cargo bench -p callphase-core --bench allocations
cargo bench -p callphase-deepgram --bench transition
cargo bench -p callphase-runtime --bench runtime
cargo bench -p callphase-runtime --bench allocations
cargo bench -p callphase-trigger --bench trigger
cargo bench -p callphase-trigger --bench allocations
cargo bench -p callphase-driver --bench driver
cargo bench -p callphase-driver --bench allocations
cargo bench -p callphase-sdk-core --bench sdk
cargo run -p callphase-config --bin generate-schema -- schemas/callphase-policy-v1.schema.json
```

The initial measurement record is in [benchmarks/BASELINE.md](benchmarks/BASELINE.md).

The project is licensed under either Apache-2.0 or MIT, at your option.
