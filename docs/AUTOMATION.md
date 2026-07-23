# Automation Reference

## Timing Contract

Listen Config changes future listening behavior. A Deepgram update does not reprocess audio that was
already transcribed. The best trigger is therefore an application event emitted before the agent
asks its question. Assistant transcript rules can run while synthesized speech is playing. User
transcript rules affect the following exchange only.

Only committed Raw Flux `EndOfTurn`, Voice Agent `ConversationText`, or application-final
transcripts activate transcript rules. Provisional updates, `EagerEndOfTurn`, and `TurnResumed`
never change listening configuration.

## Selection

Each rule owns one candidate in a named group. A new rule replaces the prior candidate in that
group. The highest-priority active group wins; a manual override wins over every group.
Equal-priority candidates with different canonical configurations produce a conflict and keep the
current target. Equivalent configurations do not conflict.

- `persistent`: until another rule replaces the group or the application clears it.
- `next_user_turn`: through one committed user utterance after activation.
- `until_event`: until the declared application event is processed.
- `duration_ms`: until the host delivers the returned deadline.

`before_next_user_turn` activation is immediate while the user is idle. If the user is already
speaking, Listen Config retains one deferred latest-wins candidate for the group and activates it at
the committed turn boundary. A deferred duration starts when that activation occurs, not when the
rule first matched.

Every input carries a monotonically increasing `InputSequence`. Duplicate and older inputs are
ignored. `process_batch` evaluates one logical event-loop turn atomically; slice order cannot
choose the winner.

## Runtime Context

Context slots hold narrow, current vocabulary such as in-stock menu items, medication names,
provider names, customer names, products, or SKUs. Slots are declared in policy and phases opt
into them. Updates replace the complete slot atomically.

Static and runtime terms are NFC-normalized, deduplicated, and ranked by priority. Combined
vocabulary still obeys Deepgram's 100-term limit. Overflow is an error unless
`truncate_lowest_priority` was explicit. Generated configurations live in a four-slot per-session
arena; applied and pending targets cannot be evicted.

## Language Lock

For `detect_then_lock`, the first allowed language on a committed user turn becomes the session
lock by default. Policies may require two or three consecutive observations. The lock applies
only to compatible detect-then-lock phases, remains through reconnect, and changes only after
`reset_language_lock`. `auto`, `expected`, and `code_switching` are unaffected. Application
observations must use canonical BCP-47 tags; malformed tags are rejected before sequence or
selection state changes.

## Platform Mappings

Listen Config requires ownership of the Deepgram connection. These are signal mappings, not network
adapters:

| Application | Listen Config input |
|---|---|
| Raw Flux | `StartOfTurn`, `EndOfTurn`, transcript, and `languages` through `process_provider_signal` |
| Deepgram Voice Agent | `UserStartedSpeaking` and `ConversationText` through `process_provider_signal` |
| Vapi custom transcriber | Tool calls become application events; final responses become committed transcripts |
| Retell-style flow | Node entry, function result, and variable branch become application events |
| Bland-style pathway | Pathway transition, webhook result, and extracted variable become application events |

Hosted platforms that retain the provider WebSocket cannot be reconfigured by this library. Their
workflow concepts remain useful when a custom media or transcriber service owns Deepgram.

### Vapi Custom Transcriber

The custom-transcriber server is the Listen Config host. On Vapi's `start` message, create the
Deepgram connection and one `AutomationSession`. Feed Deepgram JSON through `parse_inbound`, then
send control events to the runtime and signal events to `process_provider_signal`. Return only
committed Deepgram turns to Vapi as `transcriber-response` messages with
`transcriptType: "final"`; partial responses must not enter Listen Config transcript rules.

Map Vapi tool execution into a declared application event before asking the next question. Map a
tool result into one event with typed success and tool-name attributes, and replace relevant
context slots from the result before the agent speaks. The host must allocate `InputSequence`
values after serializing Deepgram signals and tool events. See the
[Vapi custom-transcriber contract](https://docs.vapi.ai/customization/custom-transcriber).

### Retell Conversation Flow

Use conversation-node entry as the early event that selects the listening phase for that node.
Use function-node completion as a typed result event; copy returned products, providers, menu
items, or identifiers into a context slot before entering the following conversation node.
Dynamic variables are data inputs, not implicit triggers: translate a relevant variable change
into a named event so ordering and schema validation remain explicit.

This mapping requires a media or transcriber integration in which the application controls the
Deepgram connection. Merely receiving Retell webhooks after a hosted turn is too late to alter the
audio from that turn. See Retell's
[conversation-flow model](https://docs.retellai.com/build/conversation-flow/overview).

### Bland Pathways

Use pathway-node entry to select a phase before node dialogue begins. A webhook completion maps to
one application event whose attributes contain the status and branch-relevant scalar values.
Replace context slots from webhook `response_data` before following the next route. Extracted
variables should become explicit events only when the extraction is final; intermediate values
must not activate rules.

Bland-hosted pathways do not expose their underlying Deepgram stream to this library. This mapping
therefore applies when a customer-controlled media service owns transcription, or as a design
guide for equivalent workflow events in such a service. See Bland's
[pathway and webhook lifecycle](https://docs.bland.ai/tutorials/pathways).

## Decision Explanations

`explain_last_decision` reports the input sequence, source kind, winning rule and group, priority,
lifetime, conflict pair, selected base and runtime target, context generations, language lock, and
Part 2 request result. Resolve handles through `TriggerPlan` to display stable policy IDs. For a
generated target, `RuntimeSession::generated_target` exposes the complete included keyterm list and
the generated-target explanation, including excluded terms.

## Host Loop

1. Resolve event and context-slot names once at startup.
2. Assign input sequences where all event sources are serialized.
3. Process workflow events before starting the corresponding agent prompt when possible.
4. Send the artifact returned by `next_action` through the existing transport.
5. Deliver acknowledgements, acknowledgement timeouts, trigger deadlines, and transport loss.
6. After reconnect, call `restart_connection`; the next initial artifact contains the newest
   automatic phase, context, and language lock.
