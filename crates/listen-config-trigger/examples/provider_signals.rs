#![forbid(unsafe_code)]

use std::sync::Arc;
use std::time::Instant;

use listen_config_core::Compiler;
use listen_config_deepgram::{DeepgramInbound, parse_inbound};
use listen_config_schema::parse_yaml;
use listen_config_trigger::{AutomationSession, InputSequence};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let document = parse_yaml(include_str!("../../../examples/automation.yaml"))?;
    let policy = Arc::new(Compiler::new().compile(&document)?);
    let provider = policy.provider;
    let mut session = AutomationSession::new(policy)?;
    let json = r#"{
        "type":"TurnInfo",
        "sequence_id":7,
        "turn_index":0,
        "event":"EndOfTurn",
        "transcript":"I need account help",
        "languages":["en"],
        "words":[{"word":"I"},{"word":"need"},{"word":"account"},{"word":"help"}]
    }"#;

    match parse_inbound(provider, json)? {
        DeepgramInbound::Control(event) => {
            session.handle_provider_event(
                session.runtime().connection_epoch(),
                event,
                Instant::now(),
            );
        }
        DeepgramInbound::Signal(signal) => {
            session.process_provider_signal(
                session.runtime().connection_epoch(),
                InputSequence(1),
                Instant::now(),
                &signal,
            )?;
        }
        DeepgramInbound::Other => {}
    }
    Ok(())
}
