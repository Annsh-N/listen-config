import { createRequire } from "node:module";

const requireNative = createRequire(typeof __filename === "string" ? __filename : import.meta.url);
const nativeBinding = requireNative("../native/index.cjs") as NativeModule;

const native = nativeBinding;

type JsonObject = Record<string, unknown>;
type AttributeValue = string | number | boolean;

export type SubmissionResult = "accepted" | "definitely_not_sent" | "possibly_sent";
export type SinkReadiness = "ready" | "backpressured";
export interface ControlCommand { readonly kind: "voice_agent_settings" | "control_json"; readonly transition_id: bigint; readonly epoch: bigint; readonly target: JsonObject | null; readonly json: string; readonly payload: JsonObject; }
export interface ControlSink { readiness(): SinkReadiness; submit(command: ControlCommand): SubmissionResult; }
export interface RuntimeTerm { readonly value: string; readonly priority?: number | null; }
export interface SessionOptions {
  readonly acknowledgement_timeout_ms?: number;
  readonly control_submission_budget_ms?: number;
  readonly max_inbound_text_bytes?: number;
  readonly max_transcript_bytes?: number;
  readonly max_control_json_bytes?: number;
  readonly max_raw_query_bytes?: number;
  readonly max_runtime_term_bytes?: number;
}
export type ConnectionPlan =
  | { readonly kind: "raw_flux_v2"; readonly epoch: bigint; readonly transition_id: bigint; readonly query_pairs: ReadonlyArray<{name: string; value: string}>; readonly listen_config_query_bytes: number }
  | { readonly kind: "voice_agent"; readonly epoch: bigint };
export type AudioGate =
  | { readonly status: "allowed"; readonly epoch: bigint }
  | { readonly status: "blocked"; readonly reason: string; readonly deadline_in_ms: number | null }
  | { readonly status: "needs_reconnect" };
export interface Outcome { readonly input: string; readonly control: string; readonly decision: string | null; readonly provider: string | null; readonly deadline: JsonObject | null; readonly snapshot: JsonObject; }

interface NativePolicy { reportJson(): string; }
interface NativeSession {
  connectionPlanJson(): string; transportOpenedJson(epoch: bigint): string;
  providerMessageJson(epoch: bigint, message: string, ready: boolean, submit: (json: string) => string): string;
  applicationEventJson(name: string, attrs: string, ready: boolean, submit: (json: string) => string): string;
  committedTranscriptJson(speaker: string, text: string, detectedLanguages: string[], ready: boolean, submit: (json: string) => string): string;
  turnSignalJson(signal: string, ready: boolean, submit: (json: string) => string): string;
  languageObservationJson(languages: string[], ready: boolean, submit: (json: string) => string): string;
  beforeAudioJson(ready: boolean, submit: (json: string) => string): string;
  handleDeadlineJson(ready: boolean, submit: (json: string) => string): string;
  setManualPhaseJson(phase: string, ready: boolean, submit: (json: string) => string): string;
  setManualBaselineJson(ready: boolean, submit: (json: string) => string): string;
  clearManualOverrideJson(ready: boolean, submit: (json: string) => string): string;
  clearGroupJson(group: string, ready: boolean, submit: (json: string) => string): string;
  replaceContextJson(slot: string, terms: string, ready: boolean, submit: (json: string) => string): string;
  clearContextJson(slot: string, ready: boolean, submit: (json: string) => string): string;
  resetLanguageLockJson(ready: boolean, submit: (json: string) => string): string;
  retryRejectedSelectionJson(ready: boolean, submit: (json: string) => string): string;
  transportLostJson(epoch: bigint, kind: string, message: string | undefined, ready: boolean, submit: (json: string) => string): string;
  restartConnection(): bigint; snapshotJson(): string; explainLastDecisionJson(): string;
}
interface NativeModule {
  NativePolicy: { fromYaml(source: string): NativePolicy; fromJson(source: string): NativePolicy };
  NativeSession: new(policy: NativePolicy, options?: string) => NativeSession;
}

export class ListenConfigError extends Error {
  constructor(readonly code: string, message: string, readonly diagnostics: readonly JsonObject[] = []) { super(message); this.name = "ListenConfigError"; }
}

export class PolicyParseError extends ListenConfigError {}
export class PolicyCompilationError extends ListenConfigError {}
export class SessionStateError extends ListenConfigError {}
export class ControlSubmissionError extends ListenConfigError {}
export class ProviderMessageError extends ListenConfigError {}
export class LimitExceededError extends ListenConfigError {}
export class ReentrantCallError extends ListenConfigError {}

function translatedError(error: unknown): ListenConfigError {
  const message = error instanceof Error ? error.message : String(error);
  try {
    const detail = JSON.parse(message) as {code: string; message: string; diagnostics?: JsonObject[]};
    const ErrorType = detail.code === "POLICY_PARSE_ERROR" ? PolicyParseError
      : detail.code === "POLICY_COMPILATION_ERROR" ? PolicyCompilationError
      : detail.code === "PROVIDER_PARSE_ERROR" ? ProviderMessageError
      : detail.code.includes("LIMIT") || detail.code.includes("TOO_LARGE") ? LimitExceededError
      : detail.code === "REENTRANT_SESSION_CALL" || detail.code === "CONCURRENT_SESSION_CALL" ? ReentrantCallError
      : detail.code.includes("SUBMISSION") || detail.code.includes("CONTROL_SINK") || detail.code === "WIRE_ENCODE_ERROR" ? ControlSubmissionError
      : SessionStateError;
    return new ErrorType(detail.code, detail.message, detail.diagnostics ?? []);
  } catch {
    return new ListenConfigError("NATIVE_ERROR", message);
  }
}

function nativeCall<T>(call: () => T): T {
  try { return call(); } catch (error) { throw translatedError(error); }
}

const bigintKeys = new Set(["epoch", "transition_id", "pending_transition_id"]);
function parseNative(value: string): unknown {
  return JSON.parse(value, (key, item: unknown) => bigintKeys.has(key) && (typeof item === "number" || typeof item === "string") ? BigInt(item) : item);
}

function invoke<T>(call: () => string): T {
  return parseNative(nativeCall(call)) as T;
}

export class Policy {
  private constructor(readonly native: NativePolicy) {}
  static fromYaml(source: string): Policy { return new Policy(nativeCall(() => native.NativePolicy.fromYaml(source))); }
  static fromJson(source: string): Policy { return new Policy(nativeCall(() => native.NativePolicy.fromJson(source))); }
  static fromObject(value: unknown): Policy { return Policy.fromJson(JSON.stringify(value)); }
  get report(): JsonObject { return JSON.parse(nativeCall(() => this.native.reportJson())) as JsonObject; }
}

export class Session {
  readonly #native: NativeSession;
  readonly #sink: ControlSink;
  constructor(policy: Policy, sink: ControlSink, options: SessionOptions = {}) { this.#native = nativeCall(() => new native.NativeSession(policy.native, JSON.stringify(options))); this.#sink = sink; }
  #args(): [boolean, (json: string) => string] { return [this.#sink.readiness() === "ready", json => this.#sink.submit(parseNative(json) as ControlCommand)]; }
  connectionPlan(): ConnectionPlan { return invoke(() => this.#native.connectionPlanJson()); }
  transportOpened(epoch: bigint): Outcome { return invoke(() => this.#native.transportOpenedJson(epoch)); }
  providerMessage(epoch: bigint, message: string): Outcome { return invoke(() => this.#native.providerMessageJson(epoch, message, ...this.#args())); }
  applicationEvent(name: string, attributes: Readonly<Record<string, AttributeValue>> = {}): Outcome { return invoke(() => this.#native.applicationEventJson(name, JSON.stringify(attributes), ...this.#args())); }
  committedTranscript(speaker: "user" | "assistant", text: string, detectedLanguages: readonly string[] = []): Outcome { return invoke(() => this.#native.committedTranscriptJson(speaker, text, [...detectedLanguages], ...this.#args())); }
  turnSignal(signal: "user_started" | "user_ended"): Outcome { return invoke(() => this.#native.turnSignalJson(signal, ...this.#args())); }
  languageObservation(languages: readonly string[]): Outcome { return invoke(() => this.#native.languageObservationJson([...languages], ...this.#args())); }
  beforeAudio(): AudioGate { return invoke(() => this.#native.beforeAudioJson(...this.#args())); }
  handleDeadline(): Outcome { return invoke(() => this.#native.handleDeadlineJson(...this.#args())); }
  setManualPhase(phase: string): Outcome { return invoke(() => this.#native.setManualPhaseJson(phase, ...this.#args())); }
  setManualBaseline(): Outcome { return invoke(() => this.#native.setManualBaselineJson(...this.#args())); }
  clearManualOverride(): Outcome { return invoke(() => this.#native.clearManualOverrideJson(...this.#args())); }
  clearGroup(group: string): Outcome { return invoke(() => this.#native.clearGroupJson(group, ...this.#args())); }
  replaceContext(slot: string, terms: readonly RuntimeTerm[]): Outcome { return invoke(() => this.#native.replaceContextJson(slot, JSON.stringify(terms), ...this.#args())); }
  clearContext(slot: string): Outcome { return invoke(() => this.#native.clearContextJson(slot, ...this.#args())); }
  resetLanguageLock(): Outcome { return invoke(() => this.#native.resetLanguageLockJson(...this.#args())); }
  retryRejectedSelection(): Outcome { return invoke(() => this.#native.retryRejectedSelectionJson(...this.#args())); }
  transportLost(epoch: bigint, kind: "disconnected" | "write_failed" | "backpressure_timeout" | "protocol_error", message?: string): Outcome { return invoke(() => this.#native.transportLostJson(epoch, kind, message, ...this.#args())); }
  restartConnection(): bigint { return nativeCall(() => this.#native.restartConnection()); }
  snapshot(): JsonObject { return invoke(() => this.#native.snapshotJson()); }
  explainLastDecision(): JsonObject { return invoke(() => this.#native.explainLastDecisionJson()); }
}

export function controlSink(tryEnqueue: (command: ControlCommand) => boolean, ready: () => boolean = () => true): ControlSink {
  return { readiness: () => ready() ? "ready" : "backpressured", submit: command => tryEnqueue(command) ? "accepted" : "definitely_not_sent" };
}
