# Policy Reference

## Sessions and Baselines

A policy declares one provider (`raw_flux_v2` or `voice_agent`) and one Flux model.
The baseline is the complete listening state to use outside named phases and the state
from which every phase is compiled.

Listen Config emits only listen-related initial configuration. Raw Flux receives query
pairs for `/v2/listen`; Voice Agent receives an `agent.listen` value to insert into the
application's combined `Settings` message.

## Profiles

Official profiles mirror Deepgram's published configurations:

| Profile | Eager | EOT | Timeout ms |
|---|---:|---:|---:|
| `deepgram/default` | unset | 0.7 | 5000 |
| `deepgram/low-latency` | 0.4 | 0.7 | 6000 |
| `deepgram/high-reliability` | inherited | 0.85 | 8000 |
| `deepgram/complex-pipeline` | 0.4 | 0.85 | 7000 |

Experimental profiles require `allow_experimental_profiles: true`:

| Profile | EOT | Timeout ms |
|---|---:|---:|
| `listen-config/short-value` | 0.7 | 3500 |
| `listen-config/pause-tolerant` | 0.7 | 10000 |
| `listen-config/structured-sequence` | 0.85 | 8000 |

Custom profile IDs use lowercase letters, digits, `_`, and `-`. A custom profile can
extend one profile. Multiple inheritance is deliberately unsupported.

Official values are pinned from Deepgram's
[End-of-Turn Detection Parameters](https://developers.deepgram.com/docs/flux/configuration)
guide, verified July 21, 2026. Wire behavior is pinned from the
[Flux Configure](https://developers.deepgram.com/docs/flux/configure) and
[Voice Agent UpdateListen](https://developers.deepgram.com/docs/voice-agent-update-listen)
references on the same date. Experimental profiles are Listen Config policy choices, not
Deepgram recommendations; their rationale is retained in field provenance.

## Overrides

An omitted field or `inherit` preserves the value from the prior resolution layer. A
number sets the value. `clear` is explicit but is rejected for thresholds under the
current capability snapshot. Vocabulary and language policies have supported clear
operations.

## Vocabulary

Vocabulary declarations can merge with, replace, or clear existing terms. `use_packs`
loads reusable packs; `add` and `remove` modify the result. Detailed terms accept a
priority from 0 through 100, defaulting to 50.

Listen Config trims terms, normalizes them to Unicode NFC, rejects controls, preserves case,
deduplicates exact normalized values, and orders by descending priority then lexical
value. More than 100 terms is an error unless `truncate_lowest_priority` is explicit.
The 500-token check is reported as an estimate because Deepgram does not publish its
tokenizer. See Deepgram's [Keyterm Prompting](https://developers.deepgram.com/docs/keyterm)
guidance for provider limits.

## Languages

- `english`: English behavior; on multilingual Flux it becomes an `en` hint.
- `auto`: no hints, allowing multilingual auto-detection.
- `expected`: one or more expected languages.
- `code_switching`: at least two expected languages.
- `detect_then_lock`: no initial hints, plus a canonical candidate-language list for
  the later runtime detector.
- `inherit`: preserve the baseline or prior resolution layer.

Hints require `flux-general-multi`. Supported primary languages are `en`, `es`, `fr`,
`de`, `hi`, `ru`, `pt`, `ja`, `it`, and `nl`; locale tags such as `pt-BR` are accepted.

## Diagnostics

Compilation reports stable severity, code, configuration path, message, and remediation.
Warnings never silently alter a policy. Explicit vocabulary truncation returns every
excluded term in `excluded_terms`. `explain(phase_id)` reports the final value and its
provenance for every controlled field.

Provenance distinguishes provider defaults, profiles, session declarations, and phase
declarations. Evidence is classified as:

- `official`: a Deepgram documentation URL and verification date;
- `experimental`: a Listen Config rationale plus the supporting documentation URLs;
- `custom`: an application-authored profile, override, vocabulary, or language policy.

Provider-default provenance has no separate evidence object because the source itself is
the evidence category; the compilation metadata identifies the dated capability snapshot
that defined those defaults.

## Automation

The optional `automation` section declares typed application events, runtime vocabulary slots,
and phase-selection rules. Event attributes support string, integer, and boolean equality,
inequality, and presence predicates. Transcript rules support exact text, any/all/negative
phrases, and bounded linear-time Rust regular expressions.

Rule priorities range from 0 through 255. The default group is `workflow`, default priority is
100, default lifetime is `persistent`, and default activation is immediate. IDs and references
are validated with the rest of the policy. Matcher counts, pattern lengths, event attributes,
rules, and context slots have explicit compiler limits to bound retained state.

Phases opt into runtime vocabulary through `runtime_context_slots`. The compiler retains static
term priorities so dynamic composition can rank complete replacement arrays without losing Part 1
vocabulary intent. See [Automation Reference](AUTOMATION.md) for runtime behavior.
