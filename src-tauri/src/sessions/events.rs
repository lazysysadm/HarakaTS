use haraka_ssh::HostKeyDecision;
use tauri::AppHandle;
use tokio::sync::mpsc;

use crate::state::AppState;

/// Pont événements sessions (démarré dans setup) : les événements des sessions
/// natives deviennent dialogues / titres / barre d'état GTK. Un événement pour
/// une fenêtre déjà fermée est simplement ignoré.
pub fn spawn_event_forwarder(
    mut rx: mpsc::UnboundedReceiver<haraka_ssh::SessionEvent>,
    app: AppHandle,
) {
    tauri::async_runtime::spawn(async move {
        while let Some(ev) = rx.recv().await {
            #[cfg(target_os = "linux")]
            let _ = forward_native(&app, &ev);
            #[cfg(not(target_os = "linux"))]
            let _ = (&app, &ev);
        }
    });
}

/// Traite un événement pour une session VTE native. Retourne false si aucune
/// fenêtre n'est enregistrée pour cette session (fermée entre-temps).
#[cfg(target_os = "linux")]
fn forward_native(app: &AppHandle, ev: &haraka_ssh::SessionEvent) -> bool {
    use haraka_ssh::SessionEvent as E;
    use tauri::Manager;

    let sid = match ev {
        E::State { session, .. }
        | E::Banner { session, .. }
        | E::AuthPrompt { session, .. }
        | E::HostKeyPrompt { session, .. }
        | E::ExitStatus { session, .. }
        | E::Closed { session, .. } => session,
    };
    let Some(win) = crate::vte::get(sid) else {
        return false;
    };
    let state = app.state::<AppState>();
    match ev {
        E::AuthPrompt {
            prompt_id,
            name,
            instructions,
            prompts,
            ..
        } => {
            let sessions = state.sessions.clone();
            let pid = prompt_id.clone();
            crate::vte::show_auth_prompt(
                win,
                name.clone(),
                instructions.clone(),
                prompts.clone(),
                Box::new(move |answers| {
                    let sessions = sessions.clone();
                    let pid = pid.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = sessions.respond_auth(&pid, answers).await;
                    });
                }),
            );
        }
        E::HostKeyPrompt {
            prompt_id,
            host,
            port,
            kind,
            fingerprint,
            old_fingerprint,
            ..
        } => {
            let sessions = state.sessions.clone();
            let pid = prompt_id.clone();
            let dd = state.data_dir.clone();
            crate::vte::show_hostkey_prompt(
                win,
                host.clone(),
                *port,
                kind == "changed",
                fingerprint.clone(),
                old_fingerprint.clone(),
                Box::new(move |accept, remember| {
                    let sessions = sessions.clone();
                    let pid = pid.clone();
                    let dd = dd.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = sessions
                            .respond_hostkey(&pid, HostKeyDecision { accept, remember })
                            .await;
                        if let Err(e) = haraka_core::audit::append(
                            &dd,
                            if accept {
                                "hostkey_accept"
                            } else {
                                "hostkey_reject"
                            },
                            Some(&pid),
                            Some(&format!("remember={remember}")),
                        ) {
                            tracing::warn!(
                                action = "hostkey",
                                "écriture du journal d'audit échouée : {e}"
                            );
                        }
                    });
                }),
            );
        }
        E::State {
            state: st, detail, ..
        } => {
            let l = &win.locale;
            let state_label = crate::i18n::tr(l, &format!("native.state.{st}"));
            // Clé inconnue (état non prévu) : on affiche l'état brut.
            let state_label = if state_label.starts_with("native.state.") {
                st.clone()
            } else {
                state_label
            };
            let suffix = match detail {
                Some(d) => format!("{state_label} — {d}"),
                None => state_label,
            };
            use tauri::Emitter;
            // L'interface rafraîchit sa liste de sessions sur cet événement (plus de polling).
            if let Err(e) = app.emit("session://state", serde_json::json!({ "session": sid })) {
                tracing::warn!(
                    event = "session://state",
                    "émission d'événement échouée : {e}"
                );
            }
            crate::vte::set_title(&win, suffix.clone());
            crate::vte::set_status(&win, suffix);
            crate::vte::set_dot(
                &win,
                match st.as_str() {
                    "connected" => "#2e9d4f",
                    "error" | "failed" | "closed" => "#c62828",
                    _ => "#d9a400",
                },
            );
            // Une erreur doit être VISIBLE dans le terminal, pas seulement
            // dans le titre (sinon la fenêtre paraît vide au reconnect).
            if st == "error" {
                crate::vte::feed(
                    &win,
                    format!(
                        "\r\n\x1b[31m{}\x1b[0m\r\n",
                        crate::i18n::tr_with(
                            l,
                            "native.term.connError",
                            &[(
                                "detail",
                                detail
                                    .clone()
                                    .unwrap_or_else(|| crate::i18n::tr(l, "native.term.unknown"))
                                    .as_str()
                            )]
                        )
                    ),
                );
            }
            // Actions post-connexion (suivi OSC 7, tunnels auto, snippet de démarrage).
            if st == "connected" {
                let app = app.clone();
                let sid = sid.clone();
                tauri::async_runtime::spawn(crate::post_connect::run(app, sid));
            }
        }
        E::Banner { text, .. } => {
            crate::vte::feed(&win, format!("\r\n\x1b[33m{text}\x1b[0m\r\n"));
        }
        E::ExitStatus { code, .. } => {
            let code = code.to_string();
            crate::vte::feed(
                &win,
                format!(
                    "\r\n\x1b[33m{}\x1b[0m\r\n",
                    crate::i18n::tr_with(&win.locale, "native.term.exited", &[("code", &code)])
                ),
            );
            crate::vte::set_status(
                &win,
                crate::i18n::tr_with(&win.locale, "native.status.exited", &[("code", &code)]),
            );
        }
        E::Closed { reason, .. } => {
            crate::multiexec::forget_session(app, sid);
            {
                let (app, sid) = (app.clone(), sid.clone());
                tauri::async_runtime::spawn(async move {
                    crate::tunnels::stop_session(&app.state::<AppState>(), &sid).await;
                });
            }
            crate::vte::feed(
                &win,
                format!(
                    "\r\n\x1b[31m{}\x1b[0m\r\n",
                    crate::i18n::tr_with(&win.locale, "native.term.closed", &[("reason", reason)])
                ),
            );
            crate::vte::set_dot(&win, "#c62828");
            crate::vte::set_title(&win, crate::i18n::tr(&win.locale, "native.state.closed"));
            crate::vte::set_status(
                &win,
                crate::i18n::tr_with(&win.locale, "native.status.closed", &[("reason", reason)]),
            );
        }
    }
    true
}
