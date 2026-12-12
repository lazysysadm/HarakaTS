//! Couche IPC des sessions SSH (jalons M3 / M3-VTE).
//!
//! Les matériaux d'authentification sont résolus ICI (backend) depuis le
//! coffre déverrouillé — jamais depuis l'UI. La sortie terminal est décodée
//! selon l'encodage de la connexion puis envoyée vers une fenêtre native
//! GTK+VTE (seul moteur terminal) ; les événements (prompts, host keys,
//! état) deviennent des dialogues GTK et la barre d'état de cette fenêtre.

pub(crate) mod agent;
pub(crate) mod events;
pub(crate) mod lifecycle;
pub(crate) mod logs;
pub(crate) mod open;
pub(crate) mod output;

// Ré-exports globaux : les macros #[tauri::command] génèrent des symboles
// cachés (__cmd__*) qui doivent être ré-exportés avec la commande.
pub use agent::*;
pub use events::*;
pub use lifecycle::*;
pub use logs::*;
pub use open::*;

use std::sync::Arc;

use haraka_ssh::SessionManager;
use tokio::sync::mpsc;

type CmdResult<T> = Result<T, String>;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// Utilisé par main.rs pour créer le manager + son pont d'événements.
pub fn new_manager() -> (
    Arc<SessionManager>,
    mpsc::UnboundedReceiver<haraka_ssh::SessionEvent>,
) {
    let (manager, rx) = SessionManager::new();
    (Arc::new(manager), rx)
}
