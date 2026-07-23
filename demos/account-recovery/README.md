# Account Recovery Replay

This offline demo drives the real Listen Config compiler, trigger engine, runtime, and transport
driver. It does not require a Deepgram account or network connection.

```sh
cargo run --locked -p listen-config-sdk-core --example account_recovery_replay
```

Pass `--json` for the complete machine-readable output.

The replay shows:

- application events selecting listening configuration before the caller answers;
- inactive runtime vocabulary producing no provider traffic;
- one accepted control message at a time;
- latest-wins reconciliation skipping an obsolete intermediate phase;
- audio permits only after required control enters the ordered writer;
- customer-specific vocabulary emitted as one complete replacement;
- provider acknowledgements controlling applied state.

`scenario.json` is the input trace. `recording.json` is the expected output from the real state
machine. Run the drift check with:

```sh
cargo run --locked -p listen-config-sdk-core --example account_recovery_replay -- --check
```
