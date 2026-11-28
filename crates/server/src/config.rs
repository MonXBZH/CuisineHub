//! Configuration par variables d'environnement (conteneur, systemd…).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;

use anyhow::{Context, Result};

/// Adresse d'écoute (`CUISINEHUB_ADDR`).
pub const ADDR_VAR: &str = "CUISINEHUB_ADDR";
/// Chemin du fichier SQLite (`CUISINEHUB_DB`).
pub const DB_VAR: &str = "CUISINEHUB_DB";

const DEFAULT_ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 8080);
const DEFAULT_DB: &str = "/data/cuisinehub.db";

/// Réglages du serveur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Adresse et port d'écoute.
    pub addr: SocketAddr,
    /// Fichier de la base SQLite.
    pub db_path: PathBuf,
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
        let addr = match lookup(ADDR_VAR).filter(|v| !v.trim().is_empty()) {
            Some(raw) => raw.trim().parse().with_context(|| {
                format!("{ADDR_VAR} invalide : « {raw} » (attendu : 0.0.0.0:8080)")
            })?,
            None => DEFAULT_ADDR,
        };
        let db_path = lookup(DB_VAR)
            .filter(|v| !v.trim().is_empty())
            .map_or_else(|| PathBuf::from(DEFAULT_DB), PathBuf::from);
        Ok(Self { addr, db_path })
    }

    /// Adresse à sonder depuis le conteneur : une écoute sur toutes les interfaces se joint
    /// en local.
    #[must_use]
    pub fn probe_addr(&self) -> SocketAddr {
        let ip = match self.addr.ip() {
            IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
            ip => ip,
        };
        SocketAddr::new(ip, self.addr.port())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(vars: &[(&str, &str)]) -> Result<Config> {
        Config::from_lookup(|key| {
            vars.iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| (*v).to_owned())
        })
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
}
