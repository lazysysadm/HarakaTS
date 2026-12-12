//! Sessions SSH (jalon M3) : connexion chaînée (jump hosts), authentification
//! (mot de passe, clé, agent, keyboard-interactive), vérification des host keys
//! (TOFU + alerte bloquante si changement), shell PTY, keepalive, reconnexion.
//!
//! APIs russh 0.65.2 vérifiées sur docs.rs (voir ARCHITECTURE.md §7).

mod agent;
mod connect;
mod handler;
mod manager;
mod types;

pub use agent::*;
pub use manager::*;
pub use types::*;

pub(crate) use handler::SshHandler;
