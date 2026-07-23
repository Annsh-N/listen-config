#![forbid(unsafe_code)]

//! Typed policy declarations and deterministic compilation for Listen Config.
//!
//! ```
//! use listen_config_core::{Compiler, Model, PhaseBuilder, PolicyBuilder, ProviderKind};
//!
//! let document = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn)
//!     .phase(
//!         "careful",
//!         PhaseBuilder::new()
//!             .profile("deepgram/high-reliability")
//!             .build(),
//!     )
//!     .build();
//! let compiled = Compiler::new().compile(&document)?;
//! assert_eq!(compiled.phase("careful").unwrap().desired.eot_threshold, 0.85);
//! # Ok::<(), listen_config_core::CompilationFailure>(())
//! ```

mod automation;
mod builder;
mod capability;
mod compiler;
mod diagnostic;
mod profiles;
mod types;

pub use builder::{
    AutomationBuilder, PhaseBuilder, PolicyBuilder, ProfileBuilder, RuleBuilder, VocabularyBuilder,
};
pub use capability::{CapabilitySnapshot, DEEPGRAM_CAPABILITY_SNAPSHOT, DEEPGRAM_DOCS_VERIFIED_ON};
pub use compiler::{CompiledPolicy, Compiler, KeytermTokenCounter, TokenCount, TokenCountKind};
pub use diagnostic::{CompilationFailure, Diagnostic, Severity};
pub use profiles::builtin_profile_ids;
pub use types::*;
