#![forbid(unsafe_code)]

//! Pure Raw Flux and Voice Agent artifact compilation from a validated policy.
//!
//! ```
//! use callphase_core::{Compiler, Model, PolicyBuilder, ProviderKind};
//! use callphase_deepgram::{compile_initial, InitialListenArtifact};
//!
//! let document = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn).build();
//! let policy = Compiler::new().compile(&document)?;
//! let InitialListenArtifact::RawFluxV2 { query_pairs } = compile_initial(&policy) else {
//!     unreachable!();
//! };
//! assert_eq!(query_pairs[0].value, "flux-general-en");
//! # Ok::<(), callphase_core::CompilationFailure>(())
//! ```

use callphase_core::{CanonicalListenConfig, CompiledPolicy, Model, ProviderKind};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "provider", rename_all = "snake_case")]
pub enum InitialListenArtifact {
    RawFluxV2 { query_pairs: Vec<QueryPair> },
    VoiceAgent { listen: VoiceAgentListen },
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
    VoiceAgentListenUpdated,
    VoiceAgentWarning(VoiceAgentWarning),
    VoiceAgentFatal(ProviderFatalError),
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

#[derive(Debug, Clone, PartialEq)]
pub enum DeepgramInbound {
    Control(ProviderControlEvent),
    Signal(ProviderSignalEvent),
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
struct MessageEnvelope {
    #[serde(rename = "type")]
    message_type: Option<String>,
}

#[derive(Deserialize)]
struct RawConnectedWire {
    request_id: String,
    sequence_id: u64,
}

#[derive(Deserialize)]
struct RawConfigureSuccessWire {
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    sequence_id: Option<u64>,
    thresholds: RawFluxThresholdState,
    #[serde(default)]
    keyterms: Vec<String>,
    #[serde(default)]
    language_hints: Vec<String>,
}

#[derive(Deserialize)]
struct RawConfigureFailureWire {
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    sequence_id: Option<u64>,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Deserialize)]
struct VoiceWarningWire {
    code: String,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Deserialize)]
struct FatalErrorWire {
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Deserialize)]
struct RawTurnInfoWire {
    sequence_id: u64,
    turn_index: u64,
    event: RawFluxTurnEvent,
    #[serde(default)]
    transcript: String,
    #[serde(default)]
    languages: Vec<String>,
    #[serde(default)]
    words: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct VoiceConversationWire {
    role: ConversationRole,
    content: String,
    #[serde(default)]
    languages: Vec<String>,
}

/// Parses only provider control messages relevant to CallPhase.
///
/// Transcript, audio, and other application-owned messages return `Ok(None)`.
pub fn parse_control_event(
    provider: ProviderKind,
    json: &str,
) -> Result<Option<ProviderControlEvent>, ControlEventParseError> {
    let envelope: MessageEnvelope =
        serde_json::from_str(json).map_err(ControlEventParseError::InvalidJson)?;
    if matches!(
        (provider, envelope.message_type.as_deref()),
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

/// Parses a Deepgram JSON message once and classifies CallPhase control and trigger signals.
pub fn parse_inbound(
    provider: ProviderKind,
    json: &str,
) -> Result<DeepgramInbound, ControlEventParseError> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(ControlEventParseError::InvalidJson)?;
    let envelope: MessageEnvelope =
        serde_json::from_value(value.clone()).map_err(ControlEventParseError::InvalidEnvelope)?;
    let Some(message_type) = envelope.message_type else {
        return Ok(DeepgramInbound::Other);
    };

    macro_rules! decode {
        ($wire:ty) => {
            serde_json::from_value::<$wire>(value).map_err(|source| {
                ControlEventParseError::MalformedKnownMessage {
                    message_type: message_type.clone(),
                    source,
                }
            })?
        };
    }

    let event = match (provider, message_type.as_str()) {
        (ProviderKind::RawFluxV2, "Connected") => {
            let wire = decode!(RawConnectedWire);
            ProviderControlEvent::RawFluxConnected(RawFluxConnected {
                request_id: wire.request_id,
                sequence_id: wire.sequence_id,
            })
        }
        (ProviderKind::RawFluxV2, "ConfigureSuccess") => {
            let wire = decode!(RawConfigureSuccessWire);
            ProviderControlEvent::RawFluxConfigureSuccess(RawFluxConfigureSuccess {
                request_id: wire.request_id,
                sequence_id: wire.sequence_id,
                thresholds: wire.thresholds,
                keyterms: wire.keyterms,
                language_hints: wire.language_hints,
            })
        }
        (ProviderKind::RawFluxV2, "ConfigureFailure") => {
            let wire = decode!(RawConfigureFailureWire);
            ProviderControlEvent::RawFluxConfigureFailure(RawFluxConfigureFailure {
                request_id: wire.request_id,
                sequence_id: wire.sequence_id,
                code: wire.code,
                description: wire.description,
            })
        }
        (ProviderKind::RawFluxV2, "Error") => {
            let wire = decode!(FatalErrorWire);
            ProviderControlEvent::RawFluxFatal(ProviderFatalError {
                code: wire.code,
                description: wire.description,
            })
        }
        (ProviderKind::VoiceAgent, "SettingsApplied") => {
            ProviderControlEvent::VoiceAgentSettingsApplied
        }
        (ProviderKind::VoiceAgent, "ListenUpdated") => {
            ProviderControlEvent::VoiceAgentListenUpdated
        }
        (ProviderKind::VoiceAgent, "Warning") => {
            let wire = decode!(VoiceWarningWire);
            ProviderControlEvent::VoiceAgentWarning(VoiceAgentWarning {
                code: wire.code,
                description: wire.description,
            })
        }
        (ProviderKind::VoiceAgent, "Error") => {
            let wire = decode!(FatalErrorWire);
            ProviderControlEvent::VoiceAgentFatal(ProviderFatalError {
                code: wire.code,
                description: wire.description,
            })
        }
        (ProviderKind::RawFluxV2, "TurnInfo") => {
            let wire = decode!(RawTurnInfoWire);
            return Ok(DeepgramInbound::Signal(ProviderSignalEvent::RawFluxTurn(
                RawFluxTurnSignal {
                    sequence_id: wire.sequence_id,
                    turn_index: wire.turn_index,
                    event: wire.event,
                    transcript: wire.transcript,
                    languages: wire.languages,
                    word_count: wire.words.len(),
                },
            )));
        }
        (ProviderKind::VoiceAgent, "ConversationText") => {
            let wire = decode!(VoiceConversationWire);
            return Ok(DeepgramInbound::Signal(
                ProviderSignalEvent::VoiceAgentConversation(VoiceAgentConversationSignal {
                    role: wire.role,
                    content: wire.content,
                    languages: wire.languages,
                }),
            ));
        }
        (ProviderKind::VoiceAgent, "UserStartedSpeaking") => {
            return Ok(DeepgramInbound::Signal(
                ProviderSignalEvent::VoiceAgentUserStartedSpeaking,
            ));
        }
        _ => return Ok(DeepgramInbound::Other),
    };
    Ok(DeepgramInbound::Control(event))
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
    if current.model != policy.model || desired.model != policy.model {
        return Err(AdapterError::ModelMismatch);
    }
    if current.eager_eot_threshold.is_some() != desired.eager_eot_threshold.is_some() {
        return Err(AdapterError::EagerPresenceTransition);
    }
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
    let keyterms = (current.keyterms != desired.keyterms).then(|| desired.keyterms.clone());

    match policy.provider {
        ProviderKind::RawFluxV2 => {
            let thresholds = ThresholdUpdate {
                eot_threshold,
                eager_eot_threshold,
                eot_timeout_ms,
            };
            Ok(Some(ControlArtifact::RawFlux(RawFluxConfigure {
                message_type: RawConfigureType::Configure,
                thresholds: (!thresholds.is_empty()).then_some(thresholds),
                keyterms,
                language_hints: (current.language_hints != desired.language_hints)
                    .then(|| desired.language_hints.clone()),
            })))
        }
        ProviderKind::VoiceAgent => Ok(Some(ControlArtifact::VoiceAgent(VoiceAgentUpdateListen {
            message_type: VoiceAgentUpdateListenType::UpdateListen,
            listen: VoiceAgentUpdateListenBody {
                provider: VoiceAgentUpdateProvider {
                    provider_type: DeepgramProviderType::Deepgram,
                    version: VoiceAgentListenVersion::V2,
                    model: policy.model,
                    eot_threshold,
                    eager_eot_threshold,
                    eot_timeout_ms,
                    keyterms,
                    // Voice Agent clears hints when omitted, so always send canonical state.
                    language_hints: desired.language_hints.clone(),
                },
            },
        }))),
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

#[cfg(test)]
mod tests {
    use callphase_core::{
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
}
