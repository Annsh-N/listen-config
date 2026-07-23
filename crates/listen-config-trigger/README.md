# Listen Config Trigger Engine

`listen-config-trigger` converts serialized workflow events, committed transcripts, turn boundaries,
runtime vocabulary, and detected languages into targets for `listen-config-runtime`. It owns no audio,
network connection, timer thread, or asynchronous runtime.

```mermaid
flowchart LR
    A["Host input"] --> B["Validate sequence and payload"]
    B --> C["Expire relevant candidates"]
    C --> D["Match indexed rules"]
    D --> E["Resolve precedence"]
    E --> F["Compose context and language overlay"]
    F --> G["Request latest runtime target"]
```

## Lifecycle Contract

- Create one `AutomationSession` per Deepgram connection and share its immutable compiled policy.
- Serialize all calls through the host event loop, actor, or mutex.
- Assign strictly increasing `InputSequence` values after merging every input source.
- Send only committed transcripts. Provisional provider updates cannot activate transcript rules.
- Call `next_trigger_deadline` after decisions and deliver the returned value to
  `handle_trigger_deadline`; the crate does not create timer tasks.
- Drive provider actions and acknowledgements through the delegated Part 2 methods.
- Preserve the session across transport loss, then call `restart_connection` for the new epoch.

## Selection Contract

Each group retains at most one active and one deferred candidate. A new activation replaces the
candidate in its group. The highest priority wins, while a manual override supersedes every
automatic candidate. Equal-priority candidates with different canonical configurations report a
conflict and preserve the current runtime target.

Candidate lifetimes are persistent, next committed user turn, until an application event, or a
host-scheduled duration. Expiration dispatch is indexed by lifetime and event, so ordinary event
processing does not scan unrelated groups. Batch matching evaluates every input against the same
pre-batch state and is independent of slice ordering.

## Timing Contract

Workflow events should be emitted before the agent asks the corresponding question. They can alter
Deepgram configuration before the next audio arrives. User transcript rules run only after a
committed turn and therefore affect later audio, never the audio that produced that transcript.

See the repository's [automation reference](https://github.com/Annsh-N/listen-config/blob/main/docs/AUTOMATION.md)
for policy syntax, context composition, language locking, explanations, and platform mappings.
