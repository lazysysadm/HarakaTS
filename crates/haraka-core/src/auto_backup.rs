//! Sauvegarde automatique du coffre vers un dossier externe choisi par
//! l'utilisateur (disque externe, NAS, dossier synchronisé…). Le coffre étant
//! déjà chiffré par la passphrase maître, la copie est **brute** : aucune clé,
//! aucun déchiffrement, aucun nouveau secret. Le déclenchement (après un
//! enregistrement réussi, hors du chemin critique) vit côté application ; ce
//! module fournit la décision et la logique de copie, testables sans Tauri.

use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use chrono::Local;

use crate::model::Settings;
use crate::store::set_private_file;

/// Motif exact des copies externes (la rotation ne touche à aucun autre fichier).
pub const PREFIX: &str = "harakats-vault-";
pub const EXTENSION: &str = ".hrk";
/// Intervalle minimal par défaut entre deux copies automatiques, en minutes
/// (pas une copie par enregistrement). Réglable de 1 minute à 24 h.
pub const DEFAULT_INTERVAL_MIN: u32 = 10;
pub const INTERVAL_MIN: u32 = 1;
pub const INTERVAL_MAX: u32 = 1440;
/// Bornes du nombre de copies conservées.
pub const KEEP_MIN: u32 = 1;
pub const KEEP_MAX: u32 = 100;

/// Échec de la sauvegarde automatique. Volontairement sans chemin complet ni
/// contenu : ces messages alimentent le journal d'audit et l'interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoBackupError {
    /// Le dossier de destination n'existe pas ou n'est pas un répertoire.
    DirMissing,
    /// Le fichier du coffre n'a pas pu être lu.
    Unreadable,
    /// Écriture impossible (droits insuffisants, disque plein…).
    WriteFailed,
}

impl AutoBackupError {
    /// Code sémantique stable (journal d'audit, interface).
    pub fn kind(self) -> &'static str {
        match self {
            Self::DirMissing => "dir-missing",
            Self::Unreadable => "unreadable",
            Self::WriteFailed => "write-failed",
        }
    }
}

impl fmt::Display for AutoBackupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.kind())
    }
}

impl From<std::io::Error> for AutoBackupError {
    fn from(_: std::io::Error) -> Self {
        Self::WriteFailed
    }
}

/// Nombre de copies à conserver, borné (une valeur hors bornes n'efface pas tout).
pub fn keep_clamped(keep: u32) -> u32 {
    keep.clamp(KEEP_MIN, KEEP_MAX)
}

/// Intervalle minimal entre deux copies, borné (0 ou valeur absurde → bornes).
pub fn interval_clamped(minutes: u32) -> Duration {
    Duration::from_secs(u64::from(minutes.clamp(INTERVAL_MIN, INTERVAL_MAX)) * 60)
}

/// Paramètres effectifs de la copie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub dir: String,
    pub keep: u32,
    pub interval: Duration,
}

/// Paramètres effectifs de la copie : `None` = rien à faire (fonction
/// désactivée, ou dossier absent/vide). Décision testable sans Tauri.
pub fn plan(settings: &Settings) -> Option<Plan> {
    if !settings.auto_backup_enabled {
        return None;
    }
    let dir = settings.auto_backup_dir.as_deref()?.trim();
    if dir.is_empty() {
        return None;
    }
    Some(Plan {
        dir: dir.to_string(),
        keep: keep_clamped(settings.auto_backup_keep),
        interval: interval_clamped(settings.auto_backup_interval_min),
    })
}

/// Une copie est due : aucune copie précédente, ou intervalle minimal écoulé.
pub fn due(last: Option<SystemTime>, now: SystemTime, interval: Duration) -> bool {
    match last {
        None => true,
        // Horloge revenue en arrière : on attend plutôt que de recopier à chaque enregistrement.
        Some(last) => now
            .duration_since(last)
            .map(|d| d >= interval)
            .unwrap_or(false),
    }
}

/// Copie le fichier du coffre tel quel vers `dir`, puis fait tourner les copies.
/// Retourne le **nom** (sans chemin) du fichier créé. Ne panique jamais : un
/// échec est une erreur valeur, l'enregistrement du coffre reste intact.
pub fn copy(
    vault: &Path,
    dir: &Path,
    keep: u32,
    now: SystemTime,
) -> Result<String, AutoBackupError> {
    if !dir.is_dir() {
        return Err(AutoBackupError::DirMissing);
    }
    let bytes = fs::read(vault).map_err(|_| AutoBackupError::Unreadable)?;
    let name = format!("{PREFIX}{}{EXTENSION}", stamp(now));
    write_exclusive(&dir.join(&name), &bytes)?;
    // La copie existe : un échec de rotation (suppression refusée…) ne doit pas
    // la faire passer pour un échec. Les anciennes copies seront retentées à la suivante.
    let _ = rotate(dir, keep);
    Ok(name)
}

/// Horodatage local `AAAAMMJJ-HHMMSS` : tri lexicographique = ordre chronologique.
fn stamp(now: SystemTime) -> String {
    let dt: chrono::DateTime<Local> = now.into();
    dt.format("%Y%m%d-%H%M%S").to_string()
}

/// Écriture sûre : temporaire 0600 à côté de la cible (création exclusive, fsync),
/// puis création de la cible par lien dur — atomique et **n'écrase jamais** un
/// fichier existant. Si la cible existe déjà (deux copies dans la même seconde),
/// c'est bénin : une copie portant ce nom existe déjà. Sur un système de fichiers
/// sans liens durs (FAT/exFAT, certains partages réseau), repli sur un renommage.
fn write_exclusive(target: &Path, bytes: &[u8]) -> Result<(), AutoBackupError> {
    write_exclusive_with(target, bytes, |from, to| fs::hard_link(from, to))
}

/// Cœur de `write_exclusive`, avec la création de la cible injectable (tests du repli).
fn write_exclusive_with(
    target: &Path,
    bytes: &[u8],
    link: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), AutoBackupError> {
    let tmp = target.with_extension("hrk.part");
    let write = || -> std::io::Result<()> {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    };
    if write().is_err() {
        let _ = fs::remove_file(&tmp);
        return Err(AutoBackupError::WriteFailed);
    }
    let published = match link(&tmp, target) {
        Ok(()) => Ok(()),
        // Une copie de même nom existe déjà : bénin, rien à faire.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        // Pas de liens durs : renommage, sauf si la cible est apparue entre-temps.
        Err(_) if target.exists() => Ok(()),
        Err(_) => fs::rename(&tmp, target).map_err(|_| AutoBackupError::WriteFailed),
    };
    // Après un renommage réussi le temporaire n'existe plus ; sinon on le retire.
    let _ = fs::remove_file(&tmp);
    published?;
    let _ = set_private_file(target);
    Ok(())
}

/// Fichier correspondant exactement au motif des copies (`harakats-vault-<horodatage>.hrk`).
fn matches_pattern(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let Some(stamp) = name
        .strip_prefix(PREFIX)
        .and_then(|n| n.strip_suffix(EXTENSION))
    else {
        return false;
    };
    // Horodatage exact `AAAAMMJJ-HHMMSS` : un fichier de l'utilisateur qui
    // commence par le préfixe (`harakats-vault-important.hrk`) n'est jamais
    // compté comme une copie ni supprimé par la rotation.
    stamp.len() == 15
        && stamp.bytes().enumerate().all(|(i, b)| {
            if i == 8 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
}

/// Rotation : conserve les `keep` copies les plus récentes (tri par nom) et
/// supprime les plus anciennes. **Aucun autre fichier du dossier n'est touché.**
fn rotate(dir: &Path, keep: u32) -> Result<(), AutoBackupError> {
    let mut copies: Vec<PathBuf> = fs::read_dir(dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && matches_pattern(p))
        .collect();
    copies.sort();
    let keep = keep_clamped(keep) as usize;
    if copies.len() > keep {
        for path in &copies[..copies.len() - keep] {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(p: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn copy_creates_named_private_file() {
        let tmp = tempfile::tempdir().unwrap();
        let vault = tmp.path().join("vault.hrk");
        fs::write(&vault, b"enveloppe-chiffree").unwrap();
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_765_000_000);
        let name = copy(&vault, tmp.path(), 10, now).unwrap();
        assert!(name.starts_with(PREFIX));
        assert!(name.ends_with(EXTENSION));
        // AAAAMMJJ-HHMMSS : 15 caractères entre préfixe et extension.
        assert_eq!(name.len(), PREFIX.len() + 15 + EXTENSION.len());
        let stamp = &name[PREFIX.len()..name.len() - EXTENSION.len()];
        chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%d-%H%M%S").unwrap();
        let path = tmp.path().join(&name);
        assert_eq!(fs::read(&path).unwrap(), b"enveloppe-chiffree");
        #[cfg(unix)]
        assert_eq!(mode(&path), 0o600);
        // Aucun fichier temporaire résiduel.
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
    }

    #[test]
    fn copy_never_overwrites_existing_file() {
        let tmp = tempfile::tempdir().unwrap();
        let vault = tmp.path().join("vault.hrk");
        fs::write(&vault, b"nouveau").unwrap();
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_765_000_000);
        let name = copy(&vault, tmp.path(), 10, now).unwrap();
        let target = tmp.path().join(&name);
        fs::write(&target, b"ancien").unwrap();
        // Même horodatage : la copie ne doit pas écraser.
        copy(&vault, tmp.path(), 10, now).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"ancien");
    }

    #[test]
    fn rotation_removes_only_pattern_files() {
        let tmp = tempfile::tempdir().unwrap();
        for i in 0..12 {
            let name = format!("{PREFIX}20260101-{i:06}{EXTENSION}");
            fs::write(tmp.path().join(name), b"copie").unwrap();
        }
        // Fichiers qui ne correspondent pas au motif : intouchables.
        fs::write(tmp.path().join("vault.hrk"), b"coffre").unwrap();
        fs::write(tmp.path().join("notes.txt"), b"notes").unwrap();
        fs::write(tmp.path().join("harakats-vault-cassé.txt"), b"x").unwrap();
        // Motif vide : pas un horodatage, exclu de la rotation.
        fs::write(tmp.path().join("harakats-vault-.hrk"), b"vide").unwrap();
        // Commence par le préfixe et finit par l'extension, mais n'est pas un horodatage.
        fs::write(tmp.path().join("harakats-vault-important.hrk"), b"perso").unwrap();

        let mut copies: Vec<_> = fs::read_dir(tmp.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| {
                n.starts_with(PREFIX) && n.ends_with(EXTENSION) && n != "harakats-vault-.hrk"
            })
            .collect();
        copies.sort();
        rotate(tmp.path(), 5).unwrap();

        for name in &copies[..7] {
            assert!(
                !tmp.path().join(name).exists(),
                "{name} devait être supprimé"
            );
        }
        for name in &copies[7..] {
            assert!(
                tmp.path().join(name).exists(),
                "{name} devait être conservé"
            );
        }
        assert!(tmp.path().join("vault.hrk").exists());
        assert!(tmp.path().join("notes.txt").exists());
        assert!(tmp.path().join("harakats-vault-cassé.txt").exists());
        assert!(tmp.path().join("harakats-vault-.hrk").exists());
        assert!(tmp.path().join("harakats-vault-important.hrk").exists());
    }

    #[test]
    fn pattern_requires_an_exact_timestamp() {
        let ok = |n: &str| matches_pattern(Path::new(n));
        assert!(ok("harakats-vault-20261209-143005.hrk"));
        assert!(!ok("harakats-vault-important.hrk"));
        assert!(!ok("harakats-vault-.hrk"));
        assert!(!ok("harakats-vault-20261209_143005.hrk"));
        assert!(!ok("harakats-vault-20261209-14300.hrk"));
        assert!(!ok("harakats-vault-20261209-143005.hrk.part"));
        assert!(!ok("autre-20261209-143005.hrk"));
    }

    #[test]
    fn falls_back_to_rename_without_hard_links() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("harakats-vault-20261209-143005.hrk");
        // Système de fichiers sans liens durs (FAT/exFAT, partage réseau) : lien refusé.
        let no_links =
            |_: &Path, _: &Path| Err(std::io::Error::from(std::io::ErrorKind::Unsupported));
        write_exclusive_with(&target, b"enveloppe", no_links).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"enveloppe");
        #[cfg(unix)]
        assert_eq!(mode(&target), 0o600);
        // Aucun temporaire résiduel.
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn fallback_does_not_overwrite_an_existing_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("harakats-vault-20261209-143005.hrk");
        fs::write(&target, b"ancien").unwrap();
        let no_links =
            |_: &Path, _: &Path| Err(std::io::Error::from(std::io::ErrorKind::Unsupported));
        write_exclusive_with(&target, b"nouveau", no_links).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"ancien");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn keep_is_clamped() {
        assert_eq!(keep_clamped(0), 1);
        assert_eq!(keep_clamped(10), 10);
        assert_eq!(keep_clamped(150), 100);
    }

    #[test]
    fn interval_gates_copies() {
        let now = SystemTime::UNIX_EPOCH;
        let ten = interval_clamped(10);
        assert!(due(None, now, ten));
        assert!(!due(Some(now), now, ten));
        assert!(!due(Some(now - Duration::from_secs(599)), now, ten));
        assert!(due(Some(now - Duration::from_secs(600)), now, ten));
        // Horloge revenue en arrière : on attend.
        assert!(!due(Some(now + Duration::from_secs(30)), now, ten));
        // Intervalle réglable : 1 minute.
        let one = interval_clamped(1);
        assert!(!due(Some(now - Duration::from_secs(59)), now, one));
        assert!(due(Some(now - Duration::from_secs(60)), now, one));
    }

    #[test]
    fn interval_is_clamped() {
        assert_eq!(interval_clamped(0), Duration::from_secs(60));
        assert_eq!(interval_clamped(10), Duration::from_secs(600));
        assert_eq!(interval_clamped(1440), Duration::from_secs(86_400));
        assert_eq!(interval_clamped(u32::MAX), Duration::from_secs(86_400));
    }

    #[test]
    fn plan_requires_enabled_and_dir() {
        // Désactivée : aucune copie, même avec un dossier défini.
        let disabled = Settings {
            auto_backup_dir: Some("/srv/backup".into()),
            ..Settings::default()
        };
        assert!(plan(&disabled).is_none());
        // Activée sans dossier (ou blancs) : aucune copie.
        let no_dir = Settings {
            auto_backup_enabled: true,
            ..Settings::default()
        };
        assert!(plan(&no_dir).is_none());
        let blank_dir = Settings {
            auto_backup_enabled: true,
            auto_backup_dir: Some("   ".into()),
            ..Settings::default()
        };
        assert!(plan(&blank_dir).is_none());
        // Activée avec dossier : copie prévue, nombre borné, dossier trimmé.
        let ready = Settings {
            auto_backup_enabled: true,
            auto_backup_dir: Some(" /srv/backup ".into()),
            auto_backup_keep: 500,
            ..Settings::default()
        };
        assert_eq!(
            plan(&ready),
            Some(Plan {
                dir: "/srv/backup".into(),
                keep: 100,
                interval: Duration::from_secs(600),
            })
        );
        // Intervalle réglé par l'utilisateur.
        let hourly = Settings {
            auto_backup_interval_min: 60,
            ..ready
        };
        assert_eq!(plan(&hourly).unwrap().interval, Duration::from_secs(3600));
    }

    #[test]
    fn missing_dir_is_a_clean_error() {
        let tmp = tempfile::tempdir().unwrap();
        let vault = tmp.path().join("vault.hrk");
        fs::write(&vault, b"x").unwrap();
        let missing = tmp.path().join("inexistant");
        let err = copy(&vault, &missing, 10, SystemTime::now()).unwrap_err();
        assert_eq!(err, AutoBackupError::DirMissing);
        assert_eq!(err.kind(), "dir-missing");
    }

    #[test]
    fn unreadable_vault_is_a_clean_error() {
        let tmp = tempfile::tempdir().unwrap();
        let err = copy(
            &tmp.path().join("absent.hrk"),
            tmp.path(),
            10,
            SystemTime::now(),
        )
        .unwrap_err();
        assert_eq!(err, AutoBackupError::Unreadable);
    }

    #[test]
    fn write_refusal_is_a_clean_error() {
        let tmp = tempfile::tempdir().unwrap();
        let vault = tmp.path().join("vault.hrk");
        fs::write(&vault, b"x").unwrap();
        // Un simple fichier à la place du dossier : l'écriture échoue proprement.
        let not_a_dir = tmp.path().join("fichier");
        fs::write(&not_a_dir, b"x").unwrap();
        let err = copy(&vault, &not_a_dir, 10, SystemTime::now()).unwrap_err();
        assert_eq!(err, AutoBackupError::DirMissing);
    }
}
