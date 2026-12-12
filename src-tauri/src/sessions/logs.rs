use secrecy::ExposeSecret;
use serde::Serialize;
use tauri::State;

use super::{CmdResult, err};
use crate::state::AppState;

// --- Journaux de session : liste, lecture (déchiffrée), suppression, purge ---------------

#[derive(Serialize)]
pub struct LogFileDto {
    pub name: String,
    pub size: u64,
    pub modified_epoch: Option<u64>,
    pub encrypted: bool,
}

fn log_file_name_ok(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['/', '\\', '\0'])
        && name != "."
        && name != ".."
        && (name.ends_with(".log") || name.ends_with(".log.enc"))
}

#[tauri::command]
pub async fn session_logs_list(state: State<'_, AppState>) -> CmdResult<Vec<LogFileDto>> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(state.data_dir.logs_dir()) else {
        return Ok(out);
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !log_file_name_ok(&name) {
            continue;
        }
        let Ok(meta) = e.metadata() else { continue };
        out.push(LogFileDto {
            encrypted: name.ends_with(".enc"),
            size: meta.len(),
            modified_epoch: meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs()),
            name,
        });
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.modified_epoch));
    Ok(out)
}

/// Contenu d'un journal (déchiffré si besoin), tronqué aux derniers 2 Mo pour l'affichage.
#[tauri::command]
pub async fn session_log_read(state: State<'_, AppState>, name: String) -> CmdResult<String> {
    if !log_file_name_ok(&name) {
        return Err("nom de journal invalide".into());
    }
    let path = state.data_dir.logs_dir().join(&name);
    let text = if name.ends_with(".enc") {
        let dek = {
            let inner = state.inner.lock().await;
            *inner
                .vault
                .as_ref()
                .ok_or(crate::commands::LOCKED)?
                .dek()
                .expose_secret()
        };
        haraka_core::sessionlog::decrypt_log(&path, &dek).map_err(err)?
    } else {
        String::from_utf8_lossy(&std::fs::read(&path).map_err(|e| e.to_string())?).into_owned()
    };
    const MAX: usize = 2 * 1024 * 1024;
    if text.len() > MAX {
        let mut start = text.len() - MAX;
        while !text.is_char_boundary(start) {
            start += 1;
        }
        return Ok(text[start..].to_string());
    }
    Ok(text)
}

#[tauri::command]
pub async fn session_log_delete(state: State<'_, AppState>, name: String) -> CmdResult<()> {
    if !log_file_name_ok(&name) {
        return Err("nom de journal invalide".into());
    }
    std::fs::remove_file(state.data_dir.logs_dir().join(&name)).map_err(|e| e.to_string())?;
    if let Err(e) =
        haraka_core::audit::append(&state.data_dir, "session_log_delete", None, Some(&name))
    {
        tracing::warn!(
            action = "session_log_delete",
            "écriture du journal d'audit échouée : {e}"
        );
    }
    Ok(())
}

/// Purge manuelle selon la rétention des réglages (ou `days` si fourni).
#[tauri::command]
pub async fn session_logs_purge(state: State<'_, AppState>, days: Option<u32>) -> CmdResult<usize> {
    let days = match days {
        Some(d) => d,
        None => {
            let inner = state.inner.lock().await;
            inner
                .vault
                .as_ref()
                .ok_or(crate::commands::LOCKED)?
                .store
                .settings
                .session_log_retention_days
        }
    };
    let n = haraka_core::sessionlog::purge_older_than(&state.data_dir.logs_dir(), days);
    if let Err(e) = haraka_core::audit::append(
        &state.data_dir,
        "session_logs_purge",
        None,
        Some(&format!("days={days} removed={n}")),
    ) {
        tracing::warn!(
            action = "session_logs_purge",
            "écriture du journal d'audit échouée : {e}"
        );
    }
    Ok(n)
}
