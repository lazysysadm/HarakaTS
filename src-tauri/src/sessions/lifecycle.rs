use haraka_core::knownhosts;
use haraka_ssh::HostKeyDecision;
use serde::Serialize;
use tauri::State;

use super::{CmdResult, err};
use crate::state::AppState;
use crate::sync::lock;

#[tauri::command]
pub async fn session_close(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    if let Some(app) = state.app_handle.get() {
        crate::multiexec::forget_session(app, &id);
    }
    state.sessions.close(&id).await.map_err(err)?;
    crate::tunnels::stop_session(&state, &id).await;
    state.session_io.lock().await.remove(&id);
    state.session_meta.lock().await.remove(&id);
    Ok(())
}

#[tauri::command]
pub async fn session_reconnect(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    state.sessions.reconnect(&id).await.map_err(err)
}

#[derive(Serialize)]
pub struct SessionInfo {
    pub id: String,
    pub connection_id: String,
    pub title: String,
    pub state: String,
}

/// Mode onglets : élargit (vue large ouverte) ou rétrécit la colonne du tableau de bord.
#[tauri::command]
pub fn layout_wide(wide: bool) {
    #[cfg(target_os = "linux")]
    crate::vte::set_left_wide(wide);
    #[cfg(not(target_os = "linux"))]
    let _ = wide;
}

#[tauri::command]
pub async fn session_list(state: State<'_, AppState>) -> CmdResult<Vec<SessionInfo>> {
    let states = state.sessions.states().await;
    let meta = state.session_meta.lock().await;
    Ok(meta
        .iter()
        .map(|(id, m)| SessionInfo {
            id: id.clone(),
            connection_id: m.connection_id.clone(),
            title: m.title.clone(),
            state: states.get(id).cloned().unwrap_or_else(|| "inconnu".into()),
        })
        .collect())
}

#[tauri::command]
pub async fn auth_prompt_respond(
    state: State<'_, AppState>,
    prompt_id: String,
    answers: Vec<String>,
) -> CmdResult<()> {
    state
        .sessions
        .respond_auth(&prompt_id, answers)
        .await
        .map_err(err)
}

#[tauri::command]
pub async fn hostkey_prompt_respond(
    state: State<'_, AppState>,
    prompt_id: String,
    accept: bool,
    remember: bool,
) -> CmdResult<()> {
    state
        .sessions
        .respond_hostkey(&prompt_id, HostKeyDecision { accept, remember })
        .await
        .map_err(err)?;
    if let Err(e) = haraka_core::audit::append(
        &state.data_dir,
        if accept {
            "hostkey_accept"
        } else {
            "hostkey_reject"
        },
        Some(&prompt_id),
        Some(&format!("remember={remember}")),
    ) {
        tracing::warn!(
            action = "hostkey",
            "écriture du journal d'audit échouée : {e}"
        );
    }
    Ok(())
}

#[derive(Serialize)]
pub struct KnownHostDto {
    pub host_field: String,
    pub key_type: String,
    pub fingerprint: String,
}

#[tauri::command]
pub async fn known_hosts_list(state: State<'_, AppState>) -> CmdResult<Vec<KnownHostDto>> {
    let entries = knownhosts::list(&state.data_dir.known_hosts_file()).map_err(err)?;
    Ok(entries
        .into_iter()
        .map(|e| KnownHostDto {
            host_field: e.host_field,
            key_type: e.key_type,
            fingerprint: e.fingerprint,
        })
        .collect())
}

/// Oubli explicite d'une entrée (seul moyen de remplacer une clé d'hôte changée).
#[tauri::command]
pub async fn known_hosts_forget(
    state: State<'_, AppState>,
    host_field: String,
    fingerprint: String,
) -> CmdResult<usize> {
    let n = knownhosts::forget(
        &state.data_dir.known_hosts_file(),
        &host_field,
        &fingerprint,
    )
    .map_err(err)?;
    if let Err(e) = haraka_core::audit::append(
        &state.data_dir,
        "known_hosts_forget",
        None,
        Some(&format!("entries={n}")),
    ) {
        tracing::warn!(
            action = "known_hosts_forget",
            "écriture du journal d'audit échouée : {e}"
        );
    }
    Ok(n)
}

/// Efface TOUT le known_hosts interne de l'application (jamais `~/.ssh/known_hosts`) ;
/// sauvegarde `known_hosts.BAK` écrite avant. Chaque hôte repassera par un nouveau TOFU.
#[tauri::command]
pub async fn known_hosts_clear(state: State<'_, AppState>) -> CmdResult<usize> {
    let n = knownhosts::clear(&state.data_dir.known_hosts_file()).map_err(err)?;
    if let Err(e) = haraka_core::audit::append(
        &state.data_dir,
        "known_hosts_clear",
        None,
        Some(&format!("entries={n}")),
    ) {
        tracing::warn!(
            action = "known_hosts_clear",
            "écriture du journal d'audit échouée : {e}"
        );
    }
    Ok(n)
}

#[tauri::command]
pub async fn known_hosts_import_system(state: State<'_, AppState>) -> CmdResult<usize> {
    let home = std::env::var("HOME").map_err(|_| "HOME introuvable")?;
    let src = std::path::PathBuf::from(home)
        .join(".ssh")
        .join("known_hosts");
    let n = knownhosts::import_system(&src, &state.data_dir.known_hosts_file()).map_err(err)?;
    if let Err(e) = haraka_core::audit::append(
        &state.data_dir,
        "known_hosts_import",
        None,
        Some(&format!("entries={n}")),
    ) {
        tracing::warn!(
            action = "known_hosts_import",
            "écriture du journal d'audit échouée : {e}"
        );
    }
    Ok(n)
}

/// Copie un texte non secret dans le presse-papier (chemin distant, snippet) :
/// pas de TTL d'effacement (contrairement aux secrets, cf. `clipboard_copy_secret`).
#[tauri::command]
pub async fn clipboard_copy_text(text: String) -> CmdResult<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut clipboard =
            arboard::Clipboard::new().map_err(|e| format!("presse-papier indisponible : {e}"))?;
        clipboard
            .set_text(text)
            .map_err(|e| format!("copie impossible : {e}"))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Ramène une fenêtre VTE au premier plan (liste « sessions ouvertes »).
#[tauri::command]
pub async fn session_focus_vte(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    #[cfg(target_os = "linux")]
    {
        let _ = state;
        let win = crate::vte::get(&id).ok_or("session native introuvable")?;
        crate::vte::present(&win);
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (state, id);
        Err("le moteur VTE natif requiert Linux".into())
    }
}

/// Verrouillage SANS fermer les sessions (réglage `disconnect_on_lock` désactivé) : les fichiers
/// distants déchiffrés sont effacés, le cache du menu de macros vidé et les terminaux MASQUÉS
/// (réaffichés au déverrouillage). Les sessions SSH et leurs tunnels restent ouverts ; les secrets déjà utilisés par les connexions
/// restent en mémoire du gestionnaire de sessions (compromis assumé, avertissement dans les Réglages).
pub async fn lock_keep_sessions(state: &AppState) {
    crate::commands::clear_clipboard_now();
    state.edits.close_all().await;
    lock(&state.m7.macro_menu).clear();
    // Écrans des terminaux masqués tant que le coffre est verrouillé (réaffichés au déverrouillage).
    #[cfg(target_os = "linux")]
    crate::vte::set_all_visible(false);
}

/// Fermeture de toutes les sessions (verrouillage du coffre).
pub async fn close_all_sessions(state: &AppState) {
    crate::commands::clear_clipboard_now();
    state.sessions.close_all().await;
    crate::tunnels::stop_everything(state).await;
    // Verrouillage : plus aucun fichier distant déchiffré ne doit rester sur le disque.
    state.edits.close_all().await;
    if let Some(app) = state.app_handle.get() {
        crate::multiexec::reset(app);
    }
    lock(&state.m7.macro_menu).clear();
    lock(&state.m7.startup_done).clear();
    state.session_io.lock().await.clear();
    state.session_meta.lock().await.clear();
    #[cfg(target_os = "linux")]
    crate::vte::close_all();
}
