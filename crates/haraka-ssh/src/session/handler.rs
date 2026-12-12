use super::connect::run_session;
use super::manager::ManagerInner;
use super::types::{EventTx, OpenRequest, SessionEvent, SharedOutput};
use crate::sync::lock;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use haraka_core::knownhosts::{self, KnownHostStatus};
use russh::client;
use russh::keys::{HashAlg, PublicKeyOrCertificate};
use russh::{Channel, ChannelId};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::{Mutex, oneshot};
use uuid::Uuid;

pub(crate) struct SshHandler {
    pub(super) session_id: String,
    pub(super) host: String,
    pub(super) port: u16,
    pub(super) is_hop: bool,
    pub(super) known_hosts: PathBuf,
    pub(super) inner: Arc<Mutex<ManagerInner>>,
    pub(super) events: EventTx,
    pub(super) output: SharedOutput,
    pub(super) closed: Arc<AtomicBool>,
    pub(super) request: OpenRequest,
    pub(super) rejected: Arc<AtomicBool>,
    /// Clé d'hôte changée : blocage dur, aucune acceptation possible depuis la session.
    pub(super) key_changed: Arc<AtomicBool>,
    /// Motif d'un refus décidé par la vérification de clé d'hôte (known_hosts illisible, clé révoquée).
    pub(super) block_reason: Arc<std::sync::Mutex<Option<String>>>,
    /// Identifiant du canal shell : seules ses données vont au terminal. Les
    /// autres canaux (SFTP) ont leurs propres lecteurs ; sans ce filtre, les
    /// octets SFTP seraient injectés dans l'affichage du terminal.
    pub(super) shell_channel: Arc<std::sync::Mutex<Option<ChannelId>>>,
}

impl SshHandler {
    fn is_shell(&self, channel: ChannelId) -> bool {
        *lock(&self.shell_channel) == Some(channel)
    }

    async fn verify_host_key(&mut self, key: &PublicKeyOrCertificate) -> bool {
        let public = key.public_key();
        let key_type = public.algorithm().as_str().to_string();
        let Ok(blob) = public.to_bytes() else {
            return false;
        };
        let key_b64 = B64.encode(&blob);
        let fingerprint = format!("{}", public.fingerprint(HashAlg::Sha256));
        let status = knownhosts::check(
            &self.known_hosts,
            &self.host,
            self.port,
            &key_type,
            &key_b64,
        );
        // Fail-closed : un known_hosts illisible ne doit JAMAIS retomber sur « première connexion ».
        let status = match status {
            Ok(s) => s,
            Err(e) => {
                *lock(&self.block_reason) = Some(format!(
                    "known_hosts illisible ({e}) : connexion refusée par sécurité"
                ));
                return false;
            }
        };
        let (kind, old_fingerprint) = match status {
            KnownHostStatus::Match => return true,
            KnownHostStatus::Revoked => {
                *lock(&self.block_reason) = Some(
                    "clé d'hôte révoquée (@revoked dans known_hosts) : connexion refusée".into(),
                );
                return false;
            }
            KnownHostStatus::Unknown => ("unknown", None),
            KnownHostStatus::Changed { old_fingerprint } => {
                // Blocage dur (anti-MITM) : aucun prompt d'acceptation n'est enregistré, donc
                // aucune réponse ne peut débloquer la connexion. Le remplacement passe par
                // l'oubli explicite de l'hôte (Paramètres → known_hosts).
                self.key_changed.store(true, Ordering::SeqCst);
                let _ = self.events.send(SessionEvent::HostKeyPrompt {
                    session: self.session_id.clone(),
                    prompt_id: Uuid::new_v4().to_string(),
                    host: self.host.clone(),
                    port: self.port,
                    kind: "changed".to_string(),
                    fingerprint,
                    old_fingerprint: Some(old_fingerprint),
                });
                return false;
            }
        };
        let prompt_id = Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        self.inner
            .lock()
            .await
            .pending
            .hostkey
            .insert(prompt_id.clone(), tx);
        let _ = self.events.send(SessionEvent::HostKeyPrompt {
            session: self.session_id.clone(),
            prompt_id,
            host: self.host.clone(),
            port: self.port,
            kind: kind.to_string(),
            fingerprint,
            old_fingerprint,
        });
        let decision = match tokio::time::timeout(Duration::from_secs(300), rx).await {
            Ok(Ok(d)) => d,
            _ => {
                self.rejected.store(true, Ordering::SeqCst);
                return false;
            }
        };
        if decision.accept && decision.remember {
            let _ = knownhosts::learn(
                &self.known_hosts,
                &self.host,
                self.port,
                &key_type,
                &key_b64,
            );
        }
        if !decision.accept {
            self.rejected.store(true, Ordering::SeqCst);
        }
        decision.accept
    }
}

impl client::Handler for SshHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> std::result::Result<bool, Self::Error> {
        Ok(self.verify_host_key(server_public_key).await)
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut client::Session,
    ) -> std::result::Result<(), Self::Error> {
        if !self.is_hop && self.is_shell(channel) {
            let mut inner = self.inner.lock().await;
            if !inner.idents.contains_key(&self.session_id) {
                let id = String::from_utf8_lossy(session.remote_sshid()).into_owned();
                inner.idents.insert(self.session_id.clone(), id);
            }
            drop(inner);
            let _ = self.output.lock().await.send(data.to_vec());
        }
        Ok(())
    }

    async fn extended_data(
        &mut self,
        channel: ChannelId,
        _ext: u32,
        data: &[u8],
        _session: &mut client::Session,
    ) -> std::result::Result<(), Self::Error> {
        if !self.is_hop && self.is_shell(channel) {
            let _ = self.output.lock().await.send(data.to_vec());
        }
        Ok(())
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<client::Msg>,
        _connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> std::result::Result<(), Self::Error> {
        // Tunnel distant (-R) : route la connexion vers le tunnel du port annoncé ;
        // sans tunnel correspondant (ou sur un saut intermédiaire) : refus.
        let target = if self.is_hop {
            None
        } else {
            let registry = self.inner.lock().await.forwards.clone();
            let reg = lock(&registry);
            reg.get(&(self.session_id.clone(), connected_port)).cloned()
        };
        match target {
            Some(tx) => {
                reply.accept().await;
                let _ = tx.send(crate::tunnel::ForwardedConn { channel });
            }
            None => {
                reply
                    .reject(russh::ChannelOpenFailure::AdministrativelyProhibited)
                    .await
            }
        }
        Ok(())
    }

    async fn auth_banner(
        &mut self,
        banner: &str,
        _session: &mut client::Session,
    ) -> std::result::Result<(), Self::Error> {
        let _ = self.events.send(SessionEvent::Banner {
            session: self.session_id.clone(),
            text: banner.to_string(),
        });
        Ok(())
    }

    async fn exit_status(
        &mut self,
        _channel: ChannelId,
        exit_status: u32,
        _session: &mut client::Session,
    ) -> std::result::Result<(), Self::Error> {
        let _ = self.events.send(SessionEvent::ExitStatus {
            session: self.session_id.clone(),
            code: exit_status,
        });
        Ok(())
    }

    async fn channel_eof(
        &mut self,
        _channel: ChannelId,
        _session: &mut client::Session,
    ) -> std::result::Result<(), Self::Error> {
        Ok(())
    }

    async fn disconnected(
        &mut self,
        reason: russh::client::DisconnectReason<Self::Error>,
    ) -> std::result::Result<(), Self::Error> {
        if self.is_hop || self.closed.load(Ordering::SeqCst) {
            return Ok(());
        }
        let detail = match &reason {
            russh::client::DisconnectReason::ReceivedDisconnect(info) => {
                format!("déconnexion serveur : {info:?}")
            }
            russh::client::DisconnectReason::Error(e) => format!("erreur : {e}"),
        };
        self.closed.store(true, Ordering::SeqCst);
        self.inner.lock().await.sessions.remove(&self.session_id);
        let _ = self.events.send(SessionEvent::Closed {
            session: self.session_id.clone(),
            reason: detail,
        });
        if self.request.reconnect.enabled {
            let closed = Arc::new(AtomicBool::new(false));
            tokio::spawn(run_session(
                self.inner.clone(),
                self.events.clone(),
                self.request.clone(),
                self.output.clone(),
                closed,
            ));
        }
        Ok(())
    }
}
