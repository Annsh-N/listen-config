#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

mod plan;
mod session;
mod types;

pub use plan::{TriggerPlan, TriggerPlanError};
pub use session::{AutomationSession, ContextUpdatePreview};
pub use types::*;
