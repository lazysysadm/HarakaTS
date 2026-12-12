use super::{CmdResult, LOCKED, VaultStatus, emit, err, status_of};
use crate::state::AppState;
use haraka_core::store;
use haraka_core::vault::{CreateOptions, Vault};
use secrecy::ExposeSecret;
use secrecy::SecretString;
use serde::Serialize;
use tauri::{AppHandle, State};

#[derive(Clone, Serialize)]
pub struct BackupDto {
    pub index: u32,
    pub modified_epoch: Option<u64>,
    pub valid: bool,
}

#[tauri::command]
pub async fn vault_status(state: State<'_, AppState>) -> CmdResult<VaultStatus> {
    let inner = state.inner.lock().await;
    Ok(status_of(&state.data_dir, &inner))
}

#[tauri::command]
pub async fn vault_create(
    state: State<'_, AppState>,
    app: AppHandle,
    master: String,
    confirm: String,
    keyring_cache: bool,
) -> CmdResult<VaultStatus> {
    let master = SecretString::from(master);
    let confirm = SecretString::from(confirm);
    if master.expose_secret() != confirm.expose_secret() {
        return Err("Les deux saisies du mot de passe maître diffèrent.".into());
    }
    if master.expose_secret().len() < 8 {
        return Err("Mot de passe maître trop court (8 caractères minimum).".into());
    }
    let dd = state.data_dir.clone();
    let opts = CreateOptions {
        keyring_cache,
        kdf: None, // calibration 0,5–1 s sur la machine
    };
    let vault = tauri::async_runtime::spawn_blocking(move || Vault::create(dd, &master, opts))
        .await
        .map_err(|e| e.to_string())?
        .map_err(err)?;
    let mut inner = state.inner.lock().await;
    inner
        .autolock
        .set_delay_minutes(vault.store.settings.autolock_minutes);
    inner.vault = Some(vault);
    let status = status_of(&state.data_dir, &inner);
    emit(&app, &status);
    Ok(status)
}

#[tauri::command]
pub async fn vault_unlock(
    state: State<'_, AppState>,
    app: AppHandle,
    master: Option<String>,
    use_keyring: bool,
) -> CmdResult<VaultStatus> {
    let dd = state.data_dir.clone();
    let master = master.map(SecretString::from);
    let vault = tauri::async_runtime::spawn_blocking(move || {
        if use_keyring {
            match Vault::unlock_with_keyring(dd.clone()) {
                Ok(v) => Ok(v),
                Err(e) => match master {
                    Some(m) => Vault::unlock(dd, &m),
                    None => Err(e),
                },
            }
        } else {
            let m = master.ok_or_else(|| {
                haraka_core::Error::InvalidParams("mot de passe maître requis".into())
            })?;
            Vault::unlock(dd, &m)
        }
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(err)?;
    let mut inner = state.inner.lock().await;
    inner
        .autolock
        .set_delay_minutes(vault.store.settings.autolock_minutes);
    // Rétention des journaux de session : purge à chaque déverrouillage.
    let removed = haraka_core::sessionlog::purge_older_than(
        &state.data_dir.logs_dir(),
        vault.store.settings.session_log_retention_days,
    );
    if removed > 0
        && let Err(e) = haraka_core::audit::append(
            &state.data_dir,
            "session_logs_purge",
            None,
            Some(&format!("auto removed={removed}")),
        )
    {
        tracing::warn!(
            action = "session_logs_purge",
            "écriture du journal d'audit échouée : {e}"
        );
    }
    inner.vault = Some(vault);
    let status = status_of(&state.data_dir, &inner);
    emit(&app, &status);
    Ok(status)
}

#[tauri::command]
pub async fn vault_lock(state: State<'_, AppState>, app: AppHandle) -> CmdResult<VaultStatus> {
    let mut inner = state.inner.lock().await;
    let mut disconnect = true;
    let mut settings = None;
    if let Some(vault) = inner.vault.take() {
        disconnect = vault.store.settings.disconnect_on_lock;
        settings = Some(vault.store.settings.clone());
        vault.lock();
    }
    inner.previews.clear();
    drop(inner);
    // Dernière copie externe des modifications pas encore copiées (hors verrou).
    if let Some(settings) = &settings {
        let _ = crate::auto_backup::flush(&state, settings);
    }
    if disconnect {
        crate::sessions::close_all_sessions(&state).await;
    } else {
        crate::sessions::lock_keep_sessions(&state).await;
    }
    let inner = state.inner.lock().await;
    let status = status_of(&state.data_dir, &inner);
    emit(&app, &status);
    Ok(status)
}

#[tauri::command]
pub async fn vault_change_master(
    state: State<'_, AppState>,
    old: String,
    new: String,
    confirm: String,
) -> CmdResult<()> {
    let old = SecretString::from(old);
    let new = SecretString::from(new);
    let confirm = SecretString::from(confirm);
    if new.expose_secret() != confirm.expose_secret() {
        return Err("Les deux saisies du nouveau mot de passe diffèrent.".into());
    }
    if new.expose_secret().len() < 8 {
        return Err("Nouveau mot de passe trop court (8 caractères minimum).".into());
    }
    let mut inner = state.inner.lock().await;
    let vault = inner.vault.as_mut().ok_or(LOCKED)?;
    vault.change_master(&old, &new).map_err(err)?;
    Ok(())
}

#[tauri::command]
pub async fn vault_keyring_set_enabled(
    state: State<'_, AppState>,
    app: AppHandle,
    enabled: bool,
) -> CmdResult<VaultStatus> {
    let mut inner = state.inner.lock().await;
    let vault = inner.vault.as_mut().ok_or(LOCKED)?;
    vault.keyring_set_enabled(enabled).map_err(err)?;
    let status = status_of(&state.data_dir, &inner);
    emit(&app, &status);
    Ok(status)
}

#[tauri::command]
pub async fn vault_activity(state: State<'_, AppState>) -> CmdResult<()> {
    let mut inner = state.inner.lock().await;
    inner.autolock.activity();
    Ok(())
}

#[tauri::command]
pub async fn vault_list_backups(state: State<'_, AppState>) -> CmdResult<Vec<BackupDto>> {
    Ok(store::list_backups(&state.data_dir)
        .into_iter()
        .map(|(index, modified, valid)| BackupDto {
            index,
            modified_epoch: modified
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs()),
            valid,
        })
        .collect())
}

/// Le fichier de coffre est-il structurellement lisible ? (faux : proposer la restauration)
#[tauri::command]
pub async fn vault_integrity(state: State<'_, AppState>) -> CmdResult<bool> {
    let path = state.data_dir.vault_file();
    Ok(!path.exists() || store::envelope_valid(&path))
}

#[tauri::command]
pub async fn vault_restore_backup(
    state: State<'_, AppState>,
    app: AppHandle,
    index: u32,
) -> CmdResult<VaultStatus> {
    let inner = state.inner.lock().await;
    if inner.vault.is_some() {
        return Err("verrouillez le coffre avant de restaurer une sauvegarde".into());
    }
    store::restore_backup(&state.data_dir, index).map_err(err)?;
    haraka_core::audit::append(
        &state.data_dir,
        "backup_restore",
        None,
        Some(&format!("index={index}")),
    )
    .map_err(err)?;
    let status = status_of(&state.data_dir, &inner);
    emit(&app, &status);
    Ok(status)
}

#[tauri::command]
pub async fn vault_recalibrate_kdf(state: State<'_, AppState>, master: String) -> CmdResult<()> {
    let mut inner = state.inner.lock().await;
    let vault = inner.vault.as_mut().ok_or(LOCKED)?;
    vault
        .recalibrate_kdf(&SecretString::from(master))
        .map_err(err)
}
