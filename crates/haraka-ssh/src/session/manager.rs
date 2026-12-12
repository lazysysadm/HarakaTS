use super::connect::{disconnect_bounded, run_session};
use super::handler::SshHandler;
use super::types::{EventTx, HostKeyDecision, OpenRequest, OutputTx, SessionEvent, SharedOutput};
use crate::error::{Result, SshError};
use russh::ChannelWriteHalf;
use russh::client::{self, Handle};
use russh_sftp::client::SftpSession;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::{Mutex, mpsc, oneshot};

#[derive(Default)]
pub(super) struct Pending {
    pub(super) auth: HashMap<String, oneshot::Sender<Vec<String>>>,
    pub(super) hostkey: HashMap<String, oneshot::Sender<HostKeyDecision>>,
}

pub(super) struct SessionEntry {
    // Arc : `sftp()` ouvre un second canal (sous-système sftp) sur la même
    // connexion, hors du verrou global.
    pub(super) handle: Arc<Handle<SshHandler>>,
    /// Session SFTP ouverte à la demande (une par session SSH, pas de seconde
    /// authentification). Mutex tokio : ouverture mono-vol.
    pub(super) sftp: Arc<Mutex<Option<Arc<SftpSession>>>>,
    #[allow(dead_code)]
    pub(super) hops: Vec<Handle<SshHandler>>,
    // Arc : write/resize clonent le handle sous le verrou global puis
    // attendent le réseau HORS verrou (sinon une session bloquée gèle
    // toutes les autres, avec risque d'interblocage avec disconnected()).
    /// Moitié écriture du canal shell. La moitié lecture est drainée par une
    /// tâche dédiée (voir `run_session`) : sans cela le tampon interne de russh
    /// (100 messages) se remplit et la boucle de session SSH se bloque.
    pub(super) channel: Arc<ChannelWriteHalf<client::Msg>>,
    pub(super) request: OpenRequest,
    pub(super) output: SharedOutput,
    pub(super) closed: Arc<AtomicBool>,
}

#[derive(Default)]
pub(super) struct ManagerInner {
    pub(super) sessions: HashMap<String, SessionEntry>,
    pub(super) pending: Pending,
    pub(super) states: HashMap<String, String>,
    /// Identification SSH annoncée par le serveur (`SSH-2.0-OpenSSH_9.6`, `SSH-2.0-ROSSSH`…).
    pub(super) idents: HashMap<String, String>,
    /// Tunnels distants (-R) : connexions `forwarded-tcpip` -> tunnel (M7).
    pub(super) forwards: crate::tunnel::ForwardRegistry,
}

pub struct SessionManager {
    inner: Arc<Mutex<ManagerInner>>,
    events: EventTx,
}

impl SessionManager {
    pub fn new() -> (Self, mpsc::UnboundedReceiver<SessionEvent>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (
            Self {
                inner: Arc::new(Mutex::new(ManagerInner::default())),
                events: tx,
            },
            rx,
        )
    }

    fn emit(&self, ev: SessionEvent) {
        let _ = self.events.send(ev);
    }

    /// Ouvre une session (asynchrone : les événements suivent la progression).
    pub async fn open(&self, req: OpenRequest, output: OutputTx) -> Result<()> {
        let closed = Arc::new(AtomicBool::new(false));
        let inner = self.inner.clone();
        let events = self.events.clone();
        let output = Arc::new(Mutex::new(output));
        tokio::spawn(run_session(inner, events, req, output, closed));
        Ok(())
    }

    /// Remplace le canal de sortie (ré-attachement d'un onglet détaché).
    pub async fn set_output(&self, session: &str, output: OutputTx) -> Result<()> {
        let inner = self.inner.lock().await;
        let entry = inner
            .sessions
            .get(session)
            .ok_or_else(|| SshError::NotFound(session.to_string()))?;
        *entry.output.lock().await = output;
        Ok(())
    }

    pub async fn write(&self, session: &str, data: Vec<u8>) -> Result<()> {
        let (channel, closed) = {
            let inner = self.inner.lock().await;
            let entry = inner
                .sessions
                .get(session)
                .ok_or_else(|| SshError::NotFound(session.to_string()))?;
            (entry.channel.clone(), entry.closed.clone())
        };
        if closed.load(Ordering::SeqCst) {
            return Err(SshError::Closed);
        }
        channel.data_bytes(data).await.map_err(|_| SshError::Closed)
    }

    pub async fn resize(&self, session: &str, cols: u32, rows: u32) -> Result<()> {
        let channel = {
            let mut inner = self.inner.lock().await;
            let entry = inner
                .sessions
                .get_mut(session)
                .ok_or_else(|| SshError::NotFound(session.to_string()))?;
            // Mémorise la taille courante : une reconnexion recrée le PTY avec
            // les dernières dimensions, pas celles de l'ouverture initiale.
            entry.request.cols = cols;
            entry.request.rows = rows;
            entry.channel.clone()
        };
        tracing::debug!(session, cols, rows, "resize PTY → window_change");
        channel
            .window_change(cols, rows, 0, 0)
            .await
            .map_err(|_| SshError::Closed)
    }

    /// Session SFTP de la session SSH (ouverte à la première demande, puis
    /// réutilisée). Même connexion et même authentification que le terminal :
    /// second canal `session` + sous-système `sftp`. Le verrou global n'est
    /// tenu que le temps de cloner les poignées.
    pub async fn sftp(&self, session: &str) -> Result<Arc<SftpSession>> {
        let (handle, slot) = {
            let inner = self.inner.lock().await;
            let entry = inner
                .sessions
                .get(session)
                .ok_or_else(|| SshError::NotFound(session.to_string()))?;
            if entry.closed.load(Ordering::SeqCst) {
                return Err(SshError::Closed);
            }
            (entry.handle.clone(), entry.sftp.clone())
        };
        let mut guard = slot.lock().await;
        if let Some(existing) = guard.as_ref() {
            return Ok(existing.clone());
        }
        let channel = handle.channel_open_session().await?;
        channel.request_subsystem(true, "sftp").await?;
        // `into_stream` consomme le canal : ses messages sont lus en continu
        // par SftpSession (pas de file interne à drainer), et le Handler
        // ignore ce canal (cf. `SshHandler::data`).
        let sftp = SftpSession::new(channel.into_stream())
            .await
            .map_err(|e| SshError::Sftp(e.to_string()))?;
        let sftp = Arc::new(sftp);
        *guard = Some(sftp.clone());
        tracing::info!(session, "session SFTP ouverte (même connexion SSH)");
        Ok(sftp)
    }

    /// Poignée SSH + registre des redirections distantes, pour les tunnels (M7).
    pub(crate) async fn tunnel_ctx(
        &self,
        session: &str,
    ) -> Result<(Arc<Handle<SshHandler>>, crate::tunnel::ForwardRegistry)> {
        let inner = self.inner.lock().await;
        let entry = inner
            .sessions
            .get(session)
            .ok_or_else(|| SshError::NotFound(session.to_string()))?;
        if entry.closed.load(Ordering::SeqCst) {
            return Err(SshError::Closed);
        }
        Ok((entry.handle.clone(), inner.forwards.clone()))
    }

    /// La poignée donnée est-elle toujours celle de la session (ni fermée ni
    /// remplacée par une reconnexion) ?
    pub(crate) async fn is_current(&self, session: &str, handle: &Arc<Handle<SshHandler>>) -> bool {
        let inner = self.inner.lock().await;
        inner
            .sessions
            .get(session)
            .is_some_and(|e| Arc::ptr_eq(&e.handle, handle) && !e.closed.load(Ordering::SeqCst))
    }

    /// Oublie la session SFTP (canal cassé) : la prochaine demande en rouvre une.
    pub async fn sftp_invalidate(&self, session: &str) {
        let slot = {
            let inner = self.inner.lock().await;
            inner.sessions.get(session).map(|e| e.sftp.clone())
        };
        if let Some(slot) = slot {
            *slot.lock().await = None;
        }
    }

    pub async fn close(&self, session: &str) -> Result<()> {
        // Le verrou global ne doit JAMAIS être tenu pendant `disconnect` : l'envoi peut attendre la
        // boucle russh, elle-même parfois en attente de ce verrou (handler), et toute nouvelle
        // connexion resterait bloquée sur `inner.lock()` (terminal vide à la reconnexion).
        let entry = {
            let mut inner = self.inner.lock().await;
            let Some(entry) = inner.sessions.remove(session) else {
                return Err(SshError::NotFound(session.to_string()));
            };
            entry.closed.store(true, Ordering::SeqCst);
            inner.states.insert(session.to_string(), "closed".into());
            entry
        };
        disconnect_bounded(&entry.handle, "fermeture").await;
        self.emit(SessionEvent::Closed {
            session: session.to_string(),
            reason: "fermée par l'utilisateur".into(),
        });
        Ok(())
    }

    /// Ferme toutes les sessions (verrouillage du coffre).
    pub async fn close_all(&self) {
        let entries: Vec<(String, SessionEntry)> = {
            let mut inner = self.inner.lock().await;
            let ids: Vec<String> = inner.sessions.keys().cloned().collect();
            let entries = ids
                .into_iter()
                .filter_map(|id| inner.sessions.remove(&id).map(|e| (id, e)))
                .collect();
            inner.states.clear();
            inner.pending.auth.clear();
            inner.pending.hostkey.clear();
            entries
        };
        for (id, entry) in entries {
            entry.closed.store(true, Ordering::SeqCst);
            disconnect_bounded(&entry.handle, "verrouillage").await;
            self.emit(SessionEvent::Closed {
                session: id,
                reason: "coffre verrouillé".into(),
            });
        }
    }

    pub async fn reconnect(&self, session: &str) -> Result<()> {
        let inner_guard = self.inner.lock().await;
        let entry = inner_guard
            .sessions
            .get(session)
            .ok_or_else(|| SshError::NotFound(session.to_string()))?;
        let req = entry.request.clone();
        let output = entry.output.clone();
        entry.closed.store(true, Ordering::SeqCst);
        let closed = Arc::new(AtomicBool::new(false));
        let inner = self.inner.clone();
        let events = self.events.clone();
        drop(inner_guard);
        tokio::spawn(run_session(inner, events, req, output, closed));
        Ok(())
    }

    pub async fn respond_auth(&self, prompt_id: &str, answers: Vec<String>) -> Result<()> {
        let mut inner = self.inner.lock().await;
        let tx = inner
            .pending
            .auth
            .remove(prompt_id)
            .ok_or_else(|| SshError::NotFound(prompt_id.to_string()))?;
        let _ = tx.send(answers);
        Ok(())
    }

    pub async fn respond_hostkey(&self, prompt_id: &str, decision: HostKeyDecision) -> Result<()> {
        let mut inner = self.inner.lock().await;
        let tx = inner
            .pending
            .hostkey
            .remove(prompt_id)
            .ok_or_else(|| SshError::NotFound(prompt_id.to_string()))?;
        let _ = tx.send(decision);
        Ok(())
    }

    /// Identification SSH du serveur de la session (connue dès la première sortie du shell).
    pub async fn server_ident(&self, session: &str) -> Option<String> {
        self.inner.lock().await.idents.get(session).cloned()
    }

    pub async fn states(&self) -> HashMap<String, String> {
        self.inner.lock().await.states.clone()
    }
}
