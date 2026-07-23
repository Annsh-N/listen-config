use async_std::channel;
use async_tungstenite::tungstenite::Message;
use listen_config_driver::{ControlSink, DriverCommand, SinkReadiness, SubmissionResult};

struct AsyncStdTungsteniteSink {
    outbound: channel::Sender<Message>,
}

impl ControlSink for AsyncStdTungsteniteSink {
    fn readiness(&mut self) -> SinkReadiness {
        if self.outbound.is_full() {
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
                let settings = serde_json::json!({
                    "type": "Settings",
                    "audio": {
                        "input": { "encoding": "linear16", "sample_rate": 16000 },
                        "output": { "encoding": "linear16", "sample_rate": 24000 }
                    },
                    "agent": {
                        "listen": listen,
                        "think": { "provider": { "type": "open_ai", "model": "host-model" } },
                        "speak": { "provider": { "type": "deepgram", "model": "host-voice" } }
                    }
                });
                let Ok(text) = serde_json::to_string(&settings) else {
                    return SubmissionResult::DefinitelyNotSent;
                };
                Message::Text(text.into())
            }
            _ => return SubmissionResult::DefinitelyNotSent,
        };
        match self.outbound.try_send(message) {
            Ok(()) => SubmissionResult::Accepted,
            Err(channel::TrySendError::Full(_)) => SubmissionResult::DefinitelyNotSent,
            Err(channel::TrySendError::Closed(_)) => SubmissionResult::DefinitelyNotSent,
        }
    }
}

#[async_std::main]
async fn main() {
    // The receiver belongs to one WebSocket writer. Host audio uses the same sender after an
    // audio permit, so a separate producer cannot overtake Listen Config control.
    let (outbound, receiver) = channel::bounded::<Message>(8);
    let mut sink = AsyncStdTungsteniteSink { outbound };
    assert_eq!(sink.readiness(), SinkReadiness::Ready);
    drop(sink);
    assert!(receiver.recv().await.is_err());
}
