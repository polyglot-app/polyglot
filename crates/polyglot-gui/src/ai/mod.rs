//! Real multi-provider AI localization assistant backed by `genai` and `keyring-core`.

pub mod agent;
pub mod keystore;
pub mod prompt;
pub mod providers;
pub mod tools;

/// Maximum number of tool-call rounds permitted within a single user turn.
pub const MAX_TOOL_ROUNDS: usize = 16;
