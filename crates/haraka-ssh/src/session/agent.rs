use russh::keys::HashAlg;
use russh::keys::agent::client::AgentClient;

/// Identité exposée par l'agent SSH local (clé publique seulement ; jamais de secret).
#[derive(Clone, Debug)]
pub struct AgentKey {
    pub algorithm: String,
    pub fingerprint: String,
    pub comment: String,
    pub certificate: bool,
}

/// État de l'agent SSH local (`SSH_AUTH_SOCK`) : `None` si indisponible, sinon ses identités
/// (y compris les clés matérielles `sk-…` FIDO2, dont la signature reste dans l'agent/le jeton).
pub async fn agent_keys() -> Option<Vec<AgentKey>> {
    use russh::keys::agent::AgentIdentity;
    let mut agent = AgentClient::connect_env().await.ok()?;
    let ids = agent.request_identities().await.ok()?;
    Some(
        ids.iter()
            .map(|id| {
                let key = id.public_key();
                let (comment, certificate) = match id {
                    AgentIdentity::PublicKey { comment, .. } => (comment.clone(), false),
                    AgentIdentity::Certificate { comment, .. } => (comment.clone(), true),
                };
                AgentKey {
                    algorithm: key.algorithm().as_str().to_string(),
                    fingerprint: format!("{}", key.fingerprint(HashAlg::Sha256)),
                    comment,
                    certificate,
                }
            })
            .collect(),
    )
}
