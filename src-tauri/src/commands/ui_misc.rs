use super::tree::{TreeDto, save_tree};
use super::{CmdResult, LOCKED, err};
use crate::state::AppState;
use haraka_core::model::Settings;
use serde::Serialize;
use tauri::State;

#[tauri::command]
pub async fn settings_get(state: State<'_, AppState>) -> CmdResult<Settings> {
    let inner = state.inner.lock().await;
    let vault = inner.vault.as_ref().ok_or(LOCKED)?;
    Ok(vault.store.settings.clone())
}

#[tauri::command]
pub async fn settings_set(
    state: State<'_, AppState>,
    patch: serde_json::Value,
) -> CmdResult<Settings> {
    let mut inner = state.inner.lock().await;
    let minutes = {
        let vault = inner.vault.as_mut().ok_or(LOCKED)?;
        let mut current = serde_json::to_value(&vault.store.settings).map_err(|e| e.to_string())?;
        let (Some(base), Some(patch)) = (current.as_object_mut(), patch.as_object()) else {
            return Err("patch de réglages invalide".into());
        };
        for (key, value) in patch {
            base.insert(key.clone(), value.clone());
        }
        let updated: Settings =
            serde_json::from_value(current).map_err(|e| format!("réglages invalides : {e}"))?;
        vault.store.settings = updated;
        vault.save().map_err(err)?;
        crate::auto_backup::schedule(&state, &vault.store.settings);
        vault.store.settings.autolock_minutes
    };
    inner.autolock.set_delay_minutes(minutes);
    let vault = inner.vault.as_ref().ok_or(LOCKED)?;
    Ok(vault.store.settings.clone())
}

/// Sélecteur natif de dossier (destination de la sauvegarde automatique).
/// `None` = sélection annulée.
#[tauri::command]
pub async fn pick_folder() -> CmdResult<Option<String>> {
    tauri::async_runtime::spawn_blocking(|| {
        rfd::FileDialog::new()
            .set_title("Dossier de sauvegarde automatique")
            .pick_folder()
            .map(|p| p.display().to_string())
    })
    .await
    .map_err(|e| e.to_string())
}

// ------------------------------------------------- M2 : rapide, macros, divers

#[tauri::command]
pub async fn quick_save(
    state: State<'_, AppState>,
    spec: String,
    name: Option<String>,
    folder_id: Option<String>,
) -> CmdResult<TreeDto> {
    let parsed = haraka_core::quick::parse(&spec).map_err(err)?;
    let mut inner = state.inner.lock().await;
    let vault = inner.vault.as_mut().ok_or(LOCKED)?;
    let folder = match folder_id {
        Some(id) => id,
        None => {
            if let Some(root) = vault.store.folders.iter().find(|f| f.parent_id.is_none()) {
                root.id.clone()
            } else {
                let id = uuid::Uuid::new_v4().to_string();
                haraka_core::manage::upsert_folder(
                    &mut vault.store,
                    haraka_core::model::Folder {
                        id: id.clone(),
                        parent_id: None,
                        name: "Connexions rapides".to_string(),
                        color: None,
                        icon: None,
                        sort_order: 0,
                        tags: vec![],
                        defaults: Default::default(),
                    },
                )
                .map_err(err)?;
                id
            }
        }
    };
    let conn = haraka_core::quick::to_connection(
        &parsed,
        &name.unwrap_or_else(|| parsed.host.clone()),
        &folder,
    );
    haraka_core::manage::upsert_connection(&mut vault.store, conn).map_err(err)?;
    let new_id = vault
        .store
        .connections
        .last()
        .map(|c| c.id.clone())
        .ok_or("connexion introuvable après création")?;
    haraka_core::manage::touch_recent(&mut vault.store, &new_id).map_err(err)?;
    save_tree(&state, vault)
}

#[tauri::command]
pub async fn ui_state_set(
    state: State<'_, AppState>,
    patch: serde_json::Value,
) -> CmdResult<TreeDto> {
    let mut inner = state.inner.lock().await;
    let vault = inner.vault.as_mut().ok_or(LOCKED)?;
    if !vault.store.ui_state.is_object() {
        vault.store.ui_state = serde_json::json!({});
    }
    let (Some(base), Some(patch)) = (vault.store.ui_state.as_object_mut(), patch.as_object())
    else {
        return Err("patch ui_state invalide".into());
    };
    for (key, value) in patch {
        base.insert(key.clone(), value.clone());
    }
    save_tree(&state, vault)
}

/// Informations « À propos » : version, composants, licence MIT du projet
/// (texte embarqué à la compilation depuis `LICENSE`).
#[derive(Serialize)]
pub struct AboutDto {
    pub name: String,
    pub version: String,
    pub author: String,
    /// Hash git du build (`unknown` hors dépôt, suffixe `-dirty` si modifié).
    pub git_hash: String,
    pub description: String,
    pub tauri_version: String,
    pub os: String,
    pub arch: String,
    pub data_dir: String,
    pub license_name: String,
    pub license_text: String,
}

#[tauri::command]
pub async fn about_info(state: State<'_, AppState>) -> CmdResult<AboutDto> {
    Ok(AboutDto {
        name: "HarakaTS".into(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        author: env!("CARGO_PKG_AUTHORS").to_string(),
        git_hash: env!("HARAKA_GIT_HASH").to_string(),
        description: env!("CARGO_PKG_DESCRIPTION").to_string(),
        tauri_version: tauri::VERSION.to_string(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        data_dir: state.data_dir.root().display().to_string(),
        license_name: "MIT".into(),
        license_text: include_str!("../../../LICENSE").to_string(),
    })
}

/// Avis de licence des composants tiers (Rust + npm), embarqués à la
/// compilation. Fichier généré par `cargo run -p xtask -- licenses`.
#[tauri::command]
pub async fn third_party_licenses() -> CmdResult<String> {
    Ok(include_str!("../../../THIRD-PARTY-LICENSES.md").to_string())
}
