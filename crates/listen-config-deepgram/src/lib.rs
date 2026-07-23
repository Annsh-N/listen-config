#![forbid(unsafe_code)]

//! Pure Raw Flux and Voice Agent artifact compilation from a validated policy.
//!
//! ```
//! use listen_config_core::{Compiler, Model, PolicyBuilder, ProviderKind};
//! use listen_config_deepgram::{compile_initial, InitialListenArtifact};
//!
//! let document = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn).build();
//! let policy = Compiler::new().compile(&document)?;
//! let InitialListenArtifact::RawFluxV2 { query_pairs } = compile_initial(&policy) else {
//!     unreachable!();
//! };
//! assert_eq!(query_pairs[0].value, "flux-general-en");
//! # Ok::<(), listen_config_core::CompilationFailure>(())
//! ```

use listen_config_core::{CanonicalListenConfig, CompiledPolicy, Model, ProviderKind};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "provider", rename_all = "snake_case")]
pub enum InitialListenArtifact {
    RawFluxV2 { query_pairs: Vec<QueryPair> },
    VoiceAgent { listen: VoiceAgentListen },
}

#[derive(Debug, Clone, Copy)]
pub enum InitialListenArtifactRef<'a> {
    RawFluxV2(&'a CanonicalListenConfig),
    VoiceAgent(VoiceAgentListenRef<'a>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryPair {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ControlArtifact {
    RawFlux(RawFluxConfigure),
    VoiceAgent(VoiceAgentUpdateListen),
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum ControlArtifactRef<'a> {
    RawFlux(RawFluxConfigureRef<'a>),
    VoiceAgent(VoiceAgentUpdateListenRef<'a>),
}

#[derive(Debug, Serialize)]
pub struct RawFluxConfigureRef<'a> {
    #[serde(rename = "type")]
    pub message_type: RawConfigureType,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thresholds: Option<ThresholdUpdate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keyterms: Option<&'a [String]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language_hints: Option<&'a [String]>,
}

#[derive(Debug, Serialize)]
pub struct VoiceAgentUpdateListenRef<'a> {
    #[serde(rename = "type")]
    pub message_type: VoiceAgentUpdateListenType,
    pub listen: VoiceAgentUpdateListenBodyRef<'a>,
}

#[derive(Debug, Serialize)]
pub struct VoiceAgentUpdateListenBodyRef<'a> {
    pub provider: VoiceAgentUpdateProviderRef<'a>,
}

#[derive(Debug, Serialize)]
pub struct VoiceAgentUpdateProviderRef<'a> {
    #[serde(rename = "type")]
    pub provider_type: DeepgramProviderType,
    pub version: VoiceAgentListenVersion,
    pub model: Model,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eot_threshold: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eager_eot_threshold: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eot_timeout_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keyterms: Option<&'a [String]>,
    pub language_hints: &'a [String],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawFluxConfigure {
    #[serde(rename = "type")]
    pub message_type: RawConfigureType,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thresholds: Option<ThresholdUpdate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keyterms: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language_hints: Option<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RawConfigureType {
    Configure,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ThresholdUpdate {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eot_threshold: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eager_eot_threshold: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eot_timeout_ms: Option<u32>,
}

impl ThresholdUpdate {
    fn is_empty(&self) -> bool {
        self.eot_threshold.is_none()
            && self.eager_eot_threshold.is_none()
            && self.eot_timeout_ms.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceAgentListen {
    pub provider: VoiceAgentListenProvider,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct VoiceAgentListenRef<'a> {
    pub provider: VoiceAgentListenProviderRef<'a>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct VoiceAgentListenProviderRef<'a> {
    #[serde(rename = "type")]
    pub provider_type: DeepgramProviderType,
    pub version: VoiceAgentListenVersion,
    pub model: Model,
    pub eot_threshold: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eager_eot_threshold: Option<f64>,
    pub eot_timeout_ms: u32,
    pub keyterms: &'a [String],
    pub language_hints: &'a [String],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceAgentListenProvider {
    #[serde(rename = "type")]
    pub provider_type: DeepgramProviderType,
    pub version: VoiceAgentListenVersion,
    pub model: Model,
    pub eot_threshold: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eager_eot_threshold: Option<f64>,
    pub eot_timeout_ms: u32,
    pub keyterms: Vec<String>,
    pub language_hints: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeepgramProviderType {
    Deepgram,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceAgentListenVersion {
    #[serde(rename = "v2")]
    V2,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceAgentUpdateListen {
    #[serde(rename = "type")]
    pub message_type: VoiceAgentUpdateListenType,
    pub listen: VoiceAgentUpdateListenBody,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceAgentUpdateListenType {
    UpdateListen,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceAgentUpdateListenBody {
    pub provider: VoiceAgentUpdateProvider,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VoiceAgentUpdateProvider {
    #[serde(rename = "type")]
    pub provider_type: DeepgramProviderType,
    pub version: VoiceAgentListenVersion,
    pub model: Model,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eot_threshold: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eager_eot_threshold: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eot_timeout_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keyterms: Option<Vec<String>>,
    pub language_hints: Vec<String>,
}

#[derive(Debug, Error, PartialEq)]
pub enum AdapterError {
    #[error("configuration model does not match the compiled session model")]
    ModelMismatch,
    #[error("eager EOT presence cannot change during a session")]
    EagerPresenceTransition,
}

#[derive(Debug, Error)]
pub enum WireEncodeError {
    #[error("provider control frame requires {actual} bytes, exceeding the {maximum}-byte limit")]
    FrameTooLarge { actual: usize, maximum: usize },
    #[error("failed to serialize provider control frame: {0}")]
    Serialize(#[from] serde_json::Error),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawFluxConnected {
    pub request_id: String,
    pub sequence_id: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawFluxThresholdState {
    pub eot_threshold: f64,
    #[serde(default)]
    pub eager_eot_threshold: Option<f64>,
    pub eot_timeout_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawFluxConfigureSuccess {
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub sequence_id: Option<u64>,
    pub thresholds: RawFluxThresholdState,
    #[serde(default)]
    pub keyterms: Vec<String>,
    #[serde(default)]
    pub language_hints: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawFluxConfigureFailure {
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub sequence_id: Option<u64>,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceAgentWarning {
    pub code: String,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderFatalError {
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

/// Provider messages that can change the runtime's view of listening state.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ProviderControlEvent {
    RawFluxConnected(RawFluxConnected),
    RawFluxConfigureSuccess(RawFluxConfigureSuccess),
    RawFluxConfigureFailure(RawFluxConfigureFailure),
    RawFluxFatal(ProviderFatalError),
    VoiceAgentSettingsApplied,
    VoiceAgentWelcome,
    VoiceAgentListenUpdated,
    VoiceAgentWarning(VoiceAgentWarning),
    VoiceAgentFatal(ProviderFatalError),
}

/// Borrowed provider control data for latency-sensitive dispatch.
#[derive(Debug, PartialEq)]
#[non_exhaustive]
pub enum ProviderControlEventRef<'a> {
    RawFluxConnected(RawFluxConnectedRef<'a>),
    RawFluxConfigureSuccess(RawFluxConfigureSuccessRef<'a>),
    RawFluxConfigureFailure(RawFluxConfigureFailureRef<'a>),
    RawFluxFatal(ProviderFatalErrorRef<'a>),
    VoiceAgentWelcome,
    VoiceAgentSettingsApplied,
    VoiceAgentListenUpdated,
    VoiceAgentWarning(VoiceAgentWarningRef<'a>),
    VoiceAgentFatal(ProviderFatalErrorRef<'a>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawFluxConnectedRef<'a> {
    pub request_id: &'a str,
    pub sequence_id: u64,
}

#[derive(Debug, PartialEq)]
pub struct RawFluxConfigureSuccessRef<'a> {
    pub request_id: Option<&'a str>,
    pub sequence_id: Option<u64>,
    pub thresholds: RawFluxThresholdState,
    pub keyterms: Vec<&'a str>,
    pub language_hints: Vec<&'a str>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct RawFluxConfigureFailureRef<'a> {
    pub request_id: Option<&'a str>,
    pub sequence_id: Option<u64>,
    pub code: Option<&'a str>,
    pub description: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceAgentWarningRef<'a> {
    pub code: &'a str,
    pub description: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderFatalErrorRef<'a> {
    pub code: Option<&'a str>,
    pub description: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum RawFluxTurnEvent {
    Update,
    StartOfTurn,
    EagerEndOfTurn,
    TurnResumed,
    EndOfTurn,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawFluxTurnSignal {
    pub sequence_id: u64,
    pub turn_index: u64,
    pub event: RawFluxTurnEvent,
    pub transcript: String,
    pub languages: Vec<String>,
    pub word_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversationRole {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceAgentConversationSignal {
    pub role: ConversationRole,
    pub content: String,
    pub languages: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ProviderSignalEvent {
    RawFluxTurn(RawFluxTurnSignal),
    VoiceAgentConversation(VoiceAgentConversationSignal),
    VoiceAgentUserStartedSpeaking,
}

#[derive(Debug, PartialEq)]
#[non_exhaustive]
pub enum ProviderSignalEventRef<'a> {
    RawFluxTurn(RawFluxTurnSignalRef<'a>),
    VoiceAgentConversation(VoiceAgentConversationSignalRef<'a>),
    VoiceAgentUserStartedSpeaking,
}

#[derive(Debug, PartialEq)]
pub struct RawFluxTurnSignalRef<'a> {
    pub sequence_id: u64,
    pub turn_index: u64,
    pub event: RawFluxTurnEvent,
    pub transcript: &'a str,
    pub languages: Vec<&'a str>,
    pub word_count: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub struct VoiceAgentConversationSignalRef<'a> {
    pub role: ConversationRole,
    pub content: &'a str,
    pub languages: Vec<&'a str>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DeepgramInbound {
    Control(ProviderControlEvent),
    Signal(ProviderSignalEvent),
    Other,
}

#[derive(Debug, PartialEq)]
pub enum DeepgramInboundRef<'a> {
    Control(ProviderControlEventRef<'a>),
    Signal(ProviderSignalEventRef<'a>),
    Other,
}

#[derive(Debug, Error)]
pub enum ControlEventParseError {
    #[error("provider message is not valid JSON: {0}")]
    InvalidJson(#[source] serde_json::Error),
    #[error("provider message is valid JSON but not a message object: {0}")]
    InvalidEnvelope(#[source] serde_json::Error),
    #[error("malformed {message_type} provider message: {source}")]
    MalformedKnownMessage {
        message_type: String,
        #[source]
        source: serde_json::Error,
    },
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum RawFluxInboundWire<'a> {
    Connected {
        #[serde(borrow)]
        request_id: &'a str,
        sequence_id: u64,
    },
    ConfigureSuccess {
        #[serde(default, borrow)]
        request_id: Option<&'a str>,
        #[serde(default)]
        sequence_id: Option<u64>,
        thresholds: RawFluxThresholdState,
        #[serde(default, borrow)]
        keyterms: Vec<&'a str>,
        #[serde(default, borrow)]
        language_hints: Vec<&'a str>,
    },
    ConfigureFailure {
        #[serde(default, borrow)]
        request_id: Option<&'a str>,
        #[serde(default)]
        sequence_id: Option<u64>,
        #[serde(default, borrow)]
        code: Option<&'a str>,
        #[serde(default, borrow)]
        description: Option<&'a str>,
    },
    Error {
        #[serde(default, borrow)]
        code: Option<&'a str>,
        #[serde(default, borrow)]
        description: Option<&'a str>,
    },
    TurnInfo {
        sequence_id: u64,
        turn_index: u64,
        event: RawFluxTurnEvent,
        #[serde(default, borrow)]
        transcript: &'a str,
        #[serde(default, borrow)]
        languages: Vec<&'a str>,
        #[serde(default)]
        words: Vec<serde::de::IgnoredAny>,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum VoiceAgentInboundWire<'a> {
    Welcome,
    SettingsApplied,
    ListenUpdated,
    Warning {
        #[serde(borrow)]
        code: &'a str,
        #[serde(default, borrow)]
        description: Option<&'a str>,
    },
    Error {
        #[serde(default, borrow)]
        code: Option<&'a str>,
        #[serde(default, borrow)]
        description: Option<&'a str>,
    },
    ConversationText {
        role: ConversationRole,
        #[serde(borrow)]
        content: &'a str,
        #[serde(default, borrow)]
        languages: Vec<&'a str>,
    },
    UserStartedSpeaking,
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct MessageTypeRef<'a> {
    #[serde(rename = "type", borrow)]
    message_type: Option<&'a str>,
}

/// Parses only provider control messages relevant to Listen Config.
///
/// Transcript, audio, and other application-owned messages return `Ok(None)`.
pub fn parse_control_event(
    provider: ProviderKind,
    json: &str,
) -> Result<Option<ProviderControlEvent>, ControlEventParseError> {
    let envelope: MessageTypeRef<'_> =
        serde_json::from_str(json).map_err(ControlEventParseError::InvalidJson)?;
    if matches!(
        (provider, envelope.message_type),
        (ProviderKind::RawFluxV2, Some("TurnInfo"))
            | (
                ProviderKind::VoiceAgent,
                Some("ConversationText" | "UserStartedSpeaking")
            )
    ) {
        return Ok(None);
    }
    Ok(match parse_inbound(provider, json)? {
        DeepgramInbound::Control(event) => Some(event),
        DeepgramInbound::Signal(_) | DeepgramInbound::Other => None,
    })
}

/// Parses a Deepgram JSON message once and classifies Listen Config control and trigger signals.
pub fn parse_inbound(
    provider: ProviderKind,
    json: &str,
) -> Result<DeepgramInbound, ControlEventParseError> {
    Ok(parse_inbound_ref(provider, json)?.into_owned())
}

/// Parses and classifies a provider text frame without copying string fields.
pub fn parse_inbound_ref<'a>(
    provider: ProviderKind,
    json: &'a str,
) -> Result<DeepgramInboundRef<'a>, ControlEventParseError> {
    let result = match provider {
        ProviderKind::RawFluxV2 => {
            let wire = decode_tagged::<RawFluxInboundWire<'a>>(json, "Raw Flux")?;
            match wire {
                RawFluxInboundWire::Connected {
                    request_id,
                    sequence_id,
                } => DeepgramInboundRef::Control(ProviderControlEventRef::RawFluxConnected(
                    RawFluxConnectedRef {
                        request_id,
                        sequence_id,
                    },
                )),
                RawFluxInboundWire::ConfigureSuccess {
                    request_id,
                    sequence_id,
                    thresholds,
                    keyterms,
                    language_hints,
                } => DeepgramInboundRef::Control(ProviderControlEventRef::RawFluxConfigureSuccess(
                    RawFluxConfigureSuccessRef {
                        request_id,
                        sequence_id,
                        thresholds,
                        keyterms,
                        language_hints,
                    },
                )),
                RawFluxInboundWire::ConfigureFailure {
                    request_id,
                    sequence_id,
                    code,
                    description,
                } => DeepgramInboundRef::Control(ProviderControlEventRef::RawFluxConfigureFailure(
                    RawFluxConfigureFailureRef {
                        request_id,
                        sequence_id,
                        code,
                        description,
                    },
                )),
                RawFluxInboundWire::Error { code, description } => {
                    DeepgramInboundRef::Control(ProviderControlEventRef::RawFluxFatal(
                        ProviderFatalErrorRef { code, description },
                    ))
                }
                RawFluxInboundWire::TurnInfo {
                    sequence_id,
                    turn_index,
                    event,
                    transcript,
                    languages,
                    words,
                } => DeepgramInboundRef::Signal(ProviderSignalEventRef::RawFluxTurn(
                    RawFluxTurnSignalRef {
                        sequence_id,
                        turn_index,
                        event,
                        transcript,
                        languages,
                        word_count: words.len(),
                    },
                )),
                RawFluxInboundWire::Other => DeepgramInboundRef::Other,
            }
        }
        ProviderKind::VoiceAgent => {
            let wire = decode_tagged::<VoiceAgentInboundWire<'a>>(json, "Voice Agent")?;
            match wire {
                VoiceAgentInboundWire::Welcome => {
                    DeepgramInboundRef::Control(ProviderControlEventRef::VoiceAgentWelcome)
                }
                VoiceAgentInboundWire::SettingsApplied => {
                    DeepgramInboundRef::Control(ProviderControlEventRef::VoiceAgentSettingsApplied)
                }
                VoiceAgentInboundWire::ListenUpdated => {
                    DeepgramInboundRef::Control(ProviderControlEventRef::VoiceAgentListenUpdated)
                }
                VoiceAgentInboundWire::Warning { code, description } => {
                    DeepgramInboundRef::Control(ProviderControlEventRef::VoiceAgentWarning(
                        VoiceAgentWarningRef { code, description },
                    ))
                }
                VoiceAgentInboundWire::Error { code, description } => {
                    DeepgramInboundRef::Control(ProviderControlEventRef::VoiceAgentFatal(
                        ProviderFatalErrorRef { code, description },
                    ))
                }
                VoiceAgentInboundWire::ConversationText {
                    role,
                    content,
                    languages,
                } => DeepgramInboundRef::Signal(ProviderSignalEventRef::VoiceAgentConversation(
                    VoiceAgentConversationSignalRef {
                        role,
                        content,
                        languages,
                    },
                )),
                VoiceAgentInboundWire::UserStartedSpeaking => DeepgramInboundRef::Signal(
                    ProviderSignalEventRef::VoiceAgentUserStartedSpeaking,
                ),
                VoiceAgentInboundWire::Other => DeepgramInboundRef::Other,
            }
        }
    };
    Ok(result)
}

fn decode_tagged<'a, T>(json: &'a str, provider: &str) -> Result<T, ControlEventParseError>
where
    T: Deserialize<'a>,
{
    serde_json::from_str(json).map_err(|source| {
        if source.is_syntax() || source.is_eof() {
            ControlEventParseError::InvalidJson(source)
        } else {
            ControlEventParseError::MalformedKnownMessage {
                message_type: provider.to_owned(),
                source,
            }
        }
    })
}

impl DeepgramInboundRef<'_> {
    fn into_owned(self) -> DeepgramInbound {
        match self {
            Self::Control(event) => DeepgramInbound::Control(event.into_owned()),
            Self::Signal(event) => DeepgramInbound::Signal(event.into_owned()),
            Self::Other => DeepgramInbound::Other,
        }
    }
}

impl ProviderControlEventRef<'_> {
    pub fn into_owned(self) -> ProviderControlEvent {
        match self {
            Self::RawFluxConnected(value) => {
                ProviderControlEvent::RawFluxConnected(RawFluxConnected {
                    request_id: value.request_id.to_owned(),
                    sequence_id: value.sequence_id,
                })
            }
            Self::RawFluxConfigureSuccess(value) => {
                ProviderControlEvent::RawFluxConfigureSuccess(RawFluxConfigureSuccess {
                    request_id: value.request_id.map(str::to_owned),
                    sequence_id: value.sequence_id,
                    thresholds: value.thresholds,
                    keyterms: value.keyterms.into_iter().map(str::to_owned).collect(),
                    language_hints: value
                        .language_hints
                        .into_iter()
                        .map(str::to_owned)
                        .collect(),
                })
            }
            Self::RawFluxConfigureFailure(value) => {
                ProviderControlEvent::RawFluxConfigureFailure(RawFluxConfigureFailure {
                    request_id: value.request_id.map(str::to_owned),
                    sequence_id: value.sequence_id,
                    code: value.code.map(str::to_owned),
                    description: value.description.map(str::to_owned),
                })
            }
            Self::RawFluxFatal(value) => ProviderControlEvent::RawFluxFatal(ProviderFatalError {
                code: value.code.map(str::to_owned),
                description: value.description.map(str::to_owned),
            }),
            Self::VoiceAgentWelcome => ProviderControlEvent::VoiceAgentWelcome,
            Self::VoiceAgentSettingsApplied => ProviderControlEvent::VoiceAgentSettingsApplied,
            Self::VoiceAgentListenUpdated => ProviderControlEvent::VoiceAgentListenUpdated,
            Self::VoiceAgentWarning(value) => {
                ProviderControlEvent::VoiceAgentWarning(VoiceAgentWarning {
                    code: value.code.to_owned(),
                    description: value.description.map(str::to_owned),
                })
            }
            Self::VoiceAgentFatal(value) => {
                ProviderControlEvent::VoiceAgentFatal(ProviderFatalError {
                    code: value.code.map(str::to_owned),
                    description: value.description.map(str::to_owned),
                })
            }
        }
    }
}

impl ProviderSignalEventRef<'_> {
    pub fn into_owned(self) -> ProviderSignalEvent {
        match self {
            Self::RawFluxTurn(value) => ProviderSignalEvent::RawFluxTurn(RawFluxTurnSignal {
                sequence_id: value.sequence_id,
                turn_index: value.turn_index,
                event: value.event,
                transcript: value.transcript.to_owned(),
                languages: value.languages.into_iter().map(str::to_owned).collect(),
                word_count: value.word_count,
            }),
            Self::VoiceAgentConversation(value) => {
                ProviderSignalEvent::VoiceAgentConversation(VoiceAgentConversationSignal {
                    role: value.role,
                    content: value.content.to_owned(),
                    languages: value.languages.into_iter().map(str::to_owned).collect(),
                })
            }
            Self::VoiceAgentUserStartedSpeaking => {
                ProviderSignalEvent::VoiceAgentUserStartedSpeaking
            }
        }
    }
}

pub fn compile_initial(policy: &CompiledPolicy) -> InitialListenArtifact {
    match policy.provider {
        ProviderKind::RawFluxV2 => InitialListenArtifact::RawFluxV2 {
            query_pairs: raw_initial_pairs(&policy.baseline),
        },
        ProviderKind::VoiceAgent => InitialListenArtifact::VoiceAgent {
            listen: voice_initial_listen(&policy.baseline),
        },
    }
}

pub fn compile_initial_ref<'a>(
    policy: &CompiledPolicy,
    desired: &'a CanonicalListenConfig,
) -> Result<InitialListenArtifactRef<'a>, AdapterError> {
    validate_configs(policy, desired, desired)?;
    Ok(match policy.provider {
        ProviderKind::RawFluxV2 => InitialListenArtifactRef::RawFluxV2(desired),
        ProviderKind::VoiceAgent => {
            InitialListenArtifactRef::VoiceAgent(voice_initial_listen_ref(desired))
        }
    })
}

/// Compiles initial connection settings for a baseline or phase configuration.
pub fn compile_initial_for(
    policy: &CompiledPolicy,
    desired: &CanonicalListenConfig,
) -> Result<InitialListenArtifact, AdapterError> {
    if desired.model != policy.model {
        return Err(AdapterError::ModelMismatch);
    }
    if policy.baseline.eager_eot_threshold.is_some() != desired.eager_eot_threshold.is_some() {
        return Err(AdapterError::EagerPresenceTransition);
    }
    Ok(match policy.provider {
        ProviderKind::RawFluxV2 => InitialListenArtifact::RawFluxV2 {
            query_pairs: raw_initial_pairs(desired),
        },
        ProviderKind::VoiceAgent => InitialListenArtifact::VoiceAgent {
            listen: voice_initial_listen(desired),
        },
    })
}

pub fn compile_transition(
    policy: &CompiledPolicy,
    current: &CanonicalListenConfig,
    desired: &CanonicalListenConfig,
) -> Result<Option<ControlArtifact>, AdapterError> {
    Ok(compile_transition_ref(policy, current, desired)?.map(ControlArtifactRef::into_owned))
}

pub fn compile_transition_ref<'a>(
    policy: &CompiledPolicy,
    current: &CanonicalListenConfig,
    desired: &'a CanonicalListenConfig,
) -> Result<Option<ControlArtifactRef<'a>>, AdapterError> {
    validate_configs(policy, current, desired)?;
    if current == desired {
        return Ok(None);
    }

    let eot_threshold =
        (current.eot_threshold != desired.eot_threshold).then_some(desired.eot_threshold);
    let eager_eot_threshold = (current.eager_eot_threshold != desired.eager_eot_threshold)
        .then_some(desired.eager_eot_threshold)
        .flatten();
    let eot_timeout_ms =
        (current.eot_timeout_ms != desired.eot_timeout_ms).then_some(desired.eot_timeout_ms);
    let keyterms = (current.keyterms != desired.keyterms).then_some(desired.keyterms.as_slice());

    Ok(Some(match policy.provider {
        ProviderKind::RawFluxV2 => {
            let thresholds = ThresholdUpdate {
                eot_threshold,
                eager_eot_threshold,
                eot_timeout_ms,
            };
            ControlArtifactRef::RawFlux(RawFluxConfigureRef {
                message_type: RawConfigureType::Configure,
                thresholds: (!thresholds.is_empty()).then_some(thresholds),
                keyterms,
                language_hints: (current.language_hints != desired.language_hints)
                    .then_some(desired.language_hints.as_slice()),
            })
        }
        ProviderKind::VoiceAgent => ControlArtifactRef::VoiceAgent(VoiceAgentUpdateListenRef {
            message_type: VoiceAgentUpdateListenType::UpdateListen,
            listen: VoiceAgentUpdateListenBodyRef {
                provider: VoiceAgentUpdateProviderRef {
                    provider_type: DeepgramProviderType::Deepgram,
                    version: VoiceAgentListenVersion::V2,
                    model: policy.model,
                    eot_threshold,
                    eager_eot_threshold,
                    eot_timeout_ms,
                    keyterms,
                    language_hints: desired.language_hints.as_slice(),
                },
            },
        }),
    }))
}

pub fn encode_control_json(
    artifact: &ControlArtifactRef<'_>,
    buffer: &mut Vec<u8>,
    maximum: usize,
) -> Result<(), WireEncodeError> {
    encode_json_bounded(artifact, buffer, maximum)
}

pub fn encode_voice_agent_listen_json(
    listen: &VoiceAgentListenRef<'_>,
    buffer: &mut Vec<u8>,
    maximum: usize,
) -> Result<(), WireEncodeError> {
    encode_json_bounded(listen, buffer, maximum)
}

fn encode_json_bounded(
    value: &impl Serialize,
    buffer: &mut Vec<u8>,
    maximum: usize,
) -> Result<(), WireEncodeError> {
    buffer.clear();
    let mut writer = BoundedBuffer {
        buffer,
        maximum,
        actual: 0,
    };
    serde_json::to_writer(&mut writer, value)?;
    if writer.actual > maximum {
        let actual = writer.actual;
        writer.buffer.clear();
        return Err(WireEncodeError::FrameTooLarge { actual, maximum });
    }
    Ok(())
}

struct BoundedBuffer<'a> {
    buffer: &'a mut Vec<u8>,
    maximum: usize,
    actual: usize,
}

impl std::io::Write for BoundedBuffer<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.actual = self.actual.saturating_add(bytes.len());
        let remaining = self.maximum.saturating_sub(self.buffer.len());
        self.buffer
            .extend_from_slice(&bytes[..bytes.len().min(remaining)]);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn validate_configs(
    policy: &CompiledPolicy,
    current: &CanonicalListenConfig,
    desired: &CanonicalListenConfig,
) -> Result<(), AdapterError> {
    if current.model != policy.model || desired.model != policy.model {
        return Err(AdapterError::ModelMismatch);
    }
    if current.eager_eot_threshold.is_some() != desired.eager_eot_threshold.is_some() {
        return Err(AdapterError::EagerPresenceTransition);
    }
    Ok(())
}

impl ControlArtifactRef<'_> {
    fn into_owned(self) -> ControlArtifact {
        match self {
            Self::RawFlux(value) => ControlArtifact::RawFlux(RawFluxConfigure {
                message_type: value.message_type,
                thresholds: value.thresholds,
                keyterms: value.keyterms.map(<[String]>::to_vec),
                language_hints: value.language_hints.map(<[String]>::to_vec),
            }),
            Self::VoiceAgent(value) => {
                let provider = value.listen.provider;
                ControlArtifact::VoiceAgent(VoiceAgentUpdateListen {
                    message_type: value.message_type,
                    listen: VoiceAgentUpdateListenBody {
                        provider: VoiceAgentUpdateProvider {
                            provider_type: provider.provider_type,
                            version: provider.version,
                            model: provider.model,
                            eot_threshold: provider.eot_threshold,
                            eager_eot_threshold: provider.eager_eot_threshold,
                            eot_timeout_ms: provider.eot_timeout_ms,
                            keyterms: provider.keyterms.map(<[String]>::to_vec),
                            language_hints: provider.language_hints.to_vec(),
                        },
                    },
                })
            }
        }
    }
}

fn raw_initial_pairs(config: &CanonicalListenConfig) -> Vec<QueryPair> {
    let mut pairs = vec![
        pair("model", config.model.as_str()),
        pair("eot_threshold", config.eot_threshold.to_string()),
    ];
    if let Some(eager) = config.eager_eot_threshold {
        pairs.push(pair("eager_eot_threshold", eager.to_string()));
    }
    pairs.push(pair("eot_timeout_ms", config.eot_timeout_ms.to_string()));
    for keyterm in &config.keyterms {
        pairs.push(pair("keyterm", keyterm));
    }
    for hint in &config.language_hints {
        pairs.push(pair("language_hint", hint));
    }
    pairs
}

fn pair(name: impl Into<String>, value: impl Into<String>) -> QueryPair {
    QueryPair {
        name: name.into(),
        value: value.into(),
    }
}

fn voice_initial_listen(config: &CanonicalListenConfig) -> VoiceAgentListen {
    VoiceAgentListen {
        provider: VoiceAgentListenProvider {
            provider_type: DeepgramProviderType::Deepgram,
            version: VoiceAgentListenVersion::V2,
            model: config.model,
            eot_threshold: config.eot_threshold,
            eager_eot_threshold: config.eager_eot_threshold,
            eot_timeout_ms: config.eot_timeout_ms,
            keyterms: config.keyterms.clone(),
            language_hints: config.language_hints.clone(),
        },
    }
}

fn voice_initial_listen_ref(config: &CanonicalListenConfig) -> VoiceAgentListenRef<'_> {
    VoiceAgentListenRef {
        provider: VoiceAgentListenProviderRef {
            provider_type: DeepgramProviderType::Deepgram,
            version: VoiceAgentListenVersion::V2,
            model: config.model,
            eot_threshold: config.eot_threshold,
            eager_eot_threshold: config.eager_eot_threshold,
            eot_timeout_ms: config.eot_timeout_ms,
            keyterms: &config.keyterms,
            language_hints: &config.language_hints,
        },
    }
}

#[cfg(test)]
mod tests {
    use listen_config_core::{
        Compiler, LanguagePolicy, Model, PhaseBuilder, PolicyBuilder, ProviderKind,
        VocabularyBuilder,
    };
    use serde_json::json;

    use super::*;

    fn compiled(provider: ProviderKind) -> CompiledPolicy {
        let document = PolicyBuilder::new(provider, Model::FluxGeneralMulti)
            .baseline_languages(LanguagePolicy::Expected {
                hints: vec!["en".to_owned(), "es".to_owned()],
            })
            .baseline_vocabulary(VocabularyBuilder::new().add_term("Acme").build())
            .phase(
                "careful",
                PhaseBuilder::new()
                    .profile("deepgram/high-reliability")
                    .vocabulary(VocabularyBuilder::new().add_term("account number").build())
                    .build(),
            )
            .build();
        Compiler::new().compile(&document).unwrap()
    }

    #[test]
    fn raw_initial_configuration_is_stable_query_pairs() {
        let policy = compiled(ProviderKind::RawFluxV2);
        let InitialListenArtifact::RawFluxV2 { query_pairs } = compile_initial(&policy) else {
            panic!("expected raw Flux artifact");
        };
        assert_eq!(query_pairs[0], pair("model", "flux-general-multi"));
        assert_eq!(query_pairs[1], pair("eot_threshold", "0.7"));
        assert!(query_pairs.contains(&pair("keyterm", "Acme")));
        assert!(query_pairs.contains(&pair("language_hint", "es")));
    }

    #[test]
    fn raw_transition_uses_nested_thresholds_and_complete_keyterms() {
        let policy = compiled(ProviderKind::RawFluxV2);
        let desired = &policy.phase("careful").unwrap().desired;
        let artifact = compile_transition(&policy, &policy.baseline, desired)
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::to_value(artifact).unwrap(),
            json!({
                "type": "Configure",
                "thresholds": {"eot_threshold": 0.85, "eot_timeout_ms": 8000},
                "keyterms": ["Acme", "account number"]
            })
        );
    }

    #[test]
    fn voice_initial_is_only_the_listen_fragment() {
        let policy = compiled(ProviderKind::VoiceAgent);
        let InitialListenArtifact::VoiceAgent { listen } = compile_initial(&policy) else {
            panic!("expected Voice Agent artifact");
        };
        assert_eq!(
            serde_json::to_value(listen).unwrap(),
            json!({
                "provider": {
                    "type": "deepgram",
                    "version": "v2",
                    "model": "flux-general-multi",
                    "eot_threshold": 0.7,
                    "eot_timeout_ms": 5000,
                    "keyterms": ["Acme"],
                    "language_hints": ["en", "es"]
                }
            })
        );
    }

    #[test]
    fn voice_update_always_preserves_language_hints() {
        let policy = compiled(ProviderKind::VoiceAgent);
        let desired = &policy.phase("careful").unwrap().desired;
        let artifact = compile_transition(&policy, &policy.baseline, desired)
            .unwrap()
            .unwrap();
        let value = serde_json::to_value(artifact).unwrap();
        assert_eq!(
            value["listen"]["provider"]["language_hints"],
            json!(["en", "es"])
        );
    }

    #[test]
    fn raw_update_sends_empty_language_list_to_clear_hints() {
        let policy = compiled(ProviderKind::RawFluxV2);
        let mut desired = policy.baseline.clone();
        desired.language_hints.clear();
        let artifact = compile_transition(&policy, &policy.baseline, &desired)
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::to_value(artifact).unwrap()["language_hints"],
            json!([])
        );
    }

    #[test]
    fn rejects_model_changes() {
        let policy = compiled(ProviderKind::RawFluxV2);
        let mut desired = policy.baseline.clone();
        desired.model = Model::FluxGeneralEn;
        assert_eq!(
            compile_transition(&policy, &policy.baseline, &desired),
            Err(AdapterError::ModelMismatch)
        );
    }

    #[test]
    fn unchanged_configuration_produces_no_message() {
        let policy = compiled(ProviderKind::VoiceAgent);
        assert_eq!(
            compile_transition(&policy, &policy.baseline, &policy.baseline).unwrap(),
            None
        );
    }

    #[test]
    fn initial_configuration_can_target_a_compiled_phase() {
        let policy = compiled(ProviderKind::RawFluxV2);
        let desired = &policy.phase("careful").unwrap().desired;
        let InitialListenArtifact::RawFluxV2 { query_pairs } =
            compile_initial_for(&policy, desired).unwrap()
        else {
            panic!("expected raw Flux artifact");
        };
        assert!(query_pairs.contains(&pair("eot_threshold", "0.85")));
        assert!(query_pairs.contains(&pair("eot_timeout_ms", "8000")));
    }

    #[test]
    fn parses_raw_flux_control_events_and_ignores_transcripts() {
        let connected = parse_control_event(
            ProviderKind::RawFluxV2,
            r#"{"type":"Connected","request_id":"request","sequence_id":0}"#,
        )
        .unwrap();
        assert!(matches!(
            connected,
            Some(ProviderControlEvent::RawFluxConnected(RawFluxConnected {
                sequence_id: 0,
                ..
            }))
        ));

        let success = parse_control_event(
            ProviderKind::RawFluxV2,
            r#"{
                "type":"ConfigureSuccess",
                "request_id":"request",
                "sequence_id":2,
                "thresholds":{
                    "eager_eot_threshold":0.4,
                    "eot_threshold":0.7,
                    "eot_timeout_ms":6000
                },
                "keyterms":["apple"],
                "language_hints":["en"]
            }"#,
        )
        .unwrap();
        assert!(matches!(
            success,
            Some(ProviderControlEvent::RawFluxConfigureSuccess(
                RawFluxConfigureSuccess {
                    sequence_id: Some(2),
                    ..
                }
            ))
        ));

        assert_eq!(
            parse_control_event(
                ProviderKind::RawFluxV2,
                r#"{"type":"TurnInfo","transcript":"hello"}"#,
            )
            .unwrap(),
            None
        );
    }

    #[test]
    fn parses_voice_agent_acknowledgements_and_update_rejection() {
        assert_eq!(
            parse_control_event(ProviderKind::VoiceAgent, r#"{"type":"SettingsApplied"}"#).unwrap(),
            Some(ProviderControlEvent::VoiceAgentSettingsApplied)
        );
        assert_eq!(
            parse_control_event(ProviderKind::VoiceAgent, r#"{"type":"ListenUpdated"}"#).unwrap(),
            Some(ProviderControlEvent::VoiceAgentListenUpdated)
        );
        assert!(matches!(
            parse_control_event(
                ProviderKind::VoiceAgent,
                r#"{
                    "type":"Warning",
                    "code":"UPDATE_LISTEN_UNSUPPORTED_FIELDS_CHANGED",
                    "description":"model cannot change"
                }"#,
            )
            .unwrap(),
            Some(ProviderControlEvent::VoiceAgentWarning(VoiceAgentWarning { code, .. }))
                if code == "UPDATE_LISTEN_UNSUPPORTED_FIELDS_CHANGED"
        ));
    }

    #[test]
    fn malformed_known_control_messages_are_errors_without_panicking() {
        assert!(matches!(
            parse_control_event(
                ProviderKind::RawFluxV2,
                r#"{"type":"ConfigureSuccess","thresholds":{}}"#,
            ),
            Err(ControlEventParseError::MalformedKnownMessage { .. })
        ));
        assert!(matches!(
            parse_control_event(ProviderKind::VoiceAgent, "not json"),
            Err(ControlEventParseError::InvalidJson(_))
        ));
    }

    #[test]
    fn unified_parser_classifies_flux_and_voice_agent_signals() {
        let flux = parse_inbound(
            ProviderKind::RawFluxV2,
            r#"{
                "type":"TurnInfo",
                "sequence_id":11,
                "turn_index":2,
                "event":"EndOfTurn",
                "transcript":"hola",
                "languages":["es"],
                "words":[{"word":"hola"}]
            }"#,
        )
        .unwrap();
        assert!(matches!(
            flux,
            DeepgramInbound::Signal(ProviderSignalEvent::RawFluxTurn(RawFluxTurnSignal {
                event: RawFluxTurnEvent::EndOfTurn,
                word_count: 1,
                ..
            }))
        ));

        let voice = parse_inbound(
            ProviderKind::VoiceAgent,
            r#"{
                "type":"ConversationText",
                "role":"user",
                "content":"hola",
                "languages":["es"]
            }"#,
        )
        .unwrap();
        assert!(matches!(
            voice,
            DeepgramInbound::Signal(ProviderSignalEvent::VoiceAgentConversation(
                VoiceAgentConversationSignal {
                    role: ConversationRole::User,
                    ..
                }
            ))
        ));
    }

    #[test]
    fn borrowed_parser_returns_views_into_the_input_frame_and_classifies_welcome() {
        let json = r#"{
            "type":"ConversationText",
            "role":"user",
            "content":"borrowed transcript",
            "languages":["en"]
        }"#;
        let inbound = parse_inbound_ref(ProviderKind::VoiceAgent, json).unwrap();
        let DeepgramInboundRef::Signal(ProviderSignalEventRef::VoiceAgentConversation(signal)) =
            inbound
        else {
            panic!("expected borrowed conversation signal");
        };
        assert_eq!(signal.content, "borrowed transcript");
        assert!(signal.content.as_ptr() >= json.as_ptr());
        assert!(signal.content.as_ptr() < json.as_ptr().wrapping_add(json.len()));
        assert_eq!(
            parse_inbound_ref(ProviderKind::VoiceAgent, r#"{"type":"Welcome"}"#).unwrap(),
            DeepgramInboundRef::Control(ProviderControlEventRef::VoiceAgentWelcome)
        );
    }

    #[test]
    fn borrowed_transition_encoding_matches_owned_wire_and_enforces_limit() {
        let policy = compiled(ProviderKind::RawFluxV2);
        let desired = &policy.phases[0].desired;
        let borrowed = compile_transition_ref(&policy, &policy.baseline, desired)
            .unwrap()
            .unwrap();
        let owned = compile_transition(&policy, &policy.baseline, desired)
            .unwrap()
            .unwrap();
        let mut buffer = Vec::new();
        encode_control_json(&borrowed, &mut buffer, 64 * 1024).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&buffer).unwrap(),
            serde_json::to_value(owned).unwrap()
        );
        assert!(matches!(
            encode_control_json(&borrowed, &mut buffer, 8),
            Err(WireEncodeError::FrameTooLarge { .. })
        ));
        assert!(buffer.is_empty());
    }

    #[test]
    fn voice_listen_encoding_enforces_frame_limit() {
        let policy = compiled(ProviderKind::VoiceAgent);
        let InitialListenArtifactRef::VoiceAgent(listen) =
            compile_initial_ref(&policy, &policy.baseline).unwrap()
        else {
            unreachable!()
        };
        let mut buffer = Vec::new();
        encode_voice_agent_listen_json(&listen, &mut buffer, 64 * 1024).unwrap();
        assert!(!buffer.is_empty());
        assert!(matches!(
            encode_voice_agent_listen_json(&listen, &mut buffer, 8),
            Err(WireEncodeError::FrameTooLarge { .. })
        ));
        assert!(buffer.is_empty());
    }
}
