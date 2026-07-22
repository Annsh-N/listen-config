# Architecture

## Boundary

CallPhase owns the desired state of Deepgram's phase-configurable listening fields:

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
       |           |
       v           v
 baseline     phase desired states
       \           /
        Deepgram adapter
          |       |
          v       v
   initial data  control message
          \       /
           runtime session
      desired / pending / applied
```

Configuration parsing, policy resolution, and provider serialization are separate
crates. The core crate has no networking dependency and the provider crate does not
parse user configuration.

The runtime crate is a synchronous controller for one connection. It shares the immutable
compiled policy through `Arc`, retains one pending operation, and stores only the latest desired
target. The host serializes access and owns transport, timers, audio, and reconnection.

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

## Capability Evolution

Deepgram limits and protocol behavior live in a dated capability snapshot rather than
the public schema. A future snapshot can add a documented operation such as clearing
eager EOT without changing `callphase/v1` declarations.
