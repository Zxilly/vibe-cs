//! Safe CS2 demo discovery, validation, parsing, and analysis.

mod demoparser_backend;
mod dense_replay;
mod discovery;
mod engine;
mod entity_fields;
mod error;
mod highlight;
mod recovery;
mod replay;
mod replay_bullet_traces;
mod replay_combat;
mod replay_deaths;
mod replay_dynamic_props;
mod replay_flash;
mod replay_projectiles;
mod replay_snapshots;
mod replay_weapon_fire;
mod round_replay;
mod smoke_density;
mod smoke_voxels;
mod validation;
pub mod worker_protocol;

pub use dense_replay::*;
pub use discovery::*;
pub use engine::*;
pub use error::*;
pub use highlight::*;
pub use recovery::*;
pub use replay::*;
pub use round_replay::*;
pub use validation::*;

/// Runs one Source 2 parser operation on a bounded, large-stack thread.
///
/// The parser walks deeply nested protobuf/entity state. Tokio's blocking pool
/// uses a smaller worker stack on Windows, which can overflow on a full-match
/// replay even though the same input is valid. Keeping this boundary here
/// makes worker and in-process callers use the same parser execution contract.
///
/// # Errors
///
/// Returns [`DemoError::Join`] if the parser thread cannot be spawned and
/// [`DemoError::ParserPanicked`] if the operation panics.
pub fn run_with_parser_stack<T, F>(operation: F) -> DemoResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> DemoResult<T> + Send + 'static,
{
    std::thread::Builder::new()
        .name("vibe-cs-demo-parser".to_owned())
        .stack_size(64 * 1024 * 1024)
        .spawn(operation)
        .map_err(|error| DemoError::Join(error.to_string()))?
        .join()
        .map_err(|_| DemoError::ParserPanicked)?
}
