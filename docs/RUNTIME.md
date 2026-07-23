# Runtime Reference

## Ownership Boundary

Create one `RuntimeSession` for each Deepgram connection. The session decides which compiled
listening target should be active and produces provider artifacts. The application owns:

- opening and authenticating WebSockets;
- composing Raw Flux audio query parameters;
- composing Voice Agent audio, Think, and Speak settings;
- writing artifacts and receiving provider messages;
- scheduling acknowledgement deadlines;
- audio flow, reconnect backoff, and connection teardown.

The runtime is synchronous, contains no locks or background tasks, and is mutated through
`&mut RuntimeSession`. A multi-threaded application must serialize calls with its existing event
loop, actor mailbox, or mutex. Latest-wins order is that serialized call order.

## Targets and Startup

`ListenTarget::Baseline` selects the compiled session baseline. `ListenTarget::Phase(handle)`
uses the allocation-free dense handle assigned by the compiler. Name lookup is available through
`request_phase`; performance-sensitive callers should resolve names once and use
`request_handle`.

`Startup::Unapplied` is the normal lifecycle for a new connection. Its first `next_action` returns
an initial artifact for the current desired target. `Startup::AlreadyApplied(target)` attaches to
a connection the application knows already has that exact compiled target. It is an explicit
trust assertion and emits no initial artifact.

## Three Runtime States

- `Ready` means the runtime can reconcile applied and desired state. `applied: None` means a new
  connection still needs initial settings.
- `AwaitingAcknowledgement` contains one immutable pending operation. New requests replace only
  `desired`; they never enqueue another provider message.
- `NeedsReconnect` means provider state is no longer trustworthy. Requests continue updating
  `desired`, but `next_action` refuses to emit messages until `restart_connection` is called.

`applied`, `desired`, and `pending` are state data, not additional lifecycle states.

## Sending an Action

Call `next_action(now)` after startup, after requesting a target, and after an event reports that
follow-up work is required. `Some(SessionAction)` reserves one pending operation before returning
the owned artifact. The action carries its transition ID, connection epoch, target, and deadline.

If the application proves the artifact was never submitted to its transport, it may call
`cancel_unsent(id)`. If a write was attempted and may have reached the socket, call
`transport_lost` instead. Retrying an ambiguous update could apply it twice or acknowledge the
wrong desired state.

Two different targets with byte-equivalent canonical listening configurations are applied
locally without a provider message. The logical target changes while the provider configuration
remains unchanged.

## Provider Acknowledgements

Use `listen_config_deepgram::parse_control_event` to normalize relevant provider JSON, or construct a
typed `ProviderControlEvent` from an SDK. Unrelated transcript and conversation messages return
`None` and remain application-owned.

Raw Flux initial settings are acknowledged by `Connected`. A transition is acknowledged by
`ConfigureSuccess`; the runtime verifies all echoed thresholds, keyterms, and language hints
against the pending canonical target. Any mismatch requires reconnecting. `ConfigureFailure`
rejects the pending update and leaves the previously applied target unchanged.

Voice Agent initial settings are acknowledged by `SettingsApplied`, and transitions by
`ListenUpdated`. The warning code `UPDATE_LISTEN_UNSUPPORTED_FIELDS_CHANGED` rejects the pending
update. Other warnings do not acknowledge or reject Listen Config work. The application must wait for
Voice Agent `Welcome` before sending the Settings message and must not send audio before
`SettingsApplied`.

## Latest-Wins and Rejection

Suppose phase A is pending and requests B, C, then D arrive. The runtime stores only D. If A is
acknowledged, the next action transitions directly from A to D. B and C never produce artifacts.

If A is rejected while A is still desired, desired returns to the previous applied target so the
same rejected message is not generated repeatedly. If D became desired while A was pending, D is
preserved and becomes the next action.

## Timeouts and Reconnection

The default acknowledgement timeout is five seconds and must be positive. It is a Listen Config
operational default, not a provider SLA. Listen Config does not create timers: read `deadline()` or the
deadline on `SessionAction`, schedule it externally, and call `handle_timeout(id, now)`. The
deadline is inclusive. Stale timer IDs are ignored.

An active timeout, transport loss, fatal provider error, or Flux echo mismatch enters
`NeedsReconnect`. Continue accepting phase requests, close the old transport, apply application
backoff, and call `restart_connection`. Restarting increments the connection epoch, preserves the
newest desired target, clears applied state, and makes the next action an initial artifact directly
for that target. Late events carrying an old epoch are ignored.

See the `raw_flux_session` and `voice_agent_session` crate examples for complete control-flow
integration without networking.

## Generated Targets

Part 3 derives targets from a compiled baseline or phase by changing only keyterms and compatible
detect-then-lock language hints. Thresholds, model, eager-EOT presence, and language strategy
remain fixed by the compiled base. Generated handles are session-local and generation-checked.

The runtime stores four generated targets. Applied and pending targets are protected; an obsolete
desired target is reclaimable when latest-wins replaces it. Reconnect preserves the desired
generated target and emits it as the new connection's initial configuration.
