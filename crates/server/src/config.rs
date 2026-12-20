//! Configuration par variables d'environnement (conteneur, systemd…).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::auth::{Credentials, Secret, TrustedProxy};
use crate::household::{Household, TZ_VAR};

/// Adresse d'écoute (`CUISINEHUB_ADDR`).
pub const ADDR_VAR: &str = "CUISINEHUB_ADDR";
/// Chemin du fichier SQLite (`CUISINEHUB_DB`).
pub const DB_VAR: &str = "CUISINEHUB_DB";

/// Adresse ou plage CIDR du reverse proxy de confiance (`CUISINEHUB_TRUSTED_PROXY`).
pub const TRUSTED_PROXY_VAR: &str = "CUISINEHUB_TRUSTED_PROXY";

/// Dossier des fichiers de l'écran construits par `trunk` (`CUISINEHUB_WEB_DIR`).
pub const WEB_DIR_VAR: &str = "CUISINEHUB_WEB_DIR";

/// Base de l'API Open Food Facts (`CUISINEHUB_OFF_URL`) : absente = le site public, vide = recherche désactivée.
pub const OFF_URL_VAR: &str = "CUISINEHUB_OFF_URL";

/// Clé d'accès des IA au MCP (`CUISINEHUB_MCP_KEY`) : absente ou vide = MCP fermé.
pub const MCP_KEY_VAR: &str = "CUISINEHUB_MCP_KEY";

/// Longueur minimale de la clé : elle ne doit pas pouvoir se deviner, aucun blocage ne la protège.
const MIN_MCP_KEY_CHARS: usize = 32;
const DEFAULT_OFF_URL: &str = "https://world.openfoodfacts.org";
const DEFAULT_ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 8080);
const DEFAULT_DB: &str = "/data/cuisinehub.db";
const DEFAULT_WEB_DIR: &str = "/app/web";

/// Réglages du serveur.
#[derive(Debug, Clone)]
pub struct Config {
    /// Adresse et port d'écoute.
    pub addr: SocketAddr,
    /// Fichier de la base SQLite.
    pub db_path: PathBuf,
    /// Compte unique (jamais affiché par `Debug`).
    pub credentials: Credentials,
    /// Reverse proxy dont on croit les en-têtes `X-Forwarded-*` (absent : local seulement).
    pub trusted_proxy: Option<TrustedProxy>,
    /// Fichiers de l'écran (absent : page « Connecté » minimale).
    pub web_dir: Option<PathBuf>,
    /// Fuseau du foyer (`CUISINEHUB_TZ`) : date du jour des péremptions.
    pub household: Household,
    /// Base d'Open Food Facts (absente : recherche désactivée).
    pub off_url: Option<String>,
    /// Clé du MCP (absente : MCP fermé).
    pub mcp_key: Option<Secret>,
    /// Avertissements de démarrage à journaliser (ex. mot de passe en clair).
    pub warnings: Vec<String>,
}

impl Config {
    /// Lit la configuration dans l'environnement du processus.
    ///
    /// # Errors
    /// Si une variable est présente mais invalide.
    pub fn from_env() -> Result<Self> {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    /// Lit la configuration via `lookup` (testable sans toucher à l'environnement).
    ///
    /// # Errors
    /// Si une variable est présente mais invalide.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let addr = addr_from_lookup(&lookup)?;
        let db_path = db_path_from_lookup(&lookup);
        let (credentials, mut warnings) = Credentials::from_lookup(&lookup)?;
        let trusted_proxy =
            if let Some(raw) = lookup(TRUSTED_PROXY_VAR).filter(|v| !v.trim().is_empty()) {
                let proxy = TrustedProxy::parse(&raw)
                    .with_context(|| format!("{TRUSTED_PROXY_VAR} invalide"))?;
                if proxy.is_wide() {
                    warnings.push(format!(
                    "{TRUSTED_PROXY_VAR} : plage trop large (plus qu'un /24 IPv4 ou un /64 IPv6) ; \
                         pose l'adresse du proxy ou son réseau Docker"
                ));
                }
                Some(proxy)
            } else {
                warnings.push(format!(
                    "{TRUSTED_PROXY_VAR} absent : connexion possible seulement en local"
                ));
                None
            };
        let household = Household::from_env_value(lookup(TZ_VAR).as_deref())?;
        let web_dir = checked_web_dir(
            web_dir_from_lookup(&lookup, Path::is_dir),
            &db_path,
            &mut warnings,
        )?;
        let off_url = off_url_from_lookup(&lookup)?;
        let mcp_key = mcp_key_from_lookup(&lookup)?;
        Ok(Self {
            addr,
            db_path,
            credentials,
            trusted_proxy,
            web_dir,
            household,
            off_url,
            mcp_key,
            warnings,
        })
    }

    /// Adresse à sonder, lue seule dans l'environnement : la sonde `healthcheck` ne doit pas
    /// exiger le compte.
    ///
    /// # Errors
    /// Si `CUISINEHUB_ADDR` est présente mais invalide.
    pub fn probe_addr_from_env() -> Result<SocketAddr> {
        addr_from_lookup(&|key| std::env::var(key).ok()).map(probe_target)
    }

    /// Fichier de la base, lu seul dans l'environnement : `reset-password` ne doit pas exiger
    /// le compte.
    #[must_use]
    pub fn db_path_from_env() -> PathBuf {
        db_path_from_lookup(&|key| std::env::var(key).ok())
    }

    /// Adresse à sonder depuis le conteneur : une écoute sur toutes les interfaces se joint
    /// en local.
    #[must_use]
    pub fn probe_addr(&self) -> SocketAddr {
        probe_target(self.addr)
    }
}

/// Base d'Open Food Facts : défaut public, vide pour désactiver, sinon une URL `http(s)://`.
fn off_url_from_lookup(lookup: &impl Fn(&str) -> Option<String>) -> Result<Option<String>> {
    let Some(raw) = lookup(OFF_URL_VAR) else {
        return Ok(Some(DEFAULT_OFF_URL.to_owned()));
    };
    let url = raw.trim();
    if url.is_empty() {
        return Ok(None);
    }
    if !url.starts_with("https://") && !url.starts_with("http://") {
        bail!("{OFF_URL_VAR} invalide : attendu une adresse en https:// ou http://");
    }
    Ok(Some(url.trim_end_matches('/').to_owned()))
}

/// Clé du MCP : vide pour le fermer, sinon assez longue et transmissible dans un en-tête HTTP.
fn mcp_key_from_lookup(lookup: &impl Fn(&str) -> Option<String>) -> Result<Option<Secret>> {
    let raw = lookup(MCP_KEY_VAR).unwrap_or_default();
    let key = raw.trim();
    if key.is_empty() {
        return Ok(None);
    }
    if key.len() < MIN_MCP_KEY_CHARS || !key.bytes().all(|b| b.is_ascii_graphic()) {
        bail!(
            "{MCP_KEY_VAR} invalide : au moins {MIN_MCP_KEY_CHARS} caractères, sans espace ni accent"
        );
    }
    Ok(Some(Secret::new(key)))
}

fn db_path_from_lookup(lookup: &impl Fn(&str) -> Option<String>) -> PathBuf {
    lookup(DB_VAR)
        .filter(|v| !v.trim().is_empty())
        .map_or_else(|| PathBuf::from(DEFAULT_DB), PathBuf::from)
}

/// Dossier de l'écran : la variable s'il y en a une, sinon `/app/web` s'il existe (image).
fn web_dir_from_lookup(
    lookup: &impl Fn(&str) -> Option<String>,
    exists: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    lookup(WEB_DIR_VAR)
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(DEFAULT_WEB_DIR)).filter(|p| exists(p)))
}

/// Écran utilisable : un `index.html` présent (sinon un avertissement et la page minimale), et
/// jamais la base parmi les fichiers servis.
///
/// # Errors
/// Si la base est dans le dossier de l'écran.
fn checked_web_dir(
    web_dir: Option<PathBuf>,
    db_path: &Path,
    warnings: &mut Vec<String>,
) -> Result<Option<PathBuf>> {
    let Some(dir) = web_dir else {
        return Ok(None);
    };
    let Ok(real_dir) = dir.canonicalize() else {
        warnings.push(format!(
            "{WEB_DIR_VAR} : dossier « {} » introuvable, page minimale affichée",
            dir.display()
        ));
        return Ok(None);
    };
    if canonical_file(db_path).starts_with(&real_dir) {
        bail!(
            "{WEB_DIR_VAR} contient la base ({DB_VAR}) : elle serait téléchargeable, \
             choisis un dossier séparé"
        );
    }
    if !real_dir.join("index.html").is_file() {
        warnings.push(format!(
            "{WEB_DIR_VAR} : index.html absent de « {} », page minimale affichée",
            dir.display()
        ));
        return Ok(None);
    }
    Ok(Some(dir))
}

/// Chemin réel d'un fichier qui n'existe pas forcément encore (base créée au démarrage).
fn canonical_file(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| {
        match (path.parent().map(Path::canonicalize), path.file_name()) {
            (Some(Ok(dir)), Some(name)) => dir.join(name),
            _ => path.to_path_buf(),
        }
    })
}

fn addr_from_lookup(lookup: &impl Fn(&str) -> Option<String>) -> Result<SocketAddr> {
    match lookup(ADDR_VAR).filter(|v| !v.trim().is_empty()) {
        Some(raw) => raw
            .trim()
            .parse()
            .with_context(|| format!("{ADDR_VAR} invalide : « {raw} » (attendu : 0.0.0.0:8080)")),
        None => Ok(DEFAULT_ADDR),
    }
}

fn probe_target(addr: SocketAddr) -> SocketAddr {
    let ip = match addr.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    SocketAddr::new(ip, addr.port())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::PasswordSource;

    fn config(vars: &[(&str, &str)]) -> Result<Config> {
        Config::from_lookup(|key| {
            vars.iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| (*v).to_owned())
                .or_else(|| match key {
                    "CUISINEHUB_USER" => Some("marie".to_owned()),
                    "CUISINEHUB_PASSWORD" => Some("secret-de-12-ch".to_owned()),
                    _ => None,
                })
        })
    }

    #[test]
    fn off_url_defaults_can_be_disabled_and_must_be_http() {
        assert_eq!(
            config(&[]).expect("défaut").off_url.as_deref(),
            Some("https://world.openfoodfacts.org")
        );
        assert_eq!(config(&[(OFF_URL_VAR, " ")]).expect("vide").off_url, None);
        let c = config(&[(OFF_URL_VAR, "http://127.0.0.1:9/")]).expect("http");
        assert_eq!(c.off_url.as_deref(), Some("http://127.0.0.1:9"));
        let err = config(&[(OFF_URL_VAR, "ftp://x")]).expect_err("ftp");
        assert!(err.to_string().contains(OFF_URL_VAR), "{err:#}");
    }

    #[test]
    fn mcp_key_is_optional_long_and_never_shown() {
        assert!(config(&[]).expect("absente").mcp_key.is_none());
        assert!(
            config(&[(MCP_KEY_VAR, " ")])
                .expect("vide")
                .mcp_key
                .is_none()
        );
        let key = "k".repeat(MIN_MCP_KEY_CHARS);
        let c = config(&[(MCP_KEY_VAR, &key)]).expect("clé");
        assert_eq!(c.mcp_key.as_ref().map(Secret::expose), Some(key.as_str()));
        assert!(!format!("{c:?}").contains(&key));
        for bad in [&key[1..], &format!("{key} x"), &format!("{key}é")] {
            let err = format!("{:#}", config(&[(MCP_KEY_VAR, bad)]).expect_err("refusée"));
            assert!(err.contains(MCP_KEY_VAR) && !err.contains(bad), "{err}");
        }
    }

    #[test]
    fn debug_hides_the_account() {
        let c = config(&[("CUISINEHUB_USER", "identifiant-unique")]).expect("config");
        let shown = format!("{c:?}");
        assert!(!shown.contains("identifiant-unique") && !shown.contains("$argon2id"));
    }

    #[test]
    fn config_starts_without_any_account_variable() {
        let c = Config::from_lookup(|_| None).expect("mode généré");
        assert_eq!(c.credentials.source(), PasswordSource::Generated);
    }

    #[test]
    fn probe_address_needs_no_account() {
        // L'environnement du test ne définit pas CUISINEHUB_ADDR : défaut conteneur.
        let addr = addr_from_lookup(&|_| None)
            .map(probe_target)
            .expect("adresse");
        assert_eq!(addr, "127.0.0.1:8080".parse().expect("adresse"));
    }

    #[test]
    fn defaults_suit_the_container() {
        let c = config(&[]).expect("défauts");
        assert_eq!(c.addr, "0.0.0.0:8080".parse().expect("adresse"));
        assert_eq!(c.db_path, PathBuf::from("/data/cuisinehub.db"));
    }

    #[test]
    fn reads_variables_and_ignores_blank_values() {
        let c = config(&[(ADDR_VAR, "127.0.0.1:9000"), (DB_VAR, "  ")]).expect("config");
        assert_eq!(c.addr, "127.0.0.1:9000".parse().expect("adresse"));
        assert_eq!(c.db_path, PathBuf::from(DEFAULT_DB));
    }

    #[test]
    fn web_dir_from_variable_or_image_default() {
        let none = |_: &str| None;
        assert_eq!(web_dir_from_lookup(&none, |_| false), None);
        assert_eq!(
            web_dir_from_lookup(&none, |_| true),
            Some(PathBuf::from("/app/web"))
        );
        let set = |key: &str| (key == WEB_DIR_VAR).then(|| "/srv/ecran".to_owned());
        assert_eq!(
            web_dir_from_lookup(&set, |_| false),
            Some(PathBuf::from("/srv/ecran"))
        );
        let blank = |key: &str| (key == WEB_DIR_VAR).then(|| "  ".to_owned());
        assert_eq!(web_dir_from_lookup(&blank, |_| false), None);
    }

    /// Dossier d'écran temporaire, avec ou sans `index.html`.
    fn screen(with_index: bool) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("dossier");
        if with_index {
            std::fs::write(dir.path().join("index.html"), "<!doctype html>").expect("index");
        }
        dir
    }

    #[test]
    fn database_inside_web_dir_refuses_to_start() {
        let web = screen(true);
        let web_path = web.path().to_str().expect("utf-8");
        for db in [
            web.path().join("cuisinehub.db"),
            web.path().join("sous-dossier/cuisinehub.db"),
            web.path().join("sous-dossier/../cuisinehub.db"),
        ] {
            std::fs::create_dir_all(web.path().join("sous-dossier")).expect("dossier");
            let db = db.to_str().expect("utf-8");
            let err = config(&[(WEB_DIR_VAR, web_path), (DB_VAR, db)]).expect_err(db);
            assert!(err.to_string().contains(WEB_DIR_VAR), "{err:#}");
        }
        // Base dans le parent de l'écran : les fichiers servis ne l'atteignent pas.
        let outside = web
            .path()
            .parent()
            .expect("parent")
            .join("hub-hors-ecran.db");
        let ok = config(&[
            (WEB_DIR_VAR, web_path),
            (DB_VAR, outside.to_str().expect("utf-8")),
        ])
        .expect("base hors de l'écran");
        assert_eq!(ok.web_dir.as_deref(), Some(web.path()));
    }

    #[test]
    fn web_dir_without_index_warns_once_and_keeps_the_minimal_page() {
        let empty = screen(false);
        let missing = empty.path().join("absent");
        for dir in [empty.path(), missing.as_path()] {
            let c = config(&[(WEB_DIR_VAR, dir.to_str().expect("utf-8"))]).expect("démarre");
            assert_eq!(c.web_dir, None);
            assert_eq!(
                c.warnings
                    .iter()
                    .filter(|w| w.contains(WEB_DIR_VAR))
                    .count(),
                1,
                "{:?}",
                c.warnings
            );
        }
    }

    #[test]
    fn unknown_time_zone_refuses_to_start() {
        let err = config(&[(TZ_VAR, "Mars/Olympus")]).expect_err("fuseau inconnu");
        assert!(format!("{err:#}").contains(TZ_VAR), "{err:#}");
        config(&[(TZ_VAR, "America/Montreal")]).expect("fuseau connu");
    }

    #[test]
    fn default_time_zone_is_paris() {
        // 31/12/2026 à 23 h 30 UTC : déjà le 1er janvier à Paris.
        let new_year_eve = std::time::UNIX_EPOCH + std::time::Duration::from_mins(29_979_330);
        let today = config(&[]).expect("défauts").household.today(new_year_eve);
        assert_eq!(today.to_string(), "2027-01-01");
    }

    #[test]
    fn rejects_invalid_address_with_clear_message() {
        let err = config(&[(ADDR_VAR, "port 80")]).expect_err("invalide");
        assert!(err.to_string().contains(ADDR_VAR));
    }

    #[test]
    fn probe_targets_localhost_when_listening_everywhere() {
        let c = config(&[]).expect("défauts");
        assert_eq!(c.probe_addr(), "127.0.0.1:8080".parse().expect("adresse"));
        let v6 = config(&[(ADDR_VAR, "[::]:8080")]).expect("v6");
        assert_eq!(v6.probe_addr(), "[::1]:8080".parse().expect("adresse"));
    }

    #[test]
    fn bad_trusted_proxy_refuses_to_start() {
        let err = config(&[(TRUSTED_PROXY_VAR, "abc")]).expect_err("invalide");
        assert!(err.to_string().contains(TRUSTED_PROXY_VAR));
        let c = config(&[]).expect("absente");
        assert!(c.trusted_proxy.is_none());
        assert!(c.warnings.iter().any(|w| w.contains(TRUSTED_PROXY_VAR)));
        let ok = config(&[(TRUSTED_PROXY_VAR, " 10.0.0.0/24 ")]).expect("valide");
        assert!(ok.trusted_proxy.is_some());
    }

    #[test]
    fn wide_trusted_proxy_range_warns() {
        let warns = |raw: &str| {
            config(&[(TRUSTED_PROXY_VAR, raw)])
                .expect("valide")
                .warnings
                .iter()
                .any(|w| w.contains("plage trop large"))
        };
        assert!(warns("10.0.0.0/16"));
        assert!(warns("10.0.0.0/23"));
        assert!(warns("2001:db8::/48"));
        assert!(!warns("10.0.0.0/24"));
        assert!(!warns("10.0.0.5"));
        assert!(!warns("2001:db8:0:1::/64"));
        assert!(!warns("2001:db8::1"));
    }
}
