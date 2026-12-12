use serde::Serialize;

use super::CmdResult;

#[derive(Serialize)]
pub struct AgentKeyDto {
    pub algorithm: String,
    pub fingerprint: String,
    pub comment: String,
    pub certificate: bool,
    /// Clé matérielle FIDO2 (`sk-…`) : la signature reste dans le jeton.
    pub hardware: bool,
}

#[derive(Serialize)]
pub struct AgentStatusDto {
    pub available: bool,
    pub keys: Vec<AgentKeyDto>,
}

/// État de l'agent SSH local (lecture seule, aucun secret).
#[tauri::command]
pub async fn ssh_agent_status() -> CmdResult<AgentStatusDto> {
    Ok(match haraka_ssh::agent_keys().await {
        None => AgentStatusDto {
            available: false,
            keys: Vec::new(),
        },
        Some(keys) => AgentStatusDto {
            available: true,
            keys: keys
                .into_iter()
                .map(|k| AgentKeyDto {
                    hardware: k.algorithm.starts_with("sk-"),
                    algorithm: k.algorithm,
                    fingerprint: k.fingerprint,
                    comment: k.comment,
                    certificate: k.certificate,
                })
                .collect(),
        },
    })
}
