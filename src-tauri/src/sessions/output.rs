use std::sync::Arc;

use encoding_rs::Encoding;
use tokio::sync::mpsc;

use crate::state::ClipCtx;
use crate::sync::lock;

/// Destination de la sortie terminal décodée : fenêtre native GTK+VTE
/// (seul moteur terminal, comme Remmina).
pub(super) enum OutputSink {
    #[cfg(target_os = "linux")]
    Vte {
        ptr: usize,
        alive: Arc<std::sync::atomic::AtomicBool>,
        /// Tampon coalescé : un seul invoke GTK en vol par session.
        buf: Arc<std::sync::Mutex<String>>,
        in_flight: Arc<std::sync::atomic::AtomicBool>,
    },
}

/// Commandes d'une session VTE, traitées DANS L'ORDRE par une seule tâche
/// (saisie et resize ne peuvent plus se croiser ni s'inverser).
#[cfg(target_os = "linux")]
pub(super) enum SessionCmd {
    /// Frappes clavier (signal « commit » de VTE) : jamais confirmées.
    Input(String),
    /// Collage explicite (Ctrl+Shift+V, clic milieu, menu) : déjà confirmé
    /// côté GTK si suspect ; encadré par le bracketed paste si le terminal l'a activé.
    Paste(String),
    /// Frappe locale uniquement (jamais diffusée par multi-exec) : snippet de démarrage.
    InputLocal(String),
    Resize(u32, u32),
}

/// Tâche de sortie : décode les octets serveur vers l'encodage terminal
/// (UTF-8 par défaut), **intercepte OSC 52** (M4 : politique + taille, les
/// séquences n'atteignent jamais le terminal) et pousse le texte vers le sink.
/// **Par lots** (16 ms / 32 Ko) : htop/tmux émettent des centaines de petits
/// paquets/seconde ; un message IPC par paquet sature la webview (gel).
pub(super) fn spawn_output_forwarder(
    mut rx: mpsc::UnboundedReceiver<Vec<u8>>,
    sink: OutputSink,
    encoding: &'static Encoding,
    clip: ClipCtx,
    mut log: Option<haraka_core::sessionlog::SessionLog>,
    highlight: bool,
) {
    tauri::async_runtime::spawn(async move {
        let mut highlighter = haraka_core::highlight::Highlighter::new(highlight);
        // Sans BOM sniffing : un flux terminal n'a pas de BOM, et le sniffing
        // peut retenir les premiers octets sans rien émettre.
        let mut decoder = encoding.new_decoder_without_bom_handling();
        let mut extractor = haraka_core::osc52::Osc52Extractor::new(clip.osc52_max);
        let mut osc7 = haraka_ssh::osc7::Osc7Scanner::new();
        let mut buf = String::new();
        loop {
            let received = if buf.is_empty() {
                if log.as_ref().is_some_and(|l| l.is_dirty()) {
                    // Journal en attente de vidage : ne pas attendre indéfiniment.
                    match tokio::time::timeout(haraka_core::sessionlog::FLUSH_INTERVAL, rx.recv())
                        .await
                    {
                        Ok(v) => v,
                        Err(_) => {
                            log_flush(&mut log);
                            continue;
                        }
                    }
                } else {
                    rx.recv().await
                }
            } else {
                match tokio::time::timeout(std::time::Duration::from_millis(16), rx.recv()).await {
                    Ok(v) => v,
                    Err(_) => {
                        flush_output(&mut buf, &sink);
                        continue;
                    }
                }
            };
            match received {
                Some(chunk) => {
                    let mut pending: &[u8] = &chunk;
                    while !pending.is_empty() {
                        // decode_to_string n'agrandit PAS le String : sa capacité
                        // est la limite de sortie (bug du terminal vide, 2026-11-20).
                        let cap = decoder
                            .max_utf8_buffer_length(pending.len())
                            .unwrap_or_else(|| pending.len().saturating_mul(3).saturating_add(8));
                        let mut text = String::with_capacity(cap.max(8));
                        let (result, read, _had_errors) =
                            decoder.decode_to_string(pending, &mut text, false);
                        pending = &pending[read..];
                        // Suivi du bracketed paste (DECSET 2004) : dernier marqueur gagnant.
                        match (text.rfind("\x1b[?2004h"), text.rfind("\x1b[?2004l")) {
                            (Some(a), Some(b)) => clip
                                .bracketed
                                .store(a > b, std::sync::atomic::Ordering::SeqCst),
                            (Some(_), None) => clip
                                .bracketed
                                .store(true, std::sync::atomic::Ordering::SeqCst),
                            (None, Some(_)) => clip
                                .bracketed
                                .store(false, std::sync::atomic::Ordering::SeqCst),
                            (None, None) => {}
                        }
                        // OSC 7 : le panneau SFTP peut suivre le répertoire du terminal.
                        if let Some(path) = osc7.push(&text)
                            && let Some(app) = &clip.app
                        {
                            use tauri::Emitter;
                            if let Err(e) = app.emit(
                                "sftp://cwd",
                                serde_json::json!({ "session": clip.session_id, "path": path }),
                            ) {
                                tracing::warn!(
                                    event = "sftp://cwd",
                                    "émission d'événement échouée : {e}"
                                );
                            }
                        }
                        crate::post_connect::remember_tail(&clip.tail, &text);
                        // Activation masquée du suivi : dès le PREMIER OSC 7, on efface
                        // l'écho caché (N lignes au-dessus + ligne du prompt) et on lève
                        // le masquage, juste avant que le nouveau prompt ne s'affiche.
                        let hidden_rows = osc7
                            .first_end()
                            .map(|end| {
                                (
                                    end,
                                    clip.hook_rows.swap(0, std::sync::atomic::Ordering::SeqCst),
                                )
                            })
                            .filter(|(_, rows)| *rows > 0);
                        let (head, tail) = match hidden_rows {
                            Some((end, _)) => (&text[..end], Some(&text[end..])),
                            None => (&text[..], None),
                        };
                        for (i, part) in std::iter::once(head).chain(tail).enumerate() {
                            if i == 1
                                && let Some((_, rows)) = hidden_rows
                            {
                                buf.push_str(&format!("\x1b[0m\x1b[{rows}A\r\x1b[J"));
                            }
                            let (clean, ops) = extractor.push(part);
                            // Journal APRÈS l'extraction OSC 52 : jamais de charge presse-papier.
                            log_output(&mut log, &clean);
                            buf.push_str(&highlighter.apply(&clean));
                            for op in ops {
                                handle_osc52(&clip, op);
                            }
                        }
                        if result == encoding_rs::CoderResult::InputEmpty || read == 0 {
                            break;
                        }
                    }
                    if buf.len() >= 32_768 {
                        flush_output(&mut buf, &sink);
                    }
                }
                None => {
                    let tail = extractor.finish();
                    log_output(&mut log, &tail);
                    buf.push_str(&tail);
                    flush_output(&mut buf, &sink);
                    if let Some(l) = log.take() {
                        let bytes = l.finish().unwrap_or(0);
                        if let Err(e) = haraka_core::audit::append(
                            &clip.data_dir,
                            "session_log_stop",
                            Some(&clip.session_id),
                            Some(&format!("bytes={bytes}")),
                        ) {
                            tracing::warn!(
                                action = "session_log_stop",
                                "écriture du journal d'audit échouée : {e}"
                            );
                        }
                    }
                    break;
                }
            }
        }
        tracing::debug!("canal de sortie terminal fermé");
    });
}

/// Écrit dans le journal de session ; en cas d'erreur disque, la journalisation
/// s'arrête (la session continue).
fn log_output(log: &mut Option<haraka_core::sessionlog::SessionLog>, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(l) = log
        && let Err(e) = l.write_output(text)
    {
        tracing::warn!("journal de session : écriture impossible, arrêt : {e}");
        *log = None;
    }
}

fn log_flush(log: &mut Option<haraka_core::sessionlog::SessionLog>) {
    if let Some(l) = log
        && let Err(e) = l.flush()
    {
        tracing::warn!("journal de session : vidage impossible, arrêt : {e}");
        *log = None;
    }
}

/// Applique la politique presse-papier effective aux opérations OSC 52.
/// Write (r2l) : écrit dans le presse-papier local si autorisé + taille OK.
/// Query (l2r) : renvoie le presse-papier local au distant si autorisé —
/// vecteur d'exfiltration, toujours audité. Le contenu n'est jamais journalisé.
fn handle_osc52(clip: &ClipCtx, op: haraka_core::osc52::Osc52Op) {
    use haraka_core::osc52::Osc52Op;
    match op {
        Osc52Op::Write { data, .. } => {
            if !clip.policy.r2l {
                tracing::debug!(session = %clip.session_id, "OSC 52 write refusé (politique)");
                return;
            }
            if data.len() > clip.osc52_max {
                tracing::warn!(
                    session = %clip.session_id,
                    bytes = data.len(),
                    "OSC 52 write refusé (taille > limite)"
                );
                return;
            }
            let Ok(text) = String::from_utf8(data) else {
                return;
            };
            let bytes = text.len();
            tauri::async_runtime::spawn_blocking(move || {
                if let Ok(mut cb) = arboard::Clipboard::new() {
                    let _ = cb.set_text(text);
                }
            });
            if let Err(e) = haraka_core::audit::append(
                &clip.data_dir,
                "osc52_write",
                Some(&clip.session_id),
                Some(&format!("bytes={bytes}")),
            ) {
                tracing::warn!(
                    action = "osc52_write",
                    "écriture du journal d'audit échouée : {e}"
                );
            }
        }
        Osc52Op::Query { clipboard } => {
            if !clip.policy.l2r {
                tracing::debug!(session = %clip.session_id, "OSC 52 query refusée (politique)");
                return;
            }
            let clip = clip.clone();
            tauri::async_runtime::spawn(async move {
                let text = tauri::async_runtime::spawn_blocking(|| {
                    arboard::Clipboard::new()
                        .ok()
                        .and_then(|mut cb| cb.get_text().ok())
                        .unwrap_or_default()
                })
                .await
                .unwrap_or_default();
                if text.is_empty() || text.len() > clip.osc52_max {
                    if let Err(e) = haraka_core::audit::append(
                        &clip.data_dir,
                        "osc52_query",
                        Some(&clip.session_id),
                        Some(&format!("bytes={} refusée", text.len())),
                    ) {
                        tracing::warn!(
                            action = "osc52_query",
                            "écriture du journal d'audit échouée : {e}"
                        );
                    }
                    return;
                }
                if let Err(e) = haraka_core::audit::append(
                    &clip.data_dir,
                    "osc52_query",
                    Some(&clip.session_id),
                    Some(&format!("bytes={}", text.len())),
                ) {
                    tracing::warn!(
                        action = "osc52_query",
                        "écriture du journal d'audit échouée : {e}"
                    );
                }
                let resp = haraka_core::osc52::query_response(&clipboard, text.as_bytes());
                let _ = clip
                    .sessions
                    .write(&clip.session_id, resp.into_bytes())
                    .await;
            });
        }
    }
}

fn flush_output(buf: &mut String, sink: &OutputSink) {
    if buf.is_empty() {
        return;
    }
    let text = std::mem::take(buf);
    tracing::debug!(chars = text.len(), "sortie terminal (lot)");
    match sink {
        #[cfg(target_os = "linux")]
        OutputSink::Vte {
            ptr,
            alive,
            buf,
            in_flight,
        } => {
            {
                let mut b = lock(buf);
                b.push_str(&text);
                // Borne dure : si le thread GTK ne rend plus depuis longtemps,
                // on tronque plutôt que d'exploser la mémoire (htop se
                // redessine entièrement au rafraîchissement suivant).
                if b.len() > 16 * 1024 * 1024 {
                    tracing::warn!("tampon terminal saturé (>16 Mo) — flux tronqué");
                    b.clear();
                    b.push_str("\r\n\x1b[31m[flux tronqué : retard d'affichage]\x1b[0m\r\n");
                }
            }
            crate::vte::schedule_feed(*ptr, alive, buf, in_flight);
        }
    }
}

#[cfg(test)]
mod tests {
    /// Reproduit le bug du terminal vide : decode_to_string avec un String
    /// de capacité 0 n'émet rien ; avec capacité pré-allouée, tout sort.
    #[test]
    fn decode_utf8_terminal_chunks() {
        let mut decoder = encoding_rs::UTF_8.new_decoder_without_bom_handling();
        let mut out = String::new();
        for chunk in [
            b"Hello ".as_slice(),
            b"world\r\n\x1b[32m$ \x1b[0m".as_slice(),
        ] {
            let cap = decoder
                .max_utf8_buffer_length(chunk.len())
                .unwrap_or(chunk.len() * 3 + 8);
            let mut text = String::with_capacity(cap.max(8));
            let (result, read, _errs) = decoder.decode_to_string(chunk, &mut text, false);
            assert_eq!(result, encoding_rs::CoderResult::InputEmpty);
            assert_eq!(read, chunk.len());
            assert!(!text.is_empty(), "chunk avalé silencieusement");
            out.push_str(&text);
        }
        assert!(out.contains("Hello world"));
        assert!(out.contains("\x1b[32m"));
    }

    #[test]
    fn zero_capacity_string_swallows_everything() {
        // Preuve du bug d'origine : String::new() → 0 caractère émis.
        let mut decoder = encoding_rs::UTF_8.new_decoder_without_bom_handling();
        let mut text = String::new();
        let (_result, _read, _errs) = decoder.decode_to_string(b"Hello world", &mut text, false);
        assert!(text.is_empty(), "ce test documente le bug corrigé");
    }
}
