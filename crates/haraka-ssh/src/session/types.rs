use secrecy::SecretString;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Mutex, mpsc};

pub(super) type EventTx = mpsc::UnboundedSender<SessionEvent>;

pub(super) type OutputTx = mpsc::UnboundedSender<Vec<u8>>;

/// Sortie partageable : permet le ré-attachement (onglet détaché) en
/// remplaçant le canal de sortie sans recréer la session.
pub(super) type SharedOutput = Arc<Mutex<OutputTx>>;

pub(super) trait AsyncStream: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send> AsyncStream for T {}

pub(super) type BoxStream = Box<dyn AsyncStream>;

/// Matériau d'authentification résolu par le backend (jamais par l'UI).
#[derive(Clone)]
pub enum AuthMaterial {
    Password(SecretString),
    Key {
        pem: SecretString,
        passphrase: Option<SecretString>,
    },
    Agent,
    KeyboardInteractive {
        /// Mot de passe du credential, utilisé pour pré-remplir un prompt
        /// « password » unique (sinon les prompts vont à l'UI).
        prefill: Option<SecretString>,
    },
}

#[derive(Clone)]
pub struct HopConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub materials: Vec<AuthMaterial>,
}

#[derive(Clone)]
pub struct ReconnectPolicy {
    pub enabled: bool,
    pub max_attempts: u32,
    pub backoff_max_s: u32,
}

#[derive(Clone)]
pub struct OpenRequest {
    pub session_id: String,
    pub hops: Vec<HopConfig>,
    pub target: HopConfig,
    pub cols: u32,
    pub rows: u32,
    pub keepalive_s: u32,
    pub reconnect: ReconnectPolicy,
    pub known_hosts: PathBuf,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct PromptDto {
    pub text: String,
    pub echo: bool,
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionEvent {
    State {
        session: String,
        state: String,
        detail: Option<String>,
    },
    Banner {
        session: String,
        text: String,
    },
    AuthPrompt {
        session: String,
        prompt_id: String,
        name: String,
        instructions: String,
        prompts: Vec<PromptDto>,
    },
    HostKeyPrompt {
        session: String,
        prompt_id: String,
        host: String,
        port: u16,
        kind: String,
        fingerprint: String,
        old_fingerprint: Option<String>,
    },
    ExitStatus {
        session: String,
        code: u32,
    },
    Closed {
        session: String,
        reason: String,
    },
}

pub struct HostKeyDecision {
    pub accept: bool,
    pub remember: bool,
}
