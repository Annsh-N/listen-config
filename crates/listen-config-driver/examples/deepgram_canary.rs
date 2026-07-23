use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use futures_util::{SinkExt, StreamExt};
use listen_config_core::{
    ApplicationEventRule, AutomationBuilder, Compiler, EventDefinition, Model, PhaseBuilder,
    PolicyBuilder, ProviderKind, RuleBuilder, RuleSourceDefinition,
};
use listen_config_driver::{
    AudioGate, ConnectionPlan, ControlSink, DriverCommand, DriverInput, RealtimeDriver,
    SinkReadiness, SubmissionResult,
};
use listen_config_trigger::{ApplicationEvent, TriggerInput};
use tokio::sync::mpsc;
use tokio::time::{Duration, timeout};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use url::Url;

struct CanarySink {
    outbound: mpsc::Sender<Message>,
    voice_settings: Option<serde_json::Value>,
}

impl ControlSink for CanarySink {
    fn readiness(&mut self) -> SinkReadiness {
        if self.outbound.capacity() == 0 {
            SinkReadiness::Backpressured
        } else {
            SinkReadiness::Ready
        }
    }

    fn submit(&mut self, command: DriverCommand<'_>) -> SubmissionResult {
        let message = match command {
            DriverCommand::ControlJson { json, .. } => {
                let Ok(text) = String::from_utf8(json.to_vec()) else {
                    return SubmissionResult::DefinitelyNotSent;
                };
                Message::Text(text.into())
            }
            DriverCommand::VoiceAgentSettings { listen, .. } => {
                let Some(mut settings) = self.voice_settings.clone() else {
                    return SubmissionResult::DefinitelyNotSent;
                };
                let Ok(listen) = serde_json::to_value(listen) else {
                    return SubmissionResult::DefinitelyNotSent;
                };
                let Some(agent) = settings
                    .get_mut("agent")
                    .and_then(serde_json::Value::as_object_mut)
                else {
                    return SubmissionResult::DefinitelyNotSent;
                };
                agent.insert("listen".to_owned(), listen);
                let Ok(text) = serde_json::to_string(&settings) else {
                    return SubmissionResult::DefinitelyNotSent;
                };
                Message::Text(text.into())
            }
            _ => return SubmissionResult::DefinitelyNotSent,
        };
        match self.outbound.try_send(message) {
            Ok(()) => SubmissionResult::Accepted,
            Err(mpsc::error::TrySendError::Full(_)) => SubmissionResult::DefinitelyNotSent,
            Err(mpsc::error::TrySendError::Closed(_)) => SubmissionResult::DefinitelyNotSent,
        }
    }
}

fn authorized_request(
    url: &str,
    key: &str,
) -> Result<impl IntoClientRequest, Box<dyn std::error::Error>> {
    let mut request = url.into_client_request()?;
    request.headers_mut().insert(
        "Authorization",
        HeaderValue::from_str(&format!("Token {key}"))?,
    );
    Ok(request)
}

async fn next_text<S>(stream: &mut S) -> Result<String, Box<dyn std::error::Error>>
where
    S: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    loop {
        let next = timeout(Duration::from_secs(10), stream.next()).await?;
        let message = next.ok_or("Deepgram closed the canary connection")??;
        if let Message::Text(text) = message {
            return Ok(text.to_string());
        }
    }
}

async fn raw_flux(key: &str) -> Result<(), Box<dyn std::error::Error>> {
    let automation = AutomationBuilder::new()
        .event("select", EventDefinition::default())
        .rule(
            "select",
            RuleBuilder::new(
                RuleSourceDefinition::ApplicationEvent(ApplicationEventRule {
                    event: "select".to_owned(),
                    predicates: BTreeMap::new(),
                }),
                "target",
            )
            .build(),
        )
        .build();
    let policy = Arc::new(
        Compiler::new().compile(
            &PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
                .phase(
                    "target",
                    PhaseBuilder::new()
                        .profile("deepgram/high-reliability")
                        .build(),
                )
                .automation(automation)
                .build(),
        )?,
    );
    let event = policy.event_handle("select").unwrap();
    let mut driver = RealtimeDriver::new(policy)?;
    let now = Instant::now();
    let ConnectionPlan::RawFluxV2 {
        epoch, query_pairs, ..
    } = driver.connection_plan(now)?
    else {
        unreachable!()
    };
    let mut url = Url::parse("wss://api.deepgram.com/v2/listen")?;
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("encoding", "linear16");
        query.append_pair("sample_rate", "16000");
        for pair in query_pairs {
            query.append_pair(&pair.name, &pair.value);
        }
    }
    let (socket, _) = connect_async(authorized_request(url.as_str(), key)?).await?;
    let (mut writer, mut reader) = socket.split();
    let (outbound, mut frames) = mpsc::channel(8);
    let writer_task = tokio::spawn(async move {
        while let Some(frame) = frames.recv().await {
            writer.send(frame).await?;
        }
        Ok::<_, tokio_tungstenite::tungstenite::Error>(())
    });
    let mut sink = CanarySink {
        outbound: outbound.clone(),
        voice_settings: None,
    };
    let _ = driver.transport_opened(epoch, now)?;
    let connected = next_text(&mut reader).await?;
    let _ = driver.step(
        Instant::now(),
        DriverInput::ProviderText {
            epoch,
            json: &connected,
        },
        &mut sink,
    )?;
    let _ = driver.step(
        Instant::now(),
        DriverInput::Trigger(TriggerInput::ApplicationEvent(ApplicationEvent {
            event,
            attributes: &[],
        })),
        &mut sink,
    )?;
    let configured = next_text(&mut reader).await?;
    let _ = driver.step(
        Instant::now(),
        DriverInput::ProviderText {
            epoch,
            json: &configured,
        },
        &mut sink,
    )?;
    if matches!(
        driver.before_audio(Instant::now(), &mut sink)?,
        AudioGate::Allowed(_)
    ) {
        outbound
            .send(Message::Binary(vec![0_u8; 2560].into()))
            .await?;
    }
    drop(sink);
    drop(outbound);
    writer_task.await??;
    Ok(())
}

async fn voice_agent(key: &str) -> Result<(), Box<dyn std::error::Error>> {
    let settings: serde_json::Value = serde_json::from_str(
        &std::env::var("DEEPGRAM_VOICE_SETTINGS_JSON")
            .map_err(|_| "DEEPGRAM_VOICE_SETTINGS_JSON is required for the Voice Agent canary")?,
    )?;
    let automation = AutomationBuilder::new()
        .event("select", EventDefinition::default())
        .rule(
            "select",
            RuleBuilder::new(
                RuleSourceDefinition::ApplicationEvent(ApplicationEventRule {
                    event: "select".to_owned(),
                    predicates: BTreeMap::new(),
                }),
                "target",
            )
            .build(),
        )
        .build();
    let policy = Arc::new(
        Compiler::new().compile(
            &PolicyBuilder::new(ProviderKind::VoiceAgent, Model::FluxGeneralEn)
                .phase(
                    "target",
                    PhaseBuilder::new()
                        .profile("deepgram/high-reliability")
                        .build(),
                )
                .automation(automation)
                .build(),
        )?,
    );
    let event = policy.event_handle("select").unwrap();
    let mut driver = RealtimeDriver::new(policy)?;
    let now = Instant::now();
    let ConnectionPlan::VoiceAgent { epoch } = driver.connection_plan(now)? else {
        unreachable!()
    };
    let (socket, _) = connect_async(authorized_request(
        "wss://agent.deepgram.com/v1/agent/converse",
        key,
    )?)
    .await?;
    let (mut writer, mut reader) = socket.split();
    let (outbound, mut frames) = mpsc::channel(8);
    let writer_task = tokio::spawn(async move {
        while let Some(frame) = frames.recv().await {
            writer.send(frame).await?;
        }
        Ok::<_, tokio_tungstenite::tungstenite::Error>(())
    });
    let mut sink = CanarySink {
        outbound: outbound.clone(),
        voice_settings: Some(settings),
    };
    let _ = driver.transport_opened(epoch, now)?;
    let welcome = next_text(&mut reader).await?;
    let _ = driver.step(
        Instant::now(),
        DriverInput::ProviderText {
            epoch,
            json: &welcome,
        },
        &mut sink,
    )?;
    let applied = next_text(&mut reader).await?;
    let _ = driver.step(
        Instant::now(),
        DriverInput::ProviderText {
            epoch,
            json: &applied,
        },
        &mut sink,
    )?;
    if matches!(
        driver.before_audio(Instant::now(), &mut sink)?,
        AudioGate::Allowed(_)
    ) {
        outbound
            .send(Message::Binary(vec![0_u8; 2560].into()))
            .await?;
    }
    let _ = driver.step(
        Instant::now(),
        DriverInput::Trigger(TriggerInput::ApplicationEvent(ApplicationEvent {
            event,
            attributes: &[],
        })),
        &mut sink,
    )?;
    for _ in 0..10 {
        let updated = next_text(&mut reader).await?;
        let outcome = driver.step(
            Instant::now(),
            DriverInput::ProviderText {
                epoch,
                json: &updated,
            },
            &mut sink,
        )?;
        if outcome.input == listen_config_driver::DriverInputEvent::ProviderAcknowledged {
            break;
        }
    }
    if driver.snapshot().runtime.pending.is_some() {
        return Err("Voice Agent canary did not receive ListenUpdated".into());
    }
    drop(sink);
    drop(outbound);
    writer_task.await??;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let key = std::env::var("DEEPGRAM_API_KEY")?;
    match std::env::args().nth(1).as_deref() {
        Some("raw_flux") => raw_flux(&key).await,
        Some("voice_agent") => voice_agent(&key).await,
        _ => Err("usage: deepgram_canary raw_flux|voice_agent".into()),
    }
}
