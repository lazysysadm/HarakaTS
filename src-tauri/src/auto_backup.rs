//! Branchement de la sauvegarde automatique du coffre : appelé après chaque
//! enregistrement réussi (`save_tree`, `settings_set`, import externe), puis au
//! verrouillage et à la fermeture de l'application. La décision est courte
//! (réglages + intervalle minimal), la copie part dans un thread détaché —
//! jamais dans le chemin critique de l'enregistrement, ni sous le verrou du
//! coffre. Succès : audit `auto_backup` (nom seul). Échec : audit
//! `auto_backup_failed` + événement discret vers l'interface.
//!
//! Une modification enregistrée pendant l'intervalle minimal n'est pas perdue :
//! elle marque le coffre « non copié » (`auto_backup_dirty`) et sera copiée au
//! prochain enregistrement dû, au verrouillage ou à la fermeture, sans tenir
//! compte de l'intervalle.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, SystemTime};

use haraka_core::audit;
use haraka_core::auto_backup::Plan;
use haraka_core::model::Settings;
use tauri::{AppHandle, Emitter, Manager};

use crate::state::AppState;
use crate::sync::lock;

/// Attente maximale de la copie finale à la fermeture (dossier réseau injoignable :
/// on ne bloque jamais la fermeture plus longtemps).
const EXIT_WAIT: Duration = Duration::from_secs(3);

/// Copie le coffre vers le dossier configuré si la fonction est activée et si
/// l'intervalle minimal est écoulé. Ne bloque jamais l'appelant.
pub fn schedule(state: &AppState, settings: &Settings) {
    let Some(plan) = haraka_core::auto_backup::plan(settings) else {
        return;
    };
    let now = SystemTime::now();
    {
        let mut last = lock(&state.last_auto_backup);
        if !haraka_core::auto_backup::due(*last, now, plan.interval) {
            // Enregistré mais pas encore copié : à copier au prochain moment propice.
            state.auto_backup_dirty.store(true, Ordering::Relaxed);
            return;
        }
        // Marqué avant le lancement : pas de double copie si un enregistrement
        // arrive pendant que le thread tourne.
        *last = Some(now);
    }
    state.auto_backup_dirty.store(false, Ordering::Relaxed);
    let _ = spawn_copy(state, plan);
}

/// Verrouillage ou fermeture : copie le coffre s'il a des modifications non
/// copiées, sans tenir compte de l'intervalle. `None` = rien à copier.
pub fn flush(state: &AppState, settings: &Settings) -> Option<Receiver<()>> {
    let plan = haraka_core::auto_backup::plan(settings)?;
    if !state.auto_backup_dirty.swap(false, Ordering::Relaxed) {
        return None;
    }
    *lock(&state.last_auto_backup) = Some(SystemTime::now());
    Some(spawn_copy(state, plan))
}

/// Fermeture de l'application : copie finale, attente bornée. Ne bloque jamais
/// (verrou du coffre déjà pris, dossier injoignable…).
pub fn flush_on_exit(app: &AppHandle) {
    let state = app.state::<AppState>();
    let settings = match state.inner.try_lock() {
        Ok(inner) => inner.vault.as_ref().map(|v| v.store.settings.clone()),
        Err(_) => None,
    };
    let Some(settings) = settings else {
        return;
    };
    if let Some(done) = flush(&state, &settings) {
        let _ = done.recv_timeout(EXIT_WAIT);
    }
}

/// Lance la copie dans un thread détaché. Le récepteur reçoit `()` à la fin
/// (succès ou échec) ; l'ignorer est sans conséquence.
fn spawn_copy(state: &AppState, plan: Plan) -> Receiver<()> {
    let (tx, rx) = mpsc::channel();
    let dd = state.data_dir.clone();
    let app = state.app_handle.get().cloned();
    std::thread::spawn(move || {
        let vault: PathBuf = dd.vault_file();
        match haraka_core::auto_backup::copy(
            &vault,
            Path::new(&plan.dir),
            plan.keep,
            SystemTime::now(),
        ) {
            Ok(name) => {
                if let Err(e) = audit::append(&dd, "auto_backup", None, Some(&name)) {
                    tracing::warn!(
                        action = "auto_backup",
                        "écriture du journal d'audit échouée : {e}"
                    );
                }
            }
            Err(e) => {
                if let Err(e) = audit::append(&dd, "auto_backup_failed", None, Some(e.kind())) {
                    tracing::warn!(
                        action = "auto_backup_failed",
                        "écriture du journal d'audit échouée : {e}"
                    );
                }
                if let Some(app) = app {
                    // La copie a échoué : le coffre reste « non copié » (nouvel essai
                    // au prochain moment propice).
                    app.state::<AppState>()
                        .auto_backup_dirty
                        .store(true, Ordering::Relaxed);
                    // Code sémantique sans chemin : l'interface le traduit.
                    if let Err(e) = app.emit(
                        "vault://auto-backup",
                        serde_json::json!({ "ok": false, "kind": e.kind() }),
                    ) {
                        tracing::warn!(
                            event = "vault://auto-backup",
                            "émission d'événement échouée : {e}"
                        );
                    }
                }
            }
        }
        let _ = tx.send(());
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    use crate::state::AppState;
    use haraka_core::auto_backup::{EXTENSION, PREFIX};
    use haraka_core::model::Settings;

    fn app_state(root: &Path) -> AppState {
        let dd = haraka_core::DataDir::open(root.join("data")).unwrap();
        let (sessions, _sessions_rx) = crate::sessions::new_manager();
        let (transfers, _transfers_rx) = crate::sftp::new_transfers(sessions.clone());
        let (edits, _edits_rx) = crate::edit::new_edits(sessions.clone(), dd.tmp_dir());
        AppState::new(dd, sessions, transfers, edits)
    }

    fn settings(dir: &Path, interval_min: u32, keep: u32) -> Settings {
        Settings {
            auto_backup_enabled: true,
            auto_backup_dir: Some(dir.display().to_string()),
            auto_backup_keep: keep,
            auto_backup_interval_min: interval_min,
            ..Settings::default()
        }
    }

    fn count_copies(dir: &Path) -> usize {
        fs::read_dir(dir)
            .map(|rd| {
                rd.flatten()
                    .filter(|e| {
                        let name = e.file_name().to_string_lossy().to_string();
                        name.starts_with(PREFIX) && name.ends_with(EXTENSION)
                    })
                    .count()
            })
            .unwrap_or(0)
    }

    /// Modification enregistrée pendant l'intervalle minimal : pas de copie,
    /// drapeau posé ; `flush` copie exactement une fois et efface le drapeau.
    #[test]
    fn undue_modification_marks_dirty_then_flush_copies_once() {
        let tmp = tempfile::tempdir().unwrap();
        let backup_dir = tmp.path().join("externe");
        fs::create_dir(&backup_dir).unwrap();
        let state = app_state(tmp.path());
        fs::write(state.data_dir.vault_file(), b"coffre-v1").unwrap();
        let s = settings(&backup_dir, 1440, 10);

        // Copie récente simulée : rien n'est dû, l'enregistrement pose le drapeau.
        *state.last_auto_backup.lock().unwrap() = Some(SystemTime::now());
        schedule(&state, &s);
        assert!(state.auto_backup_dirty.load(Ordering::Relaxed));
        assert_eq!(count_copies(&backup_dir), 0, "aucune copie avant le flush");

        let done = flush(&state, &s).expect("une copie attendue au flush");
        done.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(count_copies(&backup_dir), 1, "exactement une copie");
        assert!(!state.auto_backup_dirty.load(Ordering::Relaxed));

        // Plus rien en attente : un second flush ne recopie pas.
        assert!(flush(&state, &s).is_none());
        assert_eq!(count_copies(&backup_dir), 1, "pas de doublon");
    }

    /// `flush` sans modification en attente : aucun récepteur, aucune copie.
    #[test]
    fn flush_without_pending_modification_copies_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let backup_dir = tmp.path().join("externe");
        fs::create_dir(&backup_dir).unwrap();
        let state = app_state(tmp.path());
        fs::write(state.data_dir.vault_file(), b"coffre-v1").unwrap();
        let s = settings(&backup_dir, 10, 10);

        assert!(flush(&state, &s).is_none());
        assert_eq!(count_copies(&backup_dir), 0);
    }

    /// Au-delà de `keep`, seules les copies les plus récentes restent (la copie
    /// du jour, créée par le flush, est la plus récente ; l'ancienne la plus
    /// récente survit, les autres partent).
    #[test]
    fn rotation_beyond_keep_keeps_newest() {
        let tmp = tempfile::tempdir().unwrap();
        let backup_dir = tmp.path().join("externe");
        fs::create_dir(&backup_dir).unwrap();
        for i in 1..=4u32 {
            let name = format!("{PREFIX}20260101-{i:06}{EXTENSION}");
            fs::write(backup_dir.join(name), b"ancienne-copie").unwrap();
        }
        let state = app_state(tmp.path());
        fs::write(state.data_dir.vault_file(), b"coffre-v1").unwrap();
        let s = settings(&backup_dir, 10, 2);

        state.auto_backup_dirty.store(true, Ordering::Relaxed);
        let done = flush(&state, &s).unwrap();
        done.recv_timeout(Duration::from_secs(5)).unwrap();

        // 4 anciennes + 1 nouvelle = 5 ; keep = 2 : la nouvelle + l'ancienne la
        // plus récente restent, les 3 plus vieilles partent.
        assert_eq!(count_copies(&backup_dir), 2);
        assert!(
            backup_dir
                .join(format!("{PREFIX}20260101-000004{EXTENSION}"))
                .exists()
        );
        assert!(
            !backup_dir
                .join(format!("{PREFIX}20260101-000001{EXTENSION}"))
                .exists()
        );
    }

    /// Fonction désactivée ou dossier absent : aucune copie, aucun panique.
    /// Sur échec, le drapeau « non copié » n'est reposé que via `app_handle`
    /// (toujours présent en production) : hors Tauri, on vérifie juste que
    /// l'échec est propre et signalé au récepteur.
    #[test]
    fn disabled_or_missing_dir_copies_nothing_without_panic() {
        let tmp = tempfile::tempdir().unwrap();
        let backup_dir = tmp.path().join("externe");
        fs::create_dir(&backup_dir).unwrap();
        let state = app_state(tmp.path());
        fs::write(state.data_dir.vault_file(), b"coffre-v1").unwrap();

        // Désactivée : rien à faire, pas de drapeau même si une copie est due.
        let mut s = settings(&backup_dir, 10, 10);
        s.auto_backup_enabled = false;
        schedule(&state, &s);
        assert!(!state.auto_backup_dirty.load(Ordering::Relaxed));
        assert_eq!(count_copies(&backup_dir), 0);
        assert!(flush(&state, &s).is_none());

        // Dossier absent : échec propre, récepteur honoré, aucune copie.
        let missing = tmp.path().join("inexistant");
        let s2 = settings(&missing, 10, 10);
        state.auto_backup_dirty.store(true, Ordering::Relaxed);
        let done = flush(&state, &s2).expect("le flush tente la copie");
        done.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(count_copies(&missing), 0);
    }
}
