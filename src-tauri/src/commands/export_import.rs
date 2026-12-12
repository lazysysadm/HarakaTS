use super::{CmdResult, LOCKED, err};
use crate::state::AppState;
use haraka_core::export::{self, ExportScope, Strategy};
use secrecy::ExposeSecret;
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tauri::State;

#[derive(Clone, Serialize)]
pub struct ExportResult {
    pub path: String,
    pub counts: haraka_core::format::Counts,
}

#[derive(Clone, Serialize)]
pub struct PreviewDto {
    pub preview_id: String,
    pub counts: haraka_core::format::Counts,
    pub conflicts: Vec<export::Conflict>,
    pub includes_secrets: bool,
    pub source_vault_id: String,
}

#[derive(Deserialize)]
pub struct StrategyOverride {
    pub key: String,
    pub strategy: String,
}

#[tauri::command]
pub async fn export_bundle(
    state: State<'_, AppState>,
    scope: String,
    folder_id: Option<String>,
    passphrase: String,
    confirm: String,
) -> CmdResult<ExportResult> {
    let passphrase = SecretString::from(passphrase);
    let confirm = SecretString::from(confirm);
    if passphrase.expose_secret() != confirm.expose_secret() {
        return Err("Les deux saisies de la passphrase d'export diffèrent.".into());
    }
    if passphrase.expose_secret().len() < 8 {
        return Err("Passphrase d'export trop courte (8 caractères minimum).".into());
    }
    let scope = ExportScope::parse(&scope, folder_id).map_err(err)?;
    let path = tauri::async_runtime::spawn_blocking(|| {
        rfd::FileDialog::new()
            .set_title("Exporter le bundle HarakaTS")
            .set_file_name("harakats-export.hrkx")
            .add_filter("Bundle HarakaTS", &["hrkx"])
            .save_file()
    })
    .await
    .map_err(|e| e.to_string())?
    .ok_or("Export annulé.")?;
    let inner = state.inner.lock().await;
    let vault = inner.vault.as_ref().ok_or(LOCKED)?;
    let counts = export::export_bundle(vault, &scope, &passphrase, None, &path).map_err(err)?;
    Ok(ExportResult {
        path: path.display().to_string(),
        counts,
    })
}

#[tauri::command]
pub async fn import_pick_and_preview(
    state: State<'_, AppState>,
    passphrase: String,
) -> CmdResult<PreviewDto> {
    let path = tauri::async_runtime::spawn_blocking(|| {
        rfd::FileDialog::new()
            .set_title("Importer un bundle HarakaTS")
            .add_filter("Bundle HarakaTS", &["hrkx"])
            .pick_file()
    })
    .await
    .map_err(|e| e.to_string())?
    .ok_or("Import annulé.")?;
    let mut inner = state.inner.lock().await;
    let vault = inner.vault.as_ref().ok_or(LOCKED)?;
    let preview =
        export::preview(&path, &SecretString::from(passphrase), &vault.store).map_err(err)?;
    let dto = PreviewDto {
        preview_id: preview.id.clone(),
        counts: preview.counts(),
        conflicts: preview.conflicts.clone(),
        includes_secrets: preview.header.content.includes_secrets,
        source_vault_id: preview.header.source_vault_id.clone(),
    };
    inner.previews.insert(preview.id.clone(), preview);
    Ok(dto)
}

#[tauri::command]
pub async fn import_apply(
    state: State<'_, AppState>,
    preview_id: String,
    default_strategy: String,
    overrides: Vec<StrategyOverride>,
) -> CmdResult<haraka_core::format::Counts> {
    let default = Strategy::parse(&default_strategy).map_err(err)?;
    let mut map = HashMap::new();
    for item in overrides {
        map.insert(item.key, Strategy::parse(&item.strategy).map_err(err)?);
    }
    let mut inner = state.inner.lock().await;
    let preview = inner
        .previews
        .remove(&preview_id)
        .ok_or("aperçu expiré — relancez l'import")?;
    let vault = inner.vault.as_mut().ok_or(LOCKED)?;
    export::apply(vault, preview, default, &map).map_err(err)
}

#[tauri::command]
pub async fn audit_log_list(
    state: State<'_, AppState>,
    limit: usize,
) -> CmdResult<Vec<serde_json::Value>> {
    haraka_core::audit::list(&state.data_dir, limit.min(1000)).map_err(err)
}
