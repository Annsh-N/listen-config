# CallPhase TypeScript SDK

The TypeScript SDK embeds the CallPhase Rust engine in Node.js. The application retains ownership
of its Deepgram socket, audio, authentication, and reconnect scheduling. Accepted control commands
must enter the same bounded ordered writer used by subsequent audio.
