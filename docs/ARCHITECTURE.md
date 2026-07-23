# Architecture

## Boundary

Listen Config owns the desired state of Deepgram's phase-configurable listening fields:

```text
eot_threshold
eager_eot_threshold
eot_timeout_ms
keyterms
language_hints
```

The host application owns connection setup, authentication, audio transport,
reconnection, Voice Agent Think/Speak configuration, and message delivery.

## Data Flow

```text
YAML / JSON / Rust builders
            |
            v
     PolicyDocument
            |
            v
  deterministic Compiler
            |
            v
       CompiledPolicy
            |
            v
  trigger selection session <--- events / transcripts / context
            |
            v
       runtime session
  desired / pending / applied
            |
            v
      Deepgram adapter
            |
            v
    real-time driver
            |
            v
 host transport / audio gate
```

Configuration parsing, policy resolution, and provider serialization are separate
crates. The core crate has no networking dependency and the provider crate does not
parse user configuration.

The runtime crate is a synchronous controller for one connection. It shares the immutable
compiled policy through `Arc`, retains one pending operation, and stores only the latest desired
target. The host serializes access and owns transport, timers, audio, and reconnection.

The trigger crate compiles shared matcher indexes and owns per-session automatic candidates,
runtime vocabulary, and language-lock state. It feeds desired targets into the runtime; provider
acknowledgement and reconnect semantics remain unchanged. Generated targets use a fixed four-slot
session arena, so repeated context changes do not create an unbounded history.

The driver composes these synchronous components at the transport boundary. It parses provider
text frames into borrowed views, assigns trigger sequences, submits control only when the host sink
is ready, and permits audio only after required control has entered that same ordered transport.
It retains no audio and has no network or async-runtime dependency.

## Invariants

1. Provider defaults, baseline profile, baseline overrides, phase profile, and phase
   overrides are applied in that order.
2. A phase starts from the compiled baseline, never from the previous phase.
3. The model is fixed for the lifetime of the compiled policy.
4. Eager EOT presence is fixed by the baseline because current Deepgram documentation
   does not specify dynamic clearing.
5. Keyterm and language arrays are canonical complete state, even when a provider's
   wire protocol supports partial updates.
6. Diagnostics are stable data and do not depend on map insertion order.
7. No provider artifact is returned when any compilation error exists.
8. At most one provider update is awaiting acknowledgement.
9. A timeout or ambiguous provider state requires a fresh connection; updates are never retried
   blindly.
10. Connection epochs prevent late events from an old socket from mutating a restarted session.
11. Trigger inputs are strictly ordered and duplicate inputs cannot reactivate rules.
12. Provisional speech never changes listening configuration.
13. Applied and pending generated targets cannot be evicted.
14. Runtime context replacement either succeeds completely or leaves prior context unchanged.
15. A provider update becomes pending only after the transport accepts it.
16. Audio cannot cross an unsent control barrier.
17. Backpressure and rejected-selection storage are bounded independently of request count.

## Capability Evolution

Deepgram limits and protocol behavior live in a dated capability snapshot rather than
the public schema. A future snapshot can add a documented operation such as clearing
eager EOT without changing `listen-config/v1` declarations.
