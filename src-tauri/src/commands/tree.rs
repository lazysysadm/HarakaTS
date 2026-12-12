use super::{CmdResult, LOCKED, err};
use crate::state::AppState;
use haraka_core::vault::{SecretField, Vault};
use secrecy::SecretString;
use serde::Serialize;
use tauri::State;

// ---------------------------------------------------------------- M2 : arbre

#[derive(Clone, Serialize)]
pub struct CredentialMeta {
    pub id: String,
    pub name: String,
    pub username: String,
    pub has_password: bool,
    pub has_private_key: bool,
    pub has_passphrase: bool,
    pub needs_reentry: Vec<String>,
    pub ref_count: usize,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Serialize)]
pub struct MacroMeta {
    pub id: String,
    pub name: String,
    pub confirm_before_send: bool,
}

#[derive(Clone, Serialize)]
pub struct TreeDto {
    pub folders: Vec<haraka_core::model::Folder>,
    pub connections: Vec<haraka_core::model::Connection>,
    pub credentials: Vec<CredentialMeta>,
    pub macros: Vec<MacroMeta>,
    pub recents: Vec<haraka_core::model::Recent>,
    pub ui_state: serde_json::Value,
}

pub(super) fn tree_of(store: &haraka_core::Store) -> TreeDto {
    TreeDto {
        folders: store.folders.clone(),
        connections: store.connections.clone(),
        credentials: store
            .credentials
            .iter()
            .map(|c| CredentialMeta {
                id: c.id.clone(),
                name: c.name.clone(),
                username: c.username.clone(),
                has_password: c.password.is_some(),
                has_private_key: c.private_key.is_some(),
                has_passphrase: c.passphrase.is_some(),
                needs_reentry: c.needs_reentry.clone(),
                ref_count: haraka_core::manage::credential_refs(store, &c.id).len(),
                created_at: c.created_at.clone(),
                updated_at: c.updated_at.clone(),
            })
            .collect(),
        macros: store
            .macros
            .iter()
            .map(|m| MacroMeta {
                id: m.id.clone(),
                name: m.name.clone(),
                confirm_before_send: m.confirm_before_send,
            })
            .collect(),
        recents: store.recents.clone(),
        ui_state: store.ui_state.clone(),
    }
}

pub(super) fn save_tree(state: &AppState, vault: &mut Vault) -> CmdResult<TreeDto> {
    vault.save().map_err(err)?;
    // Hors chemin critique : copie externe éventuelle, jamais bloquante.
    crate::auto_backup::schedule(state, &vault.store.settings);
    Ok(tree_of(&vault.store))
}

#[tauri::command]
pub async fn tree_get(state: State<'_, AppState>) -> CmdResult<TreeDto> {
    let inner = state.inner.lock().await;
    let vault = inner.vault.as_ref().ok_or(LOCKED)?;
    Ok(tree_of(&vault.store))
}

#[tauri::command]
pub async fn folder_upsert(
    state: State<'_, AppState>,
    folder: haraka_core::model::Folder,
) -> CmdResult<TreeDto> {
    let mut inner = state.inner.lock().await;
    let vault = inner.vault.as_mut().ok_or(LOCKED)?;
    haraka_core::manage::upsert_folder(&mut vault.store, folder).map_err(err)?;
    save_tree(&state, vault)
}

#[tauri::command]
pub async fn folder_delete(
    state: State<'_, AppState>,
    id: String,
    cascade: bool,
) -> CmdResult<TreeDto> {
    let mut inner = state.inner.lock().await;
    let vault = inner.vault.as_mut().ok_or(LOCKED)?;
    haraka_core::manage::delete_folder(&mut vault.store, &id, cascade).map_err(err)?;
    save_tree(&state, vault)
}

#[tauri::command]
pub async fn folder_move(
    state: State<'_, AppState>,
    id: String,
    new_parent: Option<String>,
    sort_order: Option<i32>,
) -> CmdResult<TreeDto> {
    let mut inner = state.inner.lock().await;
    let vault = inner.vault.as_mut().ok_or(LOCKED)?;
    haraka_core::manage::move_folder(&mut vault.store, &id, new_parent.as_deref(), sort_order)
        .map_err(err)?;
    save_tree(&state, vault)
}

#[tauri::command]
pub async fn connection_upsert(
    state: State<'_, AppState>,
    connection: haraka_core::model::Connection,
) -> CmdResult<TreeDto> {
    let mut inner = state.inner.lock().await;
    let vault = inner.vault.as_mut().ok_or(LOCKED)?;
    haraka_core::manage::upsert_connection(&mut vault.store, connection).map_err(err)?;
    save_tree(&state, vault)
}

#[tauri::command]
pub async fn connection_delete(state: State<'_, AppState>, id: String) -> CmdResult<TreeDto> {
    let mut inner = state.inner.lock().await;
    let vault = inner.vault.as_mut().ok_or(LOCKED)?;
    haraka_core::manage::delete_connection(&mut vault.store, &id).map_err(err)?;
    save_tree(&state, vault)
}

#[tauri::command]
pub async fn connection_duplicate(state: State<'_, AppState>, id: String) -> CmdResult<TreeDto> {
    let mut inner = state.inner.lock().await;
    let vault = inner.vault.as_mut().ok_or(LOCKED)?;
    haraka_core::manage::duplicate_connection(&mut vault.store, &id).map_err(err)?;
    save_tree(&state, vault)
}

#[tauri::command]
pub async fn connection_effective(
    state: State<'_, AppState>,
    id: String,
) -> CmdResult<haraka_core::EffectiveConfig> {
    let inner = state.inner.lock().await;
    let vault = inner.vault.as_ref().ok_or(LOCKED)?;
    let conn = vault
        .store
        .connections
        .iter()
        .find(|c| c.id == id)
        .ok_or("connexion introuvable")?;
    Ok(haraka_core::effective::resolve(&vault.store, conn))
}

#[tauri::command]
pub async fn macro_upsert(
    state: State<'_, AppState>,
    id: Option<String>,
    name: String,
    content: Option<String>,
    confirm_before_send: bool,
) -> CmdResult<TreeDto> {
    if name.trim().is_empty() {
        return Err("nom de macro vide".into());
    }
    let is_new = id.is_none();
    let mut inner = state.inner.lock().await;
    let vault = inner.vault.as_mut().ok_or(LOCKED)?;
    let macro_id = match id {
        Some(id) => {
            let m = vault
                .store
                .macros
                .iter_mut()
                .find(|m| m.id == id)
                .ok_or("macro introuvable")?;
            m.name = name;
            m.confirm_before_send = confirm_before_send;
            id
        }
        None => {
            let id = uuid::Uuid::new_v4().to_string();
            vault.store.macros.push(haraka_core::model::Macro {
                id: id.clone(),
                name,
                content: haraka_core::model::EncSecret::new(String::new(), String::new()),
                confirm_before_send,
            });
            id
        }
    };
    match content {
        Some(c) => vault
            .set_secret(&macro_id, SecretField::MacroContent, &SecretString::from(c))
            .map_err(err)?,
        None if is_new => return Err("contenu de macro requis à la création".into()),
        None => {}
    }
    save_tree(&state, vault)
}

#[tauri::command]
pub async fn macro_delete(state: State<'_, AppState>, id: String) -> CmdResult<TreeDto> {
    let mut inner = state.inner.lock().await;
    let vault = inner.vault.as_mut().ok_or(LOCKED)?;
    if !vault.store.macros.iter().any(|m| m.id == id) {
        return Err("macro introuvable".into());
    }
    vault.store.macros.retain(|m| m.id != id);
    for c in &mut vault.store.connections {
        if c.startup_snippet_id.as_deref() == Some(id.as_str()) {
            c.startup_snippet_id = None;
        }
    }
    save_tree(&state, vault)
}
