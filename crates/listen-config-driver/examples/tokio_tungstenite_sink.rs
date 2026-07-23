use listen_config_driver::{ControlSink, DriverCommand, SinkReadiness, SubmissionResult};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

struct TokioTungsteniteSink {
    outbound: mpsc::Sender<Message>,
}

impl ControlSink for TokioTungsteniteSink {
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
            Err(mpsc::error::TrySendError::Full(_)) => SubmissionResult::DefinitelyNotSent,
            Err(mpsc::error::TrySendError::Closed(_)) => SubmissionResult::DefinitelyNotSent,
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // Audio is enqueued on this same bounded sender only after `before_audio` returns a permit.
    // A single WebSocket writer task consumes the receiver, preserving control/audio order.
    let (outbound, mut receiver) = mpsc::channel::<Message>(8);
    let mut sink = TokioTungsteniteSink { outbound };
    assert_eq!(sink.readiness(), SinkReadiness::Ready);
    drop(sink);
    assert!(receiver.recv().await.is_none());
}
