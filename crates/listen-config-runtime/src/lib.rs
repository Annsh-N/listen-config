#![forbid(unsafe_code)]

//! Synchronous session reconciliation for compiled Listen Config policies.
//!
//! The runtime owns desired, pending, and applied listening state. The host application
//! remains responsible for WebSockets, message delivery, timers, audio, and reconnection.
//!
//! ```
//! use std::sync::Arc;
//! use std::time::Instant;
//! use listen_config_core::{Compiler, Model, PolicyBuilder, ProviderKind};
//! use listen_config_runtime::{RuntimeSession, SessionArtifact};
//!
//! let document = PolicyBuilder::new(ProviderKind::RawFluxV2, Model::FluxGeneralEn).build();
//! let policy = Arc::new(Compiler::new().compile(&document)?);
//! let mut session = RuntimeSession::new(policy);
//! let action = session.next_action(Instant::now())?.expect("initial handshake");
//! assert!(matches!(action.artifact, SessionArtifact::Initial(_)));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod session;
mod types;

pub use session::RuntimeSession;
pub use types::*;
