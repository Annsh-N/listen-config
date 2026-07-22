use serde::{Deserialize, Serialize};

pub const DEEPGRAM_DOCS_VERIFIED_ON: &str = "2026-07-21";
pub const DEEPGRAM_CAPABILITY_SNAPSHOT: &str = "deepgram-flux-2026-07-21";
pub const EOT_THRESHOLD_MIN: f64 = 0.5;
pub const EOT_THRESHOLD_MAX: f64 = 0.9;
pub const EAGER_EOT_THRESHOLD_MIN: f64 = 0.3;
pub const EAGER_EOT_THRESHOLD_MAX: f64 = 0.9;
pub const EOT_TIMEOUT_MIN_MS: u32 = 500;
pub const EOT_TIMEOUT_MAX_MS: u32 = 60_000;
pub const KEYTERM_LIMIT: usize = 100;
pub const KEYTERM_TOKEN_LIMIT: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilitySnapshot {
    pub name: &'static str,
    pub verified_on: &'static str,
    pub can_clear_eager_eot_threshold: bool,
}

impl CapabilitySnapshot {
    pub const fn current() -> Self {
        Self {
            name: DEEPGRAM_CAPABILITY_SNAPSHOT,
            verified_on: DEEPGRAM_DOCS_VERIFIED_ON,
            can_clear_eager_eot_threshold: false,
        }
    }
}
