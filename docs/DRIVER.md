# Real-Time Driver Reference

## Boundary

`RealtimeDriver` owns protocol ordering, not the socket. The host owns DNS, TLS, authentication,
WebSocket framing, audio buffers, reconnect backoff, and the final Voice Agent Settings envelope.
Listen Config never receives audio bytes. Each outbound chunk calls `before_audio`; an `Allowed` result
means any required control was accepted by the same serialized host transport first.

The driver has no thread, lock, async runtime, network client, or unbounded queue. One mutable
driver belongs to one Deepgram connection. Applications serialize calls through one event loop or
actor and share the immutable compiled policy through `Arc`.

## Raw Flux Startup

1. `connection_plan` freezes the newest desired target into stable query pairs. No acknowledgement
   clock runs while DNS, TLS, and the WebSocket upgrade are in progress.
2. The host adds audio and authentication parameters and opens `/v2/listen`.
3. `transport_opened` starts the acknowledgement window and permits audio immediately; waiting for
   `Connected` does not add startup audio latency.
4. `Connected` acknowledges the query configuration. A newer desired target is reconciled next.

## Voice Agent Startup

1. `connection_plan` tells the host to open the Voice Agent socket without sending settings.
2. `transport_opened` still blocks audio and all messages while waiting for `Welcome`.
3. On `Welcome`, the driver submits a borrowed `agent.listen` fragment. The sink combines it with
   the application's audio, Think, and Speak fields in one Settings message.
4. Audio remains blocked until `SettingsApplied` acknowledges that message.

## Control Ordering

`drive_control` checks sink readiness before preparing an update. Acceptance atomically creates
the one pending operation. A definitely-not-sent result leaves applied and desired state intact;
a possibly-sent result requires reconnect because the provider may have changed state.

After acceptance, audio may continue while acknowledgement is pending because the control frame
already precedes it in the transport. If another phase wins during that interval, latest-wins
reconciliation sends only the newest target after acknowledgement.

Backpressure blocks `before_audio`. The default 100 ms submission budget is inclusive. Expiry
requires reconnect rather than sending speech under a configuration Listen Config knows is stale.

## Resource Limits

Defaults are 1 MiB per provider text frame, 64 KiB per committed transcript, 64 KiB per control
JSON frame, 8 KiB for Listen Config's percent-encoded Raw Flux query contribution, and 256 UTF-8 bytes
per static or runtime term. Every limit is configurable and must be nonzero.

Static configurations are checked when constructing the driver. Runtime terms are checked before
context mutation. Oversized or malformed provider frames require reconnect because an unseen
frame could have been an acknowledgement. An oversized committed provider transcript still
advances its user-turn boundary but cannot run transcript or language matching.

## Rejection Recovery

Provider rejection records the exact selected canonical configuration in a bounded slot for its
group or manual override. The driver restores acknowledged state and suppresses that fingerprint
instead of generating a retry loop. A selection whose canonical configuration changes is no longer
suppressed. `retry_rejected_selection` is the explicit operator action for retrying the same
configuration.

## Deadlines

`next_deadline` returns the earliest control-submission, provider-acknowledgement, or trigger
deadline. The host schedules only that value and calls `handle_deadline`. Listen Config uses
monotonic `Instant` values and creates no timer task.

Manual phase, baseline, override clearing, group clearing, context, and language-lock operations
remain available through driver methods. Manual selection methods drive the control barrier in the
same call, so applications do not need mutable access to the underlying selector.

Every `DriverOutcome` reports input processing and control submission separately. One provider
acknowledgement can therefore report `ProviderAcknowledged` while the same call reports that a
latest-wins follow-up control was submitted or backpressured.

## Measurement

Microbenchmarks measure Listen Config parsing, selection, reconciliation, encoding, and submission to
an in-memory sink. They exclude sink waiting, kernel writes, network RTT, and provider processing.
Allocation checks independently prove the audio-permit and repeated latest-wins paths do not grow
memory. Reference hardware, workloads, and percentile results belong in
`benchmarks/PART4_BASELINE.md`; shared CI enforces correctness and allocation invariants rather
than hardware-sensitive wall-clock limits.
