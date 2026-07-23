# Listen Config Python SDK

The Python SDK runs the Listen Config Rust engine in-process. The application owns Deepgram sockets,
audio, authentication, and reconnect scheduling. `Session.before_audio()` must be called directly
before each audio write, and the control sink must enqueue accepted commands onto the same ordered
writer used for audio.

See `examples/asyncio_raw_flux.py` for the complete integration boundary.
