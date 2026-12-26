#[cfg(not(target_os = "windows"))]
mod install_cli_binary;
mod register_intendo_scheme;

#[cfg(not(target_os = "windows"))]
pub use install_cli_binary::{InstallCliBinary, install_cli_binary};
pub use register_intendo_scheme::{RegisterIntendoScheme, register_intendo_scheme};
