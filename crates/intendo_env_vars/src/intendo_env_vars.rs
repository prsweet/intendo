pub use env_var::{EnvVar, bool_env_var, env_var};
use std::sync::LazyLock;

/// Whether Intendo is running in stateless mode.
/// When true, Intendo will use in-memory databases instead of persistent storage.
pub static INTENDO_STATELESS: LazyLock<bool> = bool_env_var!("INTENDO_STATELESS");
