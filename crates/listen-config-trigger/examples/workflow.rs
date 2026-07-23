#![forbid(unsafe_code)]

use std::sync::Arc;
use std::time::Instant;

use listen_config_core::Compiler;
use listen_config_schema::parse_yaml;
use listen_config_trigger::{
    ApplicationEvent, AutomationSession, InputSequence, RuntimeTerm, TriggerInput,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let document = parse_yaml(include_str!("../../../examples/automation.yaml"))?;
    let policy = Arc::new(Compiler::new().compile(&document)?);
    let event = policy
        .event_handle("agent_asked_code")
        .expect("example event exists");
    let menu = policy
        .context_slot_handle("active_menu")
        .expect("example context slot exists");
    let mut session = AutomationSession::new(policy)?;

    session.process(
        InputSequence(1),
        Instant::now(),
        TriggerInput::ApplicationEvent(ApplicationEvent {
            event,
            attributes: &[],
        }),
    )?;
    session.replace_context(
        menu,
        &[
            RuntimeTerm::with_priority("Citrus Sparkler", 90),
            RuntimeTerm::new("Mango Cooler"),
        ],
    )?;

    if let Some(action) = session.next_action(Instant::now())? {
        println!("send artifact for {:?}", action.target);
    }
    Ok(())
}
