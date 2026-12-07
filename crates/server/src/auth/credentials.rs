//! Compte unique lu dans l'environnement ; seule une empreinte argon2id est conservée.

use anyhow::{Result, anyhow, bail};
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use argon2::{ARGON2ID_IDENT, Argon2, Params, PasswordHash};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use super::Secret;

/// Identifiant du compte (`CUISINEHUB_USER`).
pub const USER_VAR: &str = "CUISINEHUB_USER";
/// Empreinte argon2id au format PHC (`CUISINEHUB_PASSWORD_HASH`).
pub const HASH_VAR: &str = "CUISINEHUB_PASSWORD_HASH";
/// Mot de passe en clair, accepté seulement sans empreinte (`CUISINEHUB_PASSWORD`).
pub const PASSWORD_VAR: &str = "CUISINEHUB_PASSWORD";

/// Longueur minimale (en caractères) d'un mot de passe choisi ici.
pub const MIN_PASSWORD_CHARS: usize = 12;

/// Refuse un mot de passe de moins de [`MIN_PASSWORD_CHARS`] caractères.
///
/// # Errors
/// Si le mot de passe est trop court.
pub fn check_password_length(password: &str) -> Result<()> {
    if password.chars().count() < MIN_PASSWORD_CHARS {
        bail!("le mot de passe doit faire au moins {MIN_PASSWORD_CHARS} caractères");
    }
    Ok(())
}

/// D'où vient le mot de passe configuré.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordSource {
    /// Empreinte fournie (recommandé).
    Hash,
    /// Mot de passe en clair, haché au démarrage.
    Plaintext,
}

/// Le compte unique du hub.
#[derive(Debug, Clone)]
pub struct Credentials {
    user: Secret,
    phc: Secret,
    source: PasswordSource,
}

/// Hache `password` en argon2id (paramètres par défaut de la crate), au format PHC.
///
/// # Errors
/// Si le générateur aléatoire ou le calcul échoue.
pub fn hash_password(password: &str) -> Result<String> {
    let hash: PasswordHash = Argon2::default()
        .hash_password(password.as_bytes())
        .map_err(|e| anyhow!("calcul de l'empreinte impossible : {e}"))?;
    Ok(hash.to_string())
}

fn non_blank(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty())
}

/// Bornes des coûts acceptés dans l'empreinte : une variable d'environnement erronée ne doit pas
/// permettre d'épuiser la mémoire ou le processeur à chaque connexion.
const MAX_M_COST_KIB: u32 = 262_144;
const MAX_T_COST: u32 = 16;
const MAX_P_COST: u32 = 8;

fn validate_phc(raw: &str) -> Result<()> {
    let unreadable = || {
        anyhow!(
            "{HASH_VAR} : empreinte illisible (attendu : $argon2id$v=19$m=…,t=…,p=…$sel$empreinte). \
             Dans un fichier .env, entoure-la de guillemets simples ; dans un compose, double les « $ »."
        )
    };
    let parsed = PasswordHash::new(raw).map_err(|_| unreadable())?;
    let params = Params::try_from(&parsed).map_err(|_| unreadable())?;
    let complete =
        parsed.algorithm == ARGON2ID_IDENT && parsed.salt.is_some() && parsed.hash.is_some();
    if !complete {
        return Err(unreadable());
    }
    let (m, t, p) = (params.m_cost(), params.t_cost(), params.p_cost());
    if m > MAX_M_COST_KIB || t > MAX_T_COST || p > MAX_P_COST {
        bail!(
            "{HASH_VAR} : paramètres argon2 hors bornes (reçu m={m}, t={t}, p={p} ; maximum m={MAX_M_COST_KIB} Kio, t={MAX_T_COST}, p={MAX_P_COST}) ; régénère l'empreinte avec `hash-password`"
        );
    }
    Ok(())
}

impl Credentials {
    /// Lit le compte via `lookup`. Le `Vec` renvoyé contient les avertissements à journaliser.
    ///
    /// # Errors
    /// Si l'identifiant ou le mot de passe manque, ou si l'empreinte est illisible.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<(Self, Vec<String>)> {
        let Some(user) = non_blank(lookup(USER_VAR)) else {
            bail!(
                "{USER_VAR} est obligatoire : pose l'identifiant du compte, puis {HASH_VAR} \
                 (génère l'empreinte avec la commande `hash-password`)"
            );
        };
        let hash = non_blank(lookup(HASH_VAR)).map(|h| h.trim().to_owned());
        let plain = non_blank(lookup(PASSWORD_VAR)).map(Zeroizing::new);
        let mut warnings = Vec::new();
        let (phc, source) = match (hash, plain) {
            (Some(hash), plain) => {
                validate_phc(&hash)?;
                if plain.is_some() {
                    warnings.push(format!("{PASSWORD_VAR} ignoré, retire-le"));
                }
                (hash, PasswordSource::Hash)
            }
            (None, Some(plain)) => {
                check_password_length(&plain)
                    .map_err(|e| anyhow!("{PASSWORD_VAR} : {e} (ou passe par {HASH_VAR})"))?;
                warnings.push(format!(
                    "mot de passe en clair dans l'environnement, utilise {HASH_VAR}"
                ));
                (hash_password(&plain)?, PasswordSource::Plaintext)
            }
            (None, None) => bail!(
                "{HASH_VAR} manquant : pose l'empreinte du mot de passe \
                 (génère-la avec la commande `hash-password`), ou {PASSWORD_VAR} pour un essai"
            ),
        };
        let credentials = Self {
            user: Secret::new(user.trim().to_owned()),
            phc: Secret::new(phc),
            source,
        };
        Ok((credentials, warnings))
    }

    /// Vérifie le couple ; fait toujours un calcul argon2 (bloquant : à lancer hors du runtime).
    #[must_use]
    pub fn verify(&self, user: &str, password: &str) -> bool {
        // Hachés avant comparaison : longueur constante, rien ne fuit sur l'identifiant.
        let user_ok: bool = Sha256::digest(self.user.expose())
            .ct_eq(&Sha256::digest(user))
            .into();
        // Toujours contre l'empreinte configurée : même coût, bon ou mauvais identifiant.
        let password_ok = Argon2::default()
            .verify_password(password.as_bytes(), self.phc.expose())
            .is_ok();
        user_ok & password_ok
    }

    /// SHA-256 de l'identifiant, d'un octet nul et de l'empreinte : change avec le compte.
    #[must_use]
    pub fn fingerprint(&self) -> [u8; 32] {
        Sha256::new()
            .chain_update(self.user.expose().as_bytes())
            .chain_update([0])
            .chain_update(self.phc.expose().as_bytes())
            .finalize()
            .into()
    }

    /// Origine du mot de passe configuré.
    #[must_use]
    pub fn source(&self) -> PasswordSource {
        self.source
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn creds(vars: &[(&str, &str)]) -> Result<(Credentials, Vec<String>)> {
        Credentials::from_lookup(|key| {
            vars.iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| (*v).to_owned())
        })
    }

    fn hash_of(password: &str) -> String {
        hash_password(password).expect("hash")
    }

    #[test]
    fn missing_user_refuses_to_start() {
        let err = creds(&[(PASSWORD_VAR, "x")]).expect_err("sans identifiant");
        assert!(err.to_string().contains(USER_VAR));
        assert!(err.to_string().contains("hash-password"));
        let blank = creds(&[(USER_VAR, "  "), (PASSWORD_VAR, "x")]).expect_err("vide");
        assert!(blank.to_string().contains(USER_VAR));
    }

    #[test]
    fn missing_password_refuses_to_start() {
        let err = creds(&[(USER_VAR, "marie")]).expect_err("sans mot de passe");
        let msg = err.to_string();
        assert!(msg.contains(HASH_VAR) && msg.contains(PASSWORD_VAR));
        assert!(msg.contains("hash-password"));
    }

    #[test]
    fn hash_wins_over_plaintext() {
        let hash = hash_of("secret");
        let (c, warnings) = creds(&[
            (USER_VAR, "marie"),
            (HASH_VAR, &hash),
            (PASSWORD_VAR, "autre"),
        ])
        .expect("démarre");
        assert_eq!(c.source(), PasswordSource::Hash);
        assert!(warnings.iter().any(|w| w.contains(PASSWORD_VAR)));
        assert!(c.verify("marie", "secret"));
        assert!(!c.verify("marie", "autre"));
    }

    #[test]
    fn plaintext_is_accepted_with_warning() {
        let (c, warnings) =
            creds(&[(USER_VAR, "marie"), (PASSWORD_VAR, "secret-de-12-ch")]).expect("démarre");
        assert_eq!(c.source(), PasswordSource::Plaintext);
        assert!(warnings.iter().any(|w| w.contains("mot de passe en clair")));
        assert!(c.verify("marie", "secret-de-12-ch"));
    }

    #[test]
    fn short_plaintext_password_refuses_to_start() {
        // 11 caractères (22 octets) : refusé ; 12 caractères : accepté.
        for short in ["onze-chars1", "éééééééééé", "x"] {
            let err = creds(&[(USER_VAR, "marie"), (PASSWORD_VAR, short)]).expect_err(short);
            let msg = err.to_string();
            assert!(
                msg.contains(PASSWORD_VAR) && msg.contains("12 caractères"),
                "{msg}"
            );
        }
        assert!(creds(&[(USER_VAR, "marie"), (PASSWORD_VAR, "douze-chars1")]).is_ok());
        assert!(creds(&[(USER_VAR, "marie"), (PASSWORD_VAR, "éééééééééééé")]).is_ok());
    }

    #[test]
    fn mangled_hash_refuses_to_start() {
        for bad in [
            "$argon2id",
            "argon2id$v=19",
            "$argon2id$v=19$m=19456,t=2,p=1",
            "=19$m",
            "$argon2i$v=19$m=19456,t=2,p=1$c29tZXNhbHQ$aGFzaGhhc2hoYXNoaGFzaA",
        ] {
            let err = creds(&[
                (USER_VAR, "marie"),
                (HASH_VAR, bad),
                (PASSWORD_VAR, "secret"),
            ])
            .expect_err(bad);
            assert!(err.to_string().contains("empreinte illisible"), "{bad}");
        }
    }

    /// Empreinte argon2id aux paramètres minimaux (calcul quasi nul), dont on réécrit les coûts
    /// dans la chaîne : aucune vérification n'exécute argon2, donc aucun coût réel.
    fn forged_hash(costs: &str) -> String {
        use argon2::{Algorithm, Version};
        let params = Params::new(72, 1, 9, None).expect("paramètres");
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password(b"x")
            .expect("hash")
            .to_string()
            .replace("m=72,t=1,p=9", costs)
    }

    #[test]
    fn hash_parameters_beyond_the_bounds_refuse_to_start() {
        for (costs, received) in [
            ("m=262145,t=1,p=1", "reçu m=262145, t=1, p=1"),
            ("m=8,t=17,p=1", "reçu m=8, t=17, p=1"),
            ("m=72,t=1,p=9", "reçu m=72, t=1, p=9"),
        ] {
            let err =
                creds(&[(USER_VAR, "marie"), (HASH_VAR, &forged_hash(costs))]).expect_err(costs);
            let msg = err.to_string();
            assert!(msg.contains(HASH_VAR), "{msg}");
            assert!(msg.contains(received), "{msg}");
        }
    }

    #[test]
    fn hash_parameters_at_the_bounds_are_accepted() {
        for costs in ["m=262144,t=1,p=1", "m=8,t=16,p=1", "m=64,t=1,p=8"] {
            let hash = forged_hash(costs);
            assert!(
                creds(&[(USER_VAR, "marie"), (HASH_VAR, &hash)]).is_ok(),
                "{costs}"
            );
        }
    }

    #[test]
    fn user_is_trimmed_like_the_hash() {
        let hash = hash_of("secret");
        let (c, _) = creds(&[(USER_VAR, "marie\r"), (HASH_VAR, &hash)]).expect("démarre");
        assert!(c.verify("marie", "secret"));
    }

    #[test]
    fn verify_accepts_right_and_rejects_wrong() {
        let hash = hash_of("secret");
        let (c, _) = creds(&[(USER_VAR, "marie"), (HASH_VAR, &hash)]).expect("démarre");
        assert!(c.verify("marie", "secret"));
        assert!(!c.verify("marie", "faux"));
        assert!(!c.verify("paul", "secret"));
        assert!(!c.verify("", "secret"));
        assert!(!c.verify("marie", ""));
    }

    #[test]
    fn debug_never_shows_secrets() {
        let hash = hash_of("motdepasse-unique");
        let (c, _) = creds(&[(USER_VAR, "identifiant-unique"), (HASH_VAR, &hash)]).expect("ok");
        let shown = format!("{c:?}");
        assert!(!shown.contains("identifiant-unique"));
        assert!(!shown.contains("motdepasse-unique"));
        assert!(!shown.contains("$argon2id"));
    }

    #[test]
    fn fingerprint_changes_with_password_not_with_restart() {
        let (h1, h2) = (hash_of("un"), hash_of("deux"));
        let fp = |hash: &str| {
            creds(&[(USER_VAR, "marie"), (HASH_VAR, hash)])
                .expect("ok")
                .0
                .fingerprint()
        };
        assert_eq!(fp(&h1), fp(&h1));
        assert_ne!(fp(&h1), fp(&h2));
    }
}
