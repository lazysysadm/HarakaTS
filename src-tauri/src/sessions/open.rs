use std::sync::Arc;

use encoding_rs::Encoding;
use haraka_core::Vault;
use haraka_core::effective;
use haraka_core::vault::SecretField;
use haraka_ssh::{AuthMaterial, HopConfig, OpenRequest, ReconnectPolicy};
use secrecy::ExposeSecret;
use tauri::State;
use tokio::sync::mpsc;

use super::output::{OutputSink, SessionCmd, spawn_output_forwarder};
use super::{CmdResult, err};
use crate::state::{AppState, ClipCtx, SessionIo, SessionMeta};

/// Construit les matériaux d'auth dans l'ordre effectif (agent, publickey,
/// password, keyboard-interactive), depuis le credential résolu.
fn materials_for(
    vault: &Vault,
    cred_id: Option<&str>,
    order: &[String],
) -> CmdResult<Vec<AuthMaterial>> {
    let cred = cred_id.and_then(|id| vault.store.credential(id).ok());
    let mut mats = Vec::new();
    for method in order {
        match method.as_str() {
            "agent" => mats.push(AuthMaterial::Agent),
            "publickey" => {
                if let Some(c) = cred
                    && c.private_key.is_some()
                {
                    let pem = vault.secret(&c.id, SecretField::PrivateKey).map_err(err)?;
                    let passphrase = if c.passphrase.is_some() {
                        Some(vault.secret(&c.id, SecretField::Passphrase).map_err(err)?)
                    } else {
                        None
                    };
                    mats.push(AuthMaterial::Key { pem, passphrase });
                }
            }
            "password" => {
                if let Some(c) = cred
                    && c.password.is_some()
                {
                    mats.push(AuthMaterial::Password(
                        vault.secret(&c.id, SecretField::Password).map_err(err)?,
                    ));
                }
            }
            "keyboard-interactive" => {
                let prefill = cred.and_then(|c| {
                    if c.password.is_some() {
                        vault.secret(&c.id, SecretField::Password).ok()
                    } else {
                        None
                    }
                });
                mats.push(AuthMaterial::KeyboardInteractive { prefill });
            }
            _ => {}
        }
    }
    Ok(mats)
}

/// Plan d'ouverture résolu par le backend : requête SSH, encodage, contexte
/// presse-papier (M4) et protections de collage, partagés par les deux moteurs.
struct OpenPlan {
    req: OpenRequest,
    encoding: &'static Encoding,
    title: String,
    clip: ClipCtx,
    paste_confirm: bool,
    copy_on_select: bool,
    /// Nom de la connexion si la journalisation de session est activée.
    log_name: Option<String>,
}

/// Résolution backend (config effective + matériaux d'auth) partagée par
/// les deux moteurs : xterm web (`session_open`) et VTE natif.
async fn build_open_request(
    state: &AppState,
    connection_id: &str,
    cols: u32,
    rows: u32,
) -> CmdResult<OpenPlan> {
    let inner = state.inner.lock().await;
    let vault = inner.vault.as_ref().ok_or("coffre verrouillé")?;
    let conn = vault
        .store
        .connections
        .iter()
        .find(|c| c.id == connection_id)
        .ok_or("connexion introuvable")?
        .clone();
    let eff = effective::resolve(&vault.store, &conn);
    let order = eff.auth_method_order.value.clone().unwrap_or_default();
    let cred_username = eff
        .credential_id
        .value
        .as_deref()
        .and_then(|id| vault.store.credential(id).ok())
        .map(|c| c.username.clone());
    let user = eff
        .user
        .value
        .clone()
        .or(cred_username)
        .ok_or("utilisateur requis (connexion, dossier ou credential)")?;
    let target = HopConfig {
        host: eff.host.clone(),
        port: eff.port.value.unwrap_or(22),
        user: user.clone(),
        materials: materials_for(vault, eff.credential_id.value.as_deref(), &order)?,
    };
    let mut hops = Vec::new();
    for hop in eff.jump_chain.value.clone().unwrap_or_default() {
        hops.push(HopConfig {
            host: hop.host.clone(),
            port: hop.port.unwrap_or(22),
            user: hop.user.clone().unwrap_or_else(|| user.clone()),
            materials: materials_for(
                vault,
                hop.credential_id
                    .as_deref()
                    .or(eff.credential_id.value.as_deref()),
                &order,
            )?,
        });
    }
    let encoding = Encoding::for_label(
        eff.encoding
            .value
            .clone()
            .unwrap_or_else(|| "utf-8".into())
            .as_bytes(),
    )
    .unwrap_or(encoding_rs::UTF_8);
    let reconnect = ReconnectPolicy {
        enabled: vault.store.settings.reconnect.enabled,
        max_attempts: vault.store.settings.reconnect.max_attempts,
        backoff_max_s: vault.store.settings.reconnect.backoff_max_s,
    };
    let session_id = uuid::Uuid::new_v4().to_string();
    let req = OpenRequest {
        session_id: session_id.clone(),
        hops,
        target,
        cols,
        rows,
        keepalive_s: eff.keepalive_s.value.unwrap_or(30),
        reconnect,
        known_hosts: state.data_dir.known_hosts_file(),
    };
    let settings = &vault.store.settings;
    let clip = ClipCtx {
        session_id,
        sessions: state.sessions.clone(),
        data_dir: state.data_dir.clone(),
        policy: haraka_core::osc52::parse_policy(
            eff.clipboard_policy
                .value
                .as_deref()
                .unwrap_or("bidirectional"),
        ),
        osc52_max: settings.osc52_max_bytes,
        bracketed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        hook_rows: Arc::new(std::sync::atomic::AtomicU32::new(0)),
        tail: Arc::new(std::sync::Mutex::new(String::new())),
        app: state.app_handle.get().cloned(),
    };
    crate::macros::refresh_menu(&state.m7, &vault.store);
    let log_name = conn.session_logging.then(|| conn.name.clone());
    Ok(OpenPlan {
        log_name,
        req,
        encoding,
        title: conn.name,
        clip,
        paste_confirm: settings.paste_confirm_multiline,
        copy_on_select: settings.copy_on_select,
    })
}

/// Adresse de la fenêtre GTK principale (terminaux en onglets). Le wrapper gtk
/// est relâché tout de suite : seule l'adresse (valide tant que l'app vit) sort.
#[cfg(target_os = "linux")]
fn main_gtk_ptr(app: &tauri::AppHandle) -> Option<usize> {
    use gtk::glib::object::ObjectType;
    use tauri::Manager;
    let win = app.get_webview_window("main")?.gtk_window().ok()?;
    Some(win.as_ptr() as usize)
}

/// Ouvre une session dans une **fenêtre native GTK+VTE** (moteur de Remmina,
/// défaut depuis M3-VTE). Le PTY n'est ouvert qu'aux dimensions réelles de la
/// fenêtre allouée ; clavier/resize/copier-coller sont gérés nativement.
#[tauri::command]
pub async fn session_open_vte(
    state: State<'_, AppState>,
    connection_id: String,
) -> CmdResult<String> {
    #[cfg(target_os = "linux")]
    {
        let mut plan = build_open_request(&state, &connection_id, 80, 24).await?;
        let (font_size, scrollback, locale, in_tabs, highlight) = {
            let inner = state.inner.lock().await;
            let settings = &inner
                .vault
                .as_ref()
                .ok_or("coffre verrouillé")?
                .store
                .settings;
            (
                settings.terminal_font_size,
                settings.terminal_scrollback,
                settings.locale.clone(),
                settings.terminal_in_tabs,
                settings.terminal_highlight,
            )
        };
        let main_window_ptr = if in_tabs {
            let ptr = state.app_handle.get().and_then(main_gtk_ptr);
            if ptr.is_none() {
                tracing::warn!(
                    "mode onglets demandé mais fenêtre principale GTK introuvable : fenêtre séparée"
                );
            }
            ptr
        } else {
            None
        };
        tracing::info!(
            in_tabs,
            tabs_active = main_window_ptr.is_some(),
            "mode d'affichage du terminal"
        );
        let session_id = plan.req.session_id.clone();
        let sessions = state.sessions.clone();
        let io = state.session_io.clone();
        let meta = state.session_meta.clone();

        // Une seule tâche consommatrice par session (spawn après open_window :
        // la confirmation de collage a besoin de la fenêtre). Saisie et resize
        // sont traités dans l'ordre ; l'encodeur vit dans la tâche.
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<SessionCmd>();

        let cb = crate::vte::VteCallbacks {
            on_input: {
                let tx = cmd_tx.clone();
                Arc::new(move |text: String| {
                    let _ = tx.send(SessionCmd::Input(text));
                })
            },
            on_paste: {
                let tx = cmd_tx.clone();
                Arc::new(move |text: String| {
                    let _ = tx.send(SessionCmd::Paste(text));
                })
            },
            on_resize: {
                let tx = cmd_tx.clone();
                Arc::new(move |cols: u32, rows: u32| {
                    let _ = tx.send(SessionCmd::Resize(cols, rows));
                })
            },
            macro_entries: {
                let app = state.app_handle.get().cloned();
                Arc::new(move || {
                    app.as_ref()
                        .map(crate::macros::menu_entries)
                        .unwrap_or_default()
                })
            },
            on_macro: {
                let app = state.app_handle.get().cloned();
                let sid = session_id.clone();
                Arc::new(move |macro_id: String| {
                    if let Some(app) = app.clone() {
                        let sid = sid.clone();
                        tauri::async_runtime::spawn(async move {
                            crate::macros::send_from_menu(&app, &sid, &macro_id).await;
                        });
                    }
                })
            },
            on_close: {
                let app = state.app_handle.get().cloned();
                let sessions = sessions.clone();
                let io = io.clone();
                let meta = meta.clone();
                let sid = session_id.clone();
                Arc::new(move || {
                    if let Some(app) = &app {
                        crate::multiexec::forget_session(app, &sid);
                    }
                    let sessions = sessions.clone();
                    let io = io.clone();
                    let meta = meta.clone();
                    let sid = sid.clone();
                    let app = app.clone();
                    tauri::async_runtime::spawn(async move {
                        tracing::info!(session = %sid, "fermeture de la session (fenêtre VTE fermée)");
                        match sessions.close(&sid).await {
                            Ok(()) => {}
                            // Session déjà retirée (échecs de reconnexion épuisés) : normal.
                            Err(haraka_ssh::SshError::NotFound(_)) => {
                                tracing::debug!(session = %sid, "session déjà fermée");
                            }
                            Err(e) => tracing::warn!(session = %sid, "close session : {e}"),
                        }
                        io.lock().await.remove(&sid);
                        meta.lock().await.remove(&sid);
                        if let Some(app) = &app {
                            use tauri::Emitter;
                            if let Err(e) =
                                app.emit("session://closed", serde_json::json!({ "session": sid }))
                            {
                                tracing::warn!(
                                    event = "session://closed",
                                    "émission d'événement échouée : {e}"
                                );
                            }
                        }
                    });
                })
            },
            on_focus: {
                let app = state.app_handle.get().cloned();
                let sid = session_id.clone();
                Arc::new(move || {
                    use tauri::Emitter;
                    if let Some(app) = &app
                        && let Err(e) =
                            app.emit("session://active", serde_json::json!({ "session": sid }))
                    {
                        tracing::warn!(
                            event = "session://active",
                            "émission d'événement échouée : {e}"
                        );
                    }
                })
            },
            on_sftp: {
                let app = state.app_handle.get().cloned();
                let sid = session_id.clone();
                Arc::new(move || {
                    use tauri::{Emitter, Manager};
                    if let Some(app) = &app {
                        if let Err(e) =
                            app.emit("sftp://open", serde_json::json!({ "session": sid }))
                        {
                            tracing::warn!(
                                event = "sftp://open",
                                "émission d'événement échouée : {e}"
                            );
                        }
                        if let Some(main) = app.get_webview_window("main") {
                            let _ = main.show();
                            let _ = main.set_focus();
                        }
                    }
                })
            },
            on_reconnect: {
                let sessions = sessions.clone();
                let sid = session_id.clone();
                Arc::new(move || {
                    let sessions = sessions.clone();
                    let sid = sid.clone();
                    tauri::async_runtime::spawn(async move {
                        if let Err(e) = sessions.reconnect(&sid).await {
                            tracing::warn!(session = %sid, "reconnexion : {e}");
                        }
                    });
                })
            },
        };

        let opened = crate::vte::open_window(
            session_id.clone(),
            plan.title.clone(),
            cb,
            crate::vte::VteOptions {
                font_size,
                scrollback,
                copy_on_select: plan.copy_on_select,
                paste_confirm: plan.paste_confirm,
                locale,
                main_window_ptr,
            },
        )
        .await;
        let (win, cols, rows) = opened.map_err(err)?;
        if !win.alive.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("fenêtre VTE fermée avant l'ouverture de la session".into());
        }
        crate::vte::register(session_id.clone(), win.clone());
        plan.req.cols = cols;
        plan.req.rows = rows;

        // Consommateur ordonné : saisie, collage et resize passent dans l'ordre
        // d'arrivée. La confirmation de collage se fait côté GTK (vte.rs), AVANT
        // d'envoyer `Paste` : jamais sur les frappes (flèches, Échap, etc.).
        {
            let sessions = sessions.clone();
            let sid = session_id.clone();
            let bracketed = plan.clip.bracketed.clone();
            let multi = state.m7.multi_exec.clone();
            let mut encoder = plan.encoding.new_encoder();
            tauri::async_runtime::spawn(async move {
                while let Some(cmd) = cmd_rx.recv().await {
                    let local = matches!(cmd, SessionCmd::InputLocal(_));
                    let text = match cmd {
                        SessionCmd::Input(text) | SessionCmd::InputLocal(text) => text,
                        SessionCmd::Paste(text) => {
                            // Un marqueur de fin dans le contenu terminerait le
                            // bracketed paste prématurément (pastejacking) : retiré.
                            let clean = text.replace("\x1b[201~", "").replace("\x1b[200~", "");
                            if bracketed.load(std::sync::atomic::Ordering::SeqCst) {
                                format!("\x1b[200~{clean}\x1b[201~")
                            } else {
                                // Comme VTE : fins de ligne → CR (touche Entrée).
                                clean.replace("\r\n", "\r").replace('\n', "\r")
                            }
                        }
                        SessionCmd::Resize(c, r) => {
                            if let Err(e) = sessions.resize(&sid, c, r).await {
                                tracing::warn!(session = %sid, "resize SSH : {e}");
                            }
                            continue;
                        }
                    };
                    let mut buf = vec![0u8; text.len() * 4 + 16];
                    let (_r, _rd, written, _u) = encoder.encode_from_utf8(&text, &mut buf, false);
                    buf.truncate(written);
                    // Multi-exec : les mêmes octets partent vers les autres membres
                    // (jamais pour une frappe locale ; la copie miroir ne repasse
                    // pas par ce chemin, donc aucune rediffusion en boucle).
                    let result = if local {
                        sessions.write(&sid, buf).await
                    } else {
                        haraka_ssh::write_routed(&sessions, &multi, &sid, buf).await
                    };
                    if let Err(e) = result {
                        tracing::warn!(session = %sid, "écriture SSH : {e}");
                    }
                }
            });
        }

        tracing::info!(
            session = %session_id,
            host = %plan.req.target.host,
            port = plan.req.target.port,
            hops = plan.req.hops.len(),
            cols,
            rows,
            "ouverture de session SSH (VTE natif)"
        );
        io.lock().await.insert(
            session_id.clone(),
            SessionIo {
                clip: plan.clip.clone(),
                input: crate::state::InputHandle {
                    broadcast: {
                        let tx = cmd_tx.clone();
                        Arc::new(move |t: String| {
                            let _ = tx.send(SessionCmd::Input(t));
                        })
                    },
                    local: {
                        let tx = cmd_tx.clone();
                        Arc::new(move |t: String| {
                            let _ = tx.send(SessionCmd::InputLocal(t));
                        })
                    },
                },
            },
        );
        meta.lock().await.insert(
            session_id.clone(),
            SessionMeta {
                connection_id,
                title: plan.title,
            },
        );
        let (out_tx, out_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let log = open_session_log(&state, &session_id, plan.log_name.as_deref()).await;
        spawn_output_forwarder(
            out_rx,
            OutputSink::Vte {
                ptr: win.vte_ptr,
                alive: win.alive.clone(),
                buf: Arc::new(std::sync::Mutex::new(String::new())),
                in_flight: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            },
            plan.encoding,
            plan.clip,
            log,
            highlight,
        );
        if let Err(e) = state.sessions.open(plan.req, out_tx).await {
            crate::vte::unregister(&session_id);
            crate::vte::close_window(&win);
            io.lock().await.remove(&session_id);
            meta.lock().await.remove(&session_id);
            return Err(e.to_string());
        }
        if let Some(app) = state.app_handle.get() {
            use tauri::Emitter;
            if let Err(e) = app.emit(
                "session://opened",
                serde_json::json!({ "session": session_id }),
            ) {
                tracing::warn!(
                    event = "session://opened",
                    "émission d'événement échouée : {e}"
                );
            }
        }
        Ok(session_id)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (state, connection_id);
        Err("le moteur VTE natif requiert Linux".into())
    }
}

/// Ouvre le journal de la session si la connexion l'a demandé. Un échec
/// (disque, droits) n'empêche pas la session : il est seulement journalisé.
async fn open_session_log(
    state: &AppState,
    session_id: &str,
    name: Option<&str>,
) -> Option<haraka_core::sessionlog::SessionLog> {
    let name = name?;
    // Chiffrement (défaut) : sous-clé dérivée de la DEK, copiée le temps de la création seulement.
    let dek = {
        let inner = state.inner.lock().await;
        inner.vault.as_ref().and_then(|v| {
            v.store
                .settings
                .session_log_encrypt
                .then(|| *v.dek().expose_secret())
        })
    };
    let created = match &dek {
        Some(k) => haraka_core::sessionlog::SessionLog::create_encrypted(&state.data_dir, name, k),
        None => haraka_core::sessionlog::SessionLog::create(&state.data_dir, name),
    };
    match created {
        Ok(log) => {
            let file = log
                .path()
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default();
            if let Err(e) = haraka_core::audit::append(
                &state.data_dir,
                "session_log_start",
                Some(session_id),
                Some(&format!("file={file}")),
            ) {
                tracing::warn!(
                    action = "session_log_start",
                    "écriture du journal d'audit échouée : {e}"
                );
            }
            Some(log)
        }
        Err(e) => {
            tracing::warn!(session = %session_id, "journal de session indisponible : {e}");
            None
        }
    }
}
