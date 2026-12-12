//! Commandes Tauri M1 : coffre, réglages, export/import, audit.
//! Aucun secret ne sort du backend (sauf action explicite à partir de M2) ;
//! les mots de passe saisis transitent frontend → backend et sont immédiatement
//! enveloppés dans `secrecy`.

mod credentials;
mod export_import;
mod tree;
mod ui_misc;
mod vault;

pub use credentials::*;
pub use export_import::*;
pub use tree::*;
pub use ui_misc::*;
pub use vault::*;

use crate::state::Inner;
use haraka_core::format::{Envelope, VaultHeader};
use haraka_core::store::DataDir;
use serde::Serialize;
use tauri::AppHandle;
use tauri::Emitter;

type CmdResult<T> = Result<T, String>;

fn err(e: haraka_core::Error) -> String {
    e.to_string()
}

pub(crate) const LOCKED: &str = "coffre verrouillé";

#[derive(Clone, Serialize)]
pub struct VaultStatus {
    pub state: String,
    pub keyring_available: bool,
    pub keyring_cache_enabled: bool,
    pub autolock_minutes: u32,
    pub data_dir: String,
    pub vault_id: Option<String>,
    pub app_version: String,
}

fn locked_vault_id(dd: &DataDir) -> Option<String> {
    let bytes = std::fs::read(dd.vault_file()).ok()?;
    let envelope = Envelope::decode(&bytes).ok()?;
    let header: VaultHeader = envelope.header_json().ok()?;
    Some(header.vault_id)
}

fn status_of(dd: &DataDir, inner: &Inner) -> VaultStatus {
    let state = if !dd.vault_exists() {
        "uninitialized"
    } else if inner.vault.is_some() {
        "unlocked"
    } else {
        "locked"
    };
    let (keyring_available, keyring_cache_enabled, autolock_minutes, vault_id) = match &inner.vault
    {
        Some(v) => (
            v.keyring_available(),
            v.store.settings.keyring_cache,
            v.store.settings.autolock_minutes,
            Some(v.vault_id().to_string()),
        ),
        None => {
            let vid = locked_vault_id(dd);
            let available = vid
                .as_deref()
                .map(haraka_core::keyring_cache::available)
                .unwrap_or(false);
            (available, false, inner.autolock.delay_minutes(), vid)
        }
    };
    VaultStatus {
        state: state.to_string(),
        keyring_available,
        keyring_cache_enabled,
        autolock_minutes,
        data_dir: dd.root().display().to_string(),
        vault_id,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
    }
}

fn emit(app: &AppHandle, status: &VaultStatus) {
    // Coffre déverrouillé : les terminaux masqués au verrouillage (sessions conservées) reviennent.
    #[cfg(target_os = "linux")]
    if status.state == "unlocked" {
        crate::vte::set_all_visible(true);
    }
    if let Err(e) = app.emit("vault://state", status) {
        tracing::warn!(
            event = "vault://state",
            "émission d'événement échouée : {e}"
        );
    }
}
