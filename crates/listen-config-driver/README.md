# Listen Config Real-Time Driver

`listen-config-driver` joins policy automation and acknowledged runtime state at the transport
boundary. It does not open sockets, own audio, create tasks, or retain a message queue.

Every outbound audio chunk should first call `RealtimeDriver::before_audio`. The returned permit
means any required configuration has already been accepted by the same serialized transport.
Backpressure blocks the permit and becomes a reconnect requirement after the configured bounded
submission budget.

Raw Flux connection plans contain only Listen Config query pairs; the host adds authentication and
audio parameters. Voice Agent hosts wait for `Welcome`, combine `DriverCommand::VoiceAgentSettings`
with audio, Think, and Speak settings, and report acceptance through `ControlSink`.
