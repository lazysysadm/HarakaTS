use super::tree::{TreeDto, save_tree};
use super::{CmdResult, LOCKED, err};
use crate::state::AppState;
use crate::sync::lock;
use haraka_core::vault::SecretField;
use secrecy::ExposeSecret;
use secrecy::SecretString;
use serde::Serialize;
use tauri::State;

// ------------------------------------------------- M2 : credentials partagés

/// Métadonnées non secrètes d'une clé importée depuis un fichier.
#[derive(Clone, Serialize)]
pub struct KeyImportDto {
    pub pending_id: String,
    pub info: haraka_ssh::KeyInfo,
    pub file_name: String,
    pub public_key: Option<String>,
    pub permissions_warning: Option<String>,
}

/// Import d'une clé privée depuis un fichier (rfd natif, lecture backend).
/// Le contenu reste côté backend (`pending_keys`) jusqu'à l'enregistrement ;
/// seules les métadonnées (type, empreinte, commentaire) vont à l'UI.
#[tauri::command]
pub async fn credential_import_key_file(state: State<'_, AppState>) -> CmdResult<KeyImportDto> {
    let home = std::env::var("HOME").unwrap_or_default();
    let path = tauri::async_runtime::spawn_blocking(move || {
        let mut dialog = rfd::FileDialog::new().set_title("Importer une clé privée");
        if !home.is_empty() {
            dialog = dialog.set_directory(format!("{home}/.ssh"));
        }
        dialog.pick_file()
    })
    .await
    .map_err(|e| e.to_string())?
    .ok_or("aucun fichier sélectionné")?;

    let meta = std::fs::metadata(&path).map_err(|e| e.to_string())?;
    if meta.len() > 65_536 {
        return Err("fichier trop volumineux (max 64 Ko) — ce n'est pas une clé privée".into());
    }
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    let text = String::from_utf8(bytes)
        .map_err(|_| "fichier binaire : ce n'est pas une clé privée".to_string())?;
    let trimmed = text.trim();
    if trimmed.starts_with("ssh-ed25519 ")
        || trimmed.starts_with("ssh-rsa ")
        || trimmed.starts_with("ssh-dss ")
        || trimmed.starts_with("ecdsa-sha2-")
        || trimmed.contains("PUBLIC KEY-----")
    {
        return Err("c'est une clé PUBLIQUE — importez la clé privée (fichier sans .pub)".into());
    }
    if !trimmed.contains("-----BEGIN") || !trimmed.contains("PRIVATE KEY-----") {
        return Err(
            "ce fichier n'est pas une clé privée (en-tête -----BEGIN … PRIVATE KEY----- absent)"
                .into(),
        );
    }
    let info = haraka_ssh::inspect_private_key(&text)?;
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let public_key = std::fs::read_to_string(format!("{}.pub", path.display()))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    #[cfg(unix)]
    let permissions_warning = {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            Some(format!(
                "permissions trop larges sur le fichier source : {mode:o} (0600 recommandé)"
            ))
        } else {
            None
        }
    };
    #[cfg(not(unix))]
    let permissions_warning: Option<String> = None;

    let pending_id = uuid::Uuid::new_v4().to_string();
    {
        let mut inner = state.inner.lock().await;
        inner.pending_keys.insert(
            pending_id.clone(),
            crate::state::PendingKey {
                pem: SecretString::from(text),
                info: info.clone(),
                file_name: file_name.clone(),
            },
        );
    }
    if let Err(e) = haraka_core::audit::append(
        &state.data_dir,
        "credential_key_import",
        Some(&file_name),
        Some(&info.fingerprint),
    ) {
        tracing::warn!(
            action = "credential_key_import",
            "écriture du journal d'audit échouée : {e}"
        );
    }
    Ok(KeyImportDto {
        pending_id,
        info,
        file_name,
        public_key,
        permissions_warning,
    })
}

/// `None` = inchangé, `Some(None)` = effacer, `Some(Some(v))` = définir.
/// `pending_key_id` : clé importée depuis un fichier (le PEM vient du
/// backend, jamais de l'UI) ; la passphrase est vérifiée avant écriture.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn credential_upsert(
    state: State<'_, AppState>,
    id: Option<String>,
    name: String,
    username: String,
    password: Option<Option<String>>,
    private_key: Option<Option<String>>,
    passphrase: Option<Option<String>>,
    pending_key_id: Option<String>,
) -> CmdResult<TreeDto> {
    let mut inner = state.inner.lock().await;
    let pending = match pending_key_id {
        Some(pid) => inner.pending_keys.remove(&pid),
        None => None,
    };
    let pending_file = pending.as_ref().map(|pk| pk.file_name.clone());
    let private_key = match &pending {
        Some(pk) => {
            if pk.info.encrypted {
                let pp = match &passphrase {
                    Some(Some(v)) => v.as_str(),
                    _ => "",
                };
                if pp.is_empty() {
                    return Err("passphrase requise : cette clé est chiffrée".into());
                }
                haraka_ssh::check_key_passphrase(pk.pem.expose_secret(), pp)?;
            }
            Some(Some(pk.pem.expose_secret().to_string()))
        }
        None => private_key,
    };
    let vault = inner.vault.as_mut().ok_or(LOCKED)?;
    let cred_id = haraka_core::manage::upsert_credential_meta(
        &mut vault.store,
        id.as_deref(),
        &name,
        &username,
    )
    .map_err(err)?;
    for (field, value) in [
        (SecretField::Password, password),
        (SecretField::PrivateKey, private_key),
        (SecretField::Passphrase, passphrase),
    ] {
        match value {
            Some(Some(v)) => {
                vault
                    .set_secret(&cred_id, field, &SecretString::from(v))
                    .map_err(err)?;
            }
            Some(None) => vault.clear_secret(&cred_id, field).map_err(err)?,
            None => {}
        }
    }
    haraka_core::audit::append(
        vault.data_dir(),
        "credential_upsert",
        Some(&cred_id),
        pending_file.as_deref(),
    )
    .map_err(err)?;
    save_tree(&state, vault)
}

#[tauri::command]
pub async fn credential_delete(
    state: State<'_, AppState>,
    id: String,
    detach: bool,
) -> CmdResult<TreeDto> {
    let mut inner = state.inner.lock().await;
    let vault = inner.vault.as_mut().ok_or(LOCKED)?;
    haraka_core::manage::delete_credential(&mut vault.store, &id, detach).map_err(err)?;
    haraka_core::audit::append(vault.data_dir(), "credential_delete", Some(&id), None)
        .map_err(err)?;
    save_tree(&state, vault)
}

/// Action explicite « afficher » : le secret sort une seule fois, journalisé.
#[tauri::command]
pub async fn credential_reveal(
    state: State<'_, AppState>,
    id: String,
    field: String,
) -> CmdResult<String> {
    let field = SecretField::parse(&field).map_err(err)?;
    let inner = state.inner.lock().await;
    let vault = inner.vault.as_ref().ok_or(LOCKED)?;
    let secret = vault.secret(&id, field).map_err(err)?;
    haraka_core::audit::append(
        vault.data_dir(),
        "credential_reveal",
        Some(&id),
        Some(field.as_str()),
    )
    .map_err(err)?;
    Ok(secret.expose_secret().to_string())
}

/// Action explicite « copier » : le secret va au presse-papier backend,
/// jamais au frontend ; effacement automatique après N secondes.
#[tauri::command]
pub async fn clipboard_copy_secret(
    state: State<'_, AppState>,
    id: String,
    field: String,
) -> CmdResult<u32> {
    let field = SecretField::parse(&field).map_err(err)?;
    let (secret, ttl) = {
        let inner = state.inner.lock().await;
        let vault = inner.vault.as_ref().ok_or(LOCKED)?;
        let secret = vault.secret(&id, field).map_err(err)?;
        haraka_core::audit::append(
            vault.data_dir(),
            "clipboard_copy_secret",
            Some(&id),
            Some(field.as_str()),
        )
        .map_err(err)?;
        (
            zeroize::Zeroizing::new(secret.expose_secret().to_string()),
            vault.store.settings.clipboard_clear_seconds,
        )
    };
    // Signal d'effacement anticipé (verrouillage du coffre) : voir `clear_clipboard_now`.
    let (cancel_tx, cancel_rx) = std::sync::mpsc::channel::<()>();
    *lock(&CLIP_CANCEL) = Some(cancel_tx);
    tauri::async_runtime::spawn_blocking(move || {
        let mut clipboard =
            arboard::Clipboard::new().map_err(|e| format!("presse-papier indisponible : {e}"))?;
        // Indicateur « secret » (x-kde-passwordManagerHint) : Klipper et les gestionnaires d'historique
        // compatibles n'enregistrent pas la copie et ne la restaurent pas après l'effacement.
        {
            use arboard::SetExtLinux;
            clipboard
                .set()
                .exclude_from_history()
                .text(secret.to_string())
                .map_err(|e| format!("copie impossible : {e}"))?;
        }
        if ttl > 0 {
            // Linux : le contenu est hébergé par l'app — garder l'instance vivante pendant le TTL,
            // puis effacer si le contenu n'a pas changé. Un verrouillage du coffre écourte l'attente ;
            // une nouvelle copie remplace l'expéditeur : l'ancienne attente s'arrête sans rien effacer.
            match cancel_rx.recv_timeout(std::time::Duration::from_secs(u64::from(ttl))) {
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {}
                _ => {
                    // Contenu non textuel ou absent : un autre programme a pris la main, on n'y touche pas.
                    // Lecture impossible pour une autre raison : on efface par prudence.
                    let ours = match clipboard.get_text() {
                        Ok(t) => t == *secret,
                        Err(arboard::Error::ContentNotAvailable) => false,
                        Err(_) => true,
                    };
                    if ours && let Err(e) = clipboard.clear() {
                        tracing::warn!("effacement du presse-papier impossible : {e}");
                    }
                }
            }
        }
        Ok::<(), String>(())
    })
    .await
    .map_err(|e| e.to_string())??;
    Ok(ttl)
}

/// Dernière copie de secret en attente d'effacement automatique (signal d'effacement anticipé).
static CLIP_CANCEL: std::sync::Mutex<Option<std::sync::mpsc::Sender<()>>> =
    std::sync::Mutex::new(None);

/// Verrouillage du coffre : efface tout de suite le presse-papier s'il contient encore le dernier
/// secret copié (sans attendre la fin du délai). Ne touche à rien d'autre.
pub fn clear_clipboard_now() {
    if let Some(tx) = lock(&CLIP_CANCEL).take() {
        let _ = tx.send(());
    }
}
