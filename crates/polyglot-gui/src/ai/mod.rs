//! Real multi-provider AI localization assistant backed by `genai` and `keyring-core`.

pub mod agent;
pub mod keystore;
pub mod prompt;
pub mod prompts_store;
pub mod providers;
pub mod quick_translate;
pub mod tools;
pub mod transcript;

/// Minimum configurable tool-call rounds permitted within a single user turn.
pub const MIN_TOOL_ROUNDS: usize = 1;

/// Default maximum number of tool-call rounds permitted within a single user turn.
pub const MAX_TOOL_ROUNDS: usize = 64;

/// Upper bound for user-configured tool-call rounds within a single user turn.
pub const MAX_CONFIGURABLE_TOOL_ROUNDS: usize = 512;

/// Clamps a configured tool-call round limit into the valid range.
pub fn clamp_tool_rounds(rounds: usize) -> usize {
    rounds.clamp(MIN_TOOL_ROUNDS, MAX_CONFIGURABLE_TOOL_ROUNDS)
}
