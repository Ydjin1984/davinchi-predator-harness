//! DaVinchi Predator Harness core: an independent Windows-first agent harness.
//!
//! The crate is split into explicit modules that mirror the product architecture:
//! agent runtime, orchestrator, LLM providers, context, memory, tools, MCP,
//! permissions, sandbox, scheduler, Windows integration, voice, events and storage.

pub mod agent_runtime;
pub mod config;
pub mod context;
pub mod context_files;
pub mod error;
pub mod events;
pub mod llm;
pub mod logging;
pub mod mcp;
pub mod memory;
pub mod model;
pub mod orchestrator;
pub mod permissions;
pub mod skills;
pub mod scheduler;
pub mod secrets;
pub mod store;
pub mod tools;
pub mod voice;
pub mod windows;

pub use config::AppConfig;
pub use error::{HarnessError, Result};
pub use store::Store;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
