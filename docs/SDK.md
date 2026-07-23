# Python and TypeScript SDKs

The SDKs embed the Listen Config Rust compiler, selector, runtime, and real-time driver. They do not
open sockets, authenticate with Deepgram, buffer audio, run timers, or schedule reconnects.

## Supported runtimes

- CPython 3.10 through 3.14 using `abi3` wheels. PyPy and free-threaded CPython are not supported.
- Node.js 22, 24, and 26 using Node-API 8. Browser, Deno, Bun, and edge-worker runtimes are not
  supported by this native package.
- Linux x86-64/ARM64 with glibc or musl, macOS x86-64/ARM64, and Windows x86-64 are release targets.

## Ordered writer contract

Construct one session for one logical Deepgram connection lifecycle. The control sink is a
synchronous handoff into the host's bounded, serialized writer. The writer used for accepted
control must also order the following audio writes.

The sink returns:

- `accepted`: the complete command is owned by the ordered writer;
- `definitely_not_sent`: no command or bytes escaped;
- `possibly_sent`: ownership is ambiguous, so the connection must be replaced;
- `backpressured` from `readiness`: the command cannot be accepted without waiting.

Callbacks must not block or recursively invoke the same session. A callback exception is treated
as possibly sent because Listen Config cannot prove whether the callback transferred ownership before
failing.

Call `before_audio()` immediately before each audio write. An `allowed` result is a one-chunk
permit for the returned epoch. A blocked or reconnect result prohibits that write. Listen Config never
receives the audio bytes.

## Lifecycle

1. Compile YAML, JSON, or a language object into an immutable `Policy`.
2. Construct a `Session` with a control sink and bounded options.
3. Call `connection_plan()` and use its query pairs when opening Raw Flux.
4. Call `transport_opened(epoch)` after the WebSocket opens.
5. Pass complete provider text frames to `provider_message(epoch, text)`.
6. Submit workflow events, committed transcripts, language observations, and context replacements.
7. Schedule the one returned relative deadline and call `handle_deadline()` when due.
8. On transport loss, call `transport_lost`; then call `restart_connection()` and create a new plan.

Voice Agent emits no settings before `Welcome`. The control callback then receives only the
`agent.listen` fragment; the host combines it with audio, Think, and Speak settings. Audio stays
blocked until `SettingsApplied`.

## IDs and errors

Python exposes epochs and transition IDs as `int`. TypeScript exposes them as `bigint`. The native
DTO wire encodes these values as decimal strings so JavaScript never observes a rounded 64-bit ID.

Policy compilation errors contain all diagnostics. Runtime errors expose stable codes. Reentrant
or concurrent access is rejected instead of waiting on an internal lock.

See the SDK-specific `examples` directories for bounded `asyncio` and Node writer integrations.
