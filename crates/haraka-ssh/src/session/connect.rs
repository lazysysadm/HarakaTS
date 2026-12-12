use super::handler::SshHandler;
use super::manager::{ManagerInner, SessionEntry};
use super::types::{
    AuthMaterial, BoxStream, EventTx, HopConfig, OpenRequest, PromptDto, SessionEvent, SharedOutput,
};
use crate::error::{Result, SshError};
use crate::sync::lock;
use russh::client::{self, AuthResult, Handle, KeyboardInteractiveAuthResponse};
use russh::keys::agent::client::AgentClient;
use russh::keys::{Algorithm, PrivateKeyWithHashAlg, decode_secret_key};
use russh::{Channel, ChannelId, Disconnect};
use secrecy::ExposeSecret;
use secrecy::SecretString;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::{Mutex, oneshot};
use uuid::Uuid;

/// Déconnexion avec délai maximum : une boucle russh qui ne répond plus ne doit pas bloquer l'appelant.
pub(super) async fn disconnect_bounded(handle: &Handle<SshHandler>, reason: &str) {
    let _ = tokio::time::timeout(
        Duration::from_secs(2),
        handle.disconnect(Disconnect::ByApplication, reason, ""),
    )
    .await;
}

pub(super) async fn run_session(
    inner: Arc<Mutex<ManagerInner>>,
    events: EventTx,
    req: OpenRequest,
    output: SharedOutput,
    closed: Arc<AtomicBool>,
) {
    let mut attempt: u32 = 0;
    loop {
        if closed.load(Ordering::SeqCst) {
            return;
        }
        let state = if attempt == 0 {
            "connecting"
        } else {
            "reconnecting"
        };
        let _ = events.send(SessionEvent::State {
            session: req.session_id.clone(),
            state: state.into(),
            detail: None,
        });
        inner
            .lock()
            .await
            .states
            .insert(req.session_id.clone(), state.into());

        match connect_and_open(&inner, &events, &req, &output, &closed).await {
            Ok((handle, hops, channel)) => {
                // russh livre chaque message du canal à la fois au Handler ET à la
                // file interne du Channel (bornée à `channel_buffer_size` = 100,
                // `chan.send().await` dans la boucle de session). Si personne ne lit
                // cette file, la boucle se bloque définitivement au ~100e message :
                // plus aucune sortie, plus de window_change (gel de htop). On
                // sépare donc le canal et on draine la moitié lecture ; la sortie
                // terminal continue de passer par `Handler::data`.
                let (mut read_half, write_half) = channel.split();
                let drain_sid = req.session_id.clone();
                tokio::spawn(async move {
                    while read_half.wait().await.is_some() {}
                    tracing::debug!(session = %drain_sid, "file de lecture du canal fermée");
                });
                let entry = SessionEntry {
                    handle: Arc::new(handle),
                    sftp: Arc::new(Mutex::new(None)),
                    hops,
                    channel: Arc::new(write_half),
                    request: req.clone(),
                    output: output.clone(),
                    closed: closed.clone(),
                };
                {
                    let mut guard = inner.lock().await;
                    guard.sessions.insert(req.session_id.clone(), entry);
                    guard
                        .states
                        .insert(req.session_id.clone(), "connected".into());
                }
                let _ = events.send(SessionEvent::State {
                    session: req.session_id.clone(),
                    state: "connected".into(),
                    detail: None,
                });
                tracing::info!(session = %req.session_id, "session SSH établie");
                return;
            }
            Err(err) => {
                let detail = err.to_string();
                tracing::warn!(
                    session = %req.session_id,
                    attempt,
                    error = %detail,
                    "échec de connexion SSH"
                );
                let _ = events.send(SessionEvent::State {
                    session: req.session_id.clone(),
                    state: "error".into(),
                    detail: Some(detail.clone()),
                });
                let retry = req.reconnect.enabled
                    && !closed.load(Ordering::SeqCst)
                    && attempt < req.reconnect.max_attempts
                    && !matches!(
                        err,
                        SshError::HostKeyRejected
                            | SshError::AuthFailed
                            | SshError::AuthRejected(_)
                    );
                if retry {
                    attempt += 1;
                    let backoff = (1u64 << attempt.min(5)).min(req.reconnect.backoff_max_s as u64);
                    tracing::info!(
                        session = %req.session_id,
                        attempt,
                        backoff_s = backoff,
                        "reconnexion SSH programmée"
                    );
                    tokio::time::sleep(Duration::from_secs(backoff)).await;
                    continue;
                }
                inner
                    .lock()
                    .await
                    .states
                    .insert(req.session_id.clone(), "closed".into());
                let _ = events.send(SessionEvent::Closed {
                    session: req.session_id.clone(),
                    reason: detail,
                });
                return;
            }
        }
    }
}

async fn connect_and_open(
    inner: &Arc<Mutex<ManagerInner>>,
    events: &EventTx,
    req: &OpenRequest,
    output: &SharedOutput,
    closed: &Arc<AtomicBool>,
) -> Result<(
    Handle<SshHandler>,
    Vec<Handle<SshHandler>>,
    Channel<client::Msg>,
)> {
    let chain: Vec<&HopConfig> = req
        .hops
        .iter()
        .chain(std::iter::once(&req.target))
        .collect();
    let mut hop_handles = Vec::new();
    let mut stream: Option<BoxStream> = None;
    let rejected = Arc::new(AtomicBool::new(false));
    let key_changed = Arc::new(AtomicBool::new(false));
    let block_reason: Arc<std::sync::Mutex<Option<String>>> = Arc::new(std::sync::Mutex::new(None));

    let shell_channel: Arc<std::sync::Mutex<Option<ChannelId>>> =
        Arc::new(std::sync::Mutex::new(None));
    for (i, hop) in chain.iter().enumerate() {
        let is_last = i == chain.len() - 1;
        let handler = SshHandler {
            session_id: req.session_id.clone(),
            host: hop.host.clone(),
            port: hop.port,
            is_hop: !is_last,
            known_hosts: req.known_hosts.clone(),
            inner: inner.clone(),
            events: events.clone(),
            output: output.clone(),
            closed: closed.clone(),
            request: req.clone(),
            rejected: rejected.clone(),
            key_changed: key_changed.clone(),
            block_reason: block_reason.clone(),
            shell_channel: shell_channel.clone(),
        };
        let config = Arc::new(client::Config {
            keepalive_interval: if req.keepalive_s > 0 {
                Some(Duration::from_secs(u64::from(req.keepalive_s)))
            } else {
                None
            },
            keepalive_max: 3,
            nodelay: true,
            ..Default::default()
        });
        let _ = events.send(SessionEvent::State {
            session: req.session_id.clone(),
            state: "authenticating".into(),
            detail: Some(format!("{}@{}:{}", hop.user, hop.host, hop.port)),
        });
        let connected = match stream.take() {
            Some(s) => client::connect_stream(config, s, handler).await,
            None => client::connect(config, (hop.host.as_str(), hop.port), handler).await,
        };
        let mut handle = match connected {
            Ok(h) => h,
            Err(e) => {
                if key_changed.load(Ordering::SeqCst) {
                    return Err(SshError::HostKeyChanged);
                }
                if let Some(reason) = lock(&block_reason).take() {
                    return Err(SshError::Connect(reason));
                }
                if rejected.load(Ordering::SeqCst) {
                    return Err(SshError::HostKeyRejected);
                }
                return Err(SshError::Connect(e.to_string()));
            }
        };
        authenticate(&mut handle, hop, inner, events, &req.session_id).await?;
        if is_last {
            let channel = handle.channel_open_session().await?;
            *lock(&shell_channel) = Some(channel.id());
            channel
                .request_pty(true, "xterm-256color", req.cols, req.rows, 0, 0, &[])
                .await?;
            channel.request_shell(true).await?;
            return Ok((handle, hop_handles, channel));
        }
        let next = chain[i + 1];
        let channel = handle
            .channel_open_direct_tcpip(next.host.clone(), u32::from(next.port), "127.0.0.1", 0)
            .await?;
        stream = Some(Box::new(channel.into_stream()));
        hop_handles.push(handle);
    }
    Err(SshError::Connect("chaîne vide".into()))
}

/// Mémorise les méthodes que le serveur propose encore après un refus.
fn note_offered(offered: &mut Option<Vec<String>>, result: &AuthResult) {
    if let AuthResult::Failure {
        remaining_methods, ..
    } = result
    {
        *offered = Some(
            remaining_methods
                .iter()
                .map(String::from)
                .collect::<Vec<_>>(),
        );
    }
}

/// Dialogue keyboard-interactive ; `Ok(true)` = authentifié.
async fn keyboard_interactive(
    handle: &mut Handle<SshHandler>,
    hop: &HopConfig,
    prefill: Option<&SecretString>,
    inner: &Arc<Mutex<ManagerInner>>,
    events: &EventTx,
    session_id: &str,
) -> Result<bool> {
    let mut response = match handle
        .authenticate_keyboard_interactive_start(hop.user.clone(), None)
        .await
    {
        Ok(r) => r,
        Err(_) => return Ok(false), // méthode non supportée par le serveur
    };
    let mut first = true;
    loop {
        match response {
            KeyboardInteractiveAuthResponse::Success => return Ok(true),
            KeyboardInteractiveAuthResponse::Failure { .. } => return Ok(false),
            KeyboardInteractiveAuthResponse::InfoRequest {
                name,
                instructions,
                prompts,
            } => {
                let auto = match prefill {
                    Some(p)
                        if first
                            && prompts.len() == 1
                            && prompts[0].prompt.to_lowercase().contains("password") =>
                    {
                        Some(p.expose_secret().to_string())
                    }
                    _ => None,
                };
                let answers = match auto {
                    Some(a) => zeroize::Zeroizing::new(vec![a]),
                    None => {
                        ask_auth_prompt(inner, events, session_id, &name, &instructions, &prompts)
                            .await?
                    }
                };
                first = false;
                response = match handle
                    .authenticate_keyboard_interactive_respond(answers.to_vec())
                    .await
                {
                    Ok(r) => r,
                    Err(_) => return Ok(false),
                };
            }
        }
    }
}

async fn authenticate(
    handle: &mut Handle<SshHandler>,
    hop: &HopConfig,
    inner: &Arc<Mutex<ManagerInner>>,
    events: &EventTx,
    session_id: &str,
) -> Result<()> {
    // Méthodes essayées et méthodes encore proposées par le serveur : sert au message d'erreur
    // et au repli sur une saisie de mot de passe.
    let mut tried: Vec<&'static str> = Vec::new();
    let mut offered: Option<Vec<String>> = None;
    let mut tried_kbd = false;
    for material in &hop.materials {
        match material {
            AuthMaterial::Agent => {
                let Ok(mut agent) = AgentClient::connect_env().await else {
                    tracing::debug!("agent SSH indisponible (SSH_AUTH_SOCK absent ou illisible)");
                    continue;
                };
                let Ok(identities) = agent.request_identities().await else {
                    tracing::debug!("agent SSH : liste des identités refusée");
                    continue;
                };
                if identities.is_empty() {
                    tracing::debug!("agent SSH : aucune identité chargée");
                }
                for identity in &identities {
                    let key = identity.public_key().into_owned();
                    if !tried.contains(&"agent SSH") {
                        tried.push("agent SSH");
                    }
                    match handle
                        .authenticate_publickey_with(hop.user.clone(), key, None, &mut agent)
                        .await
                    {
                        Ok(AuthResult::Success) => return Ok(()),
                        Ok(r) => note_offered(&mut offered, &r),
                        Err(_) => continue,
                    }
                }
            }
            AuthMaterial::Key { pem, passphrase } => {
                let key = decode_secret_key(
                    pem.expose_secret(),
                    passphrase.as_ref().map(|p| p.expose_secret()),
                )
                .map_err(|_| SshError::InvalidKey)?;
                let mut with_alg = PrivateKeyWithHashAlg::new(Arc::new(key.clone()), None);
                if matches!(key.algorithm(), Algorithm::Rsa { .. })
                    && let Ok(Some(Some(alg))) = handle.best_supported_rsa_hash().await
                {
                    with_alg = PrivateKeyWithHashAlg::new(Arc::new(key), Some(alg));
                }
                tried.push("clé privée");
                match handle
                    .authenticate_publickey(hop.user.clone(), with_alg)
                    .await
                {
                    Ok(AuthResult::Success) => return Ok(()),
                    Ok(r) => note_offered(&mut offered, &r),
                    Err(_) => continue,
                }
            }
            AuthMaterial::Password(password) => {
                tried.push("mot de passe");
                match handle
                    .authenticate_password(hop.user.clone(), password.expose_secret())
                    .await
                {
                    Ok(AuthResult::Success) => return Ok(()),
                    Ok(r) => note_offered(&mut offered, &r),
                    Err(_) => continue,
                }
            }
            AuthMaterial::KeyboardInteractive { prefill } => {
                tried.push("keyboard-interactive");
                tried_kbd = true;
                if keyboard_interactive(handle, hop, prefill.as_ref(), inner, events, session_id)
                    .await?
                {
                    return Ok(());
                }
            }
        }
    }

    // Repli : les méthodes configurées ont échoué. Si le serveur accepte encore le mot de passe
    // (ou si on ne sait pas), on le demande à l'utilisateur plutôt que d'échouer sèchement.
    let server_has = |m: &str| offered.as_ref().is_none_or(|o| o.iter().any(|x| x == m));
    if server_has("password") {
        let prompt = russh::client::Prompt {
            prompt: format!("Mot de passe de {}@{} :", hop.user, hop.host),
            echo: false,
        };
        let answers = ask_auth_prompt(
            inner,
            events,
            session_id,
            "Authentification",
            "La méthode configurée a été refusée par le serveur. Saisir le mot de passe pour continuer.",
            &[prompt],
        )
        .await?;
        if let Some(pw) = answers.first().filter(|p| !p.is_empty()) {
            tried.push("mot de passe saisi");
            match handle.authenticate_password(hop.user.clone(), pw).await {
                Ok(AuthResult::Success) => return Ok(()),
                Ok(r) => note_offered(&mut offered, &r),
                Err(_) => {}
            }
        }
    }
    if !tried_kbd
        && offered
            .as_ref()
            .is_some_and(|o| o.iter().any(|x| x == "keyboard-interactive"))
    {
        tried.push("keyboard-interactive");
        if keyboard_interactive(handle, hop, None, inner, events, session_id).await? {
            return Ok(());
        }
    }

    let tried_txt = if tried.is_empty() {
        "aucune (aucun identifiant configuré)".to_string()
    } else {
        tried.join(", ")
    };
    let offered_txt = match &offered {
        Some(o) if !o.is_empty() => o.join(", "),
        _ => "inconnues".to_string(),
    };
    Err(SshError::AuthRejected(format!(
        "{}@{} — méthodes essayées : {tried_txt} ; méthodes proposées par le serveur : {offered_txt}",
        hop.user, hop.host
    )))
}

async fn ask_auth_prompt(
    inner: &Arc<Mutex<ManagerInner>>,
    events: &EventTx,
    session_id: &str,
    name: &str,
    instructions: &str,
    prompts: &[russh::client::Prompt],
) -> Result<zeroize::Zeroizing<Vec<String>>> {
    let prompt_id = Uuid::new_v4().to_string();
    let (tx, rx) = oneshot::channel();
    inner
        .lock()
        .await
        .pending
        .auth
        .insert(prompt_id.clone(), tx);
    let _ = events.send(SessionEvent::AuthPrompt {
        session: session_id.to_string(),
        prompt_id,
        name: name.to_string(),
        instructions: instructions.to_string(),
        prompts: prompts
            .iter()
            .map(|p| PromptDto {
                text: p.prompt.clone(),
                echo: p.echo,
            })
            .collect(),
    });
    match tokio::time::timeout(Duration::from_secs(300), rx).await {
        Ok(Ok(answers)) => Ok(zeroize::Zeroizing::new(answers)),
        _ => Err(SshError::PromptTimeout),
    }
}
