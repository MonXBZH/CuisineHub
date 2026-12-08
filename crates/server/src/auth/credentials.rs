//! Compte unique lu dans l'environnement ; seule une empreinte argon2id est conservée.

use anyhow::{Context, Result, anyhow, bail};
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use argon2::{ARGON2ID_IDENT, Argon2, Params, PasswordHash};
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use super::Secret;
use crate::db::Database;

/// Identifiant du compte (`CUISINEHUB_USER`).
pub const USER_VAR: &str = "CUISINEHUB_USER";
/// Empreinte argon2id au format PHC (`CUISINEHUB_PASSWORD_HASH`).
pub const HASH_VAR: &str = "CUISINEHUB_PASSWORD_HASH";
/// Mot de passe en clair, accepté seulement sans empreinte (`CUISINEHUB_PASSWORD`).
pub const PASSWORD_VAR: &str = "CUISINEHUB_PASSWORD";

/// Identifiant par défaut quand `CUISINEHUB_USER` est absent ou vide.
pub const DEFAULT_USER: &str = "cuisine";
/// Clé de `auth_meta` où l'on garde l'empreinte du mot de passe généré (jamais le mot de passe).
const GENERATED_KEY: &str = "generated_password_hash";
/// Longueur du mot de passe généré.
const GENERATED_CHARS: usize = 20;
/// Sans `0 O o 1 l I` : rien à confondre en recopiant depuis le journal.
const GENERATED_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz23456789";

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
    /// Généré au premier lancement ; l'empreinte vient de la base (voir `resolve_generated`).
    Generated,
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
const MAX_M_COST_KIB: u32 = 65_536;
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

/// Efface l'empreinte du mot de passe généré ; renvoie `true` s'il y en avait une.
///
/// # Errors
/// Si la base échoue.
pub fn clear_generated_password(db: &Database) -> Result<bool> {
    db.with_conn(|conn| {
        let n = conn
            .execute("DELETE FROM auth_meta WHERE key = ?1", [GENERATED_KEY])
            .context("effacement du mot de passe généré")?;
        Ok(n > 0)
    })
}

/// L'empreinte en base ne vient pas de l'environnement : la réparation est `reset-password`.
fn validate_stored(phc: &str) -> Result<()> {
    validate_phc(phc)
        .map_err(|_| anyhow!("empreinte générée en base illisible : lance reset-password"))
}

fn generate_password() -> Result<Zeroizing<String>> {
    // Rejet au-delà du plus grand multiple de la taille de l'alphabet : pas de biais.
    let limit = 256 - 256 % GENERATED_ALPHABET.len();
    let mut password = Zeroizing::new(String::with_capacity(GENERATED_CHARS));
    let mut buf = Zeroizing::new([0_u8; 32]);
    while password.len() < GENERATED_CHARS {
        getrandom::fill(&mut *buf).map_err(|e| anyhow!("hasard système indisponible : {e}"))?;
        for &b in buf.iter().filter(|&&b| usize::from(b) < limit) {
            if password.len() < GENERATED_CHARS {
                password.push(char::from(
                    GENERATED_ALPHABET[usize::from(b) % GENERATED_ALPHABET.len()],
                ));
            }
        }
    }
    Ok(password)
}

/// Enregistre `phc` s'il n'y a pas encore d'empreinte générée ; renvoie celle qui est en base.
fn store_generated(db: &Database, phc: &str) -> Result<String> {
    db.with_conn(|conn| {
        conn.execute(
            "INSERT INTO auth_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO NOTHING",
            params![GENERATED_KEY, phc.as_bytes()],
        )
        .context("écriture du mot de passe généré")?;
        let raw: Vec<u8> = conn
            .query_row(
                "SELECT value FROM auth_meta WHERE key = ?1",
                [GENERATED_KEY],
                |r| r.get(0),
            )
            .context("relecture du mot de passe généré")?;
        String::from_utf8(raw)
            .map_err(|_| anyhow!("empreinte générée en base illisible : lance reset-password"))
    })
}

/// Stocke `phc` ; renvoie l'empreinte retenue et, si c'est la nôtre, le mot de passe à afficher.
fn store_and_decide(
    db: &Database,
    password: Zeroizing<String>,
    phc: &str,
) -> Result<(String, Option<Zeroizing<String>>)> {
    let kept = store_generated(db, phc)?;
    validate_stored(&kept)?;
    // Un autre démarrage simultané a écrit le sien d'abord : on l'adopte, et le nôtre ne vaut rien.
    let shown = (kept == phc).then_some(password);
    Ok((kept, shown))
}

impl Credentials {
    /// Lit le compte via `lookup`. Le `Vec` renvoyé contient les avertissements à journaliser.
    ///
    /// # Errors
    /// Si l'identifiant ou le mot de passe manque, ou si l'empreinte est illisible.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<(Self, Vec<String>)> {
        let user = non_blank(lookup(USER_VAR)).unwrap_or_else(|| DEFAULT_USER.to_owned());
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
            // Empreinte vide jusqu'à `resolve_generated` (qui a besoin de la base).
            (None, None) => (String::new(), PasswordSource::Generated),
        };
        let credentials = Self {
            user: Secret::new(user.trim().to_owned()),
            phc: Secret::new(phc),
            source,
        };
        Ok((credentials, warnings))
    }

    /// Mode généré : lit l'empreinte stockée, ou génère un mot de passe au premier lancement,
    /// en stocke l'empreinte et le renvoie (à afficher une seule fois). Ailleurs, efface l'empreinte générée
    /// éventuelle (le mot de passe vient des variables).
    ///
    /// # Errors
    /// Si la base, le hasard système ou le calcul échoue, ou si l'empreinte stockée est illisible.
    pub fn resolve_generated(&mut self, db: &Database) -> Result<Option<Zeroizing<String>>> {
        if self.source != PasswordSource::Generated {
            // Une empreinte générée dont le mot de passe a pu fuiter ne doit pas revenir si la variable disparaît.
            if clear_generated_password(db)? {
                tracing::info!("ancien mot de passe généré effacé : un mot de passe est fourni");
            }
            return Ok(None);
        }
        let stored = db.with_conn(|conn| {
            conn.query_row(
                "SELECT value FROM auth_meta WHERE key = ?1",
                [GENERATED_KEY],
                |r| r.get::<_, Vec<u8>>(0),
            )
            .optional()
            .context("lecture du mot de passe généré")
        })?;
        if let Some(raw) = stored {
            let phc = String::from_utf8(raw).map_err(|_| {
                anyhow!("empreinte générée en base illisible : lance reset-password")
            })?;
            validate_stored(&phc)?;
            self.phc = Secret::new(phc);
            return Ok(None);
        }
        let password = generate_password()?;
        let phc = hash_password(&password)?;
        let (kept, shown) = store_and_decide(db, password, &phc)?;
        self.phc = Secret::new(kept);
        Ok(shown)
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
    ///
    /// # Errors
    /// Si le mode généré n'est pas encore résolu (`resolve_generated`) : hacher une empreinte vide
    /// effacerait les sessions à chaque démarrage sans que rien ne le signale.
    pub fn fingerprint(&self) -> Result<[u8; 32]> {
        if self.phc.expose().is_empty() {
            bail!("empreinte non résolue : appeler resolve_generated avant fingerprint");
        }
        Ok(Sha256::new()
            .chain_update(self.user.expose().as_bytes())
            .chain_update([0])
            .chain_update(self.phc.expose().as_bytes())
            .finalize()
            .into())
    }

    /// Identifiant du compte (pas un secret : il figure dans le message de génération).
    #[must_use]
    pub fn user(&self) -> &str {
        self.user.expose()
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

    fn temp_db() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().expect("dossier");
        let db = Database::open(&dir.path().join("t.db")).expect("base");
        (dir, db)
    }

    #[test]
    fn concurrent_first_launch_keeps_the_first_stored_hash() {
        let (_d, db) = temp_db();
        assert_eq!(store_generated(&db, "premier").expect("1"), "premier");
        assert_eq!(store_generated(&db, "second").expect("2"), "premier");
    }

    fn generated(user: &[(&str, &str)]) -> Credentials {
        let (c, _) = creds(user).expect("démarre");
        assert_eq!(c.source(), PasswordSource::Generated);
        c
    }

    #[test]
    fn user_defaults_to_cuisine_when_absent_or_blank() {
        assert_eq!(DEFAULT_USER, "cuisine");
        let hash = hash_of("secret");
        for vars in [
            vec![(HASH_VAR, hash.as_str())],
            vec![(USER_VAR, "  "), (HASH_VAR, hash.as_str())],
        ] {
            let (c, _) = creds(&vars).expect("démarre");
            assert!(c.verify(DEFAULT_USER, "secret"));
        }
        let (c, _) = creds(&[(USER_VAR, " marie "), (HASH_VAR, &hash)]).expect("démarre");
        assert!(c.verify("marie", "secret") && !c.verify("cuisine", "secret"));
    }

    #[test]
    fn first_launch_generates_and_stores_only_the_hash() {
        let (_dir, db) = temp_db();
        let mut c = generated(&[]);
        let password = c.resolve_generated(&db).expect("résolu").expect("généré");
        assert_eq!(password.chars().count(), 20);
        assert!(
            password
                .bytes()
                .all(|b| GENERATED_ALPHABET.contains(&b) && !b"0Oo1lI".contains(&b))
        );
        assert!(c.verify("cuisine", &password));
        let stored: Vec<u8> = db
            .with_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT value FROM auth_meta WHERE key = 'generated_password_hash'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .expect("stocké");
        let stored = String::from_utf8(stored).expect("utf8");
        assert!(stored.starts_with("$argon2id$") && !stored.contains(&*password));
    }

    #[test]
    fn lost_race_adopts_the_stored_hash_and_shows_nothing() {
        let (_dir, db) = temp_db();
        let concurrent = hash_of("mot-de-passe-du-concurrent");
        store_generated(&db, &concurrent).expect("concurrent");
        let ours = Zeroizing::new("notre-mot-de-passe-12".to_owned());
        let (kept, shown) =
            store_and_decide(&db, ours, &hash_of("notre-mot-de-passe-12")).expect("décidé");
        assert_eq!(kept, concurrent);
        assert!(shown.is_none());
    }

    #[test]
    fn won_race_shows_the_password() {
        let (_dir, db) = temp_db();
        let phc = hash_of("notre-mot-de-passe-12");
        let ours = Zeroizing::new("notre-mot-de-passe-12".to_owned());
        let (kept, shown) = store_and_decide(&db, ours, &phc).expect("décidé");
        assert_eq!(kept, phc);
        assert_eq!(
            shown.as_deref().map(String::as_str),
            Some("notre-mot-de-passe-12")
        );
    }

    #[test]
    fn corrupt_stored_hash_points_to_reset_password() {
        let (_dir, db) = temp_db();
        store_generated(&db, "pas-une-empreinte").expect("écrit");
        let err = generated(&[])
            .resolve_generated(&db)
            .expect_err("illisible");
        let msg = err.to_string();
        assert!(
            msg.contains("reset-password") && !msg.contains(HASH_VAR),
            "{msg}"
        );
    }

    #[test]
    fn providing_a_password_forgets_the_generated_one() {
        let (_dir, db) = temp_db();
        let mut first = generated(&[]);
        let old = first.resolve_generated(&db).expect("1").expect("généré");
        let hash = hash_of("secret");
        for vars in [
            vec![(HASH_VAR, hash.as_str())],
            vec![(PASSWORD_VAR, "secret-de-12-ch")],
        ] {
            // Chaque tour repart d'une empreinte générée en base.
            store_generated(&db, &hash_of(&old)).expect("remis");
            let (mut c, _) = creds(&vars).expect("démarre");
            assert!(c.resolve_generated(&db).expect("résolu").is_none());
            assert!(!clear_generated_password(&db).expect("déjà effacée"));
        }
        // Perdre la variable génère un NOUVEAU mot de passe, jamais l'ancien.
        let mut back = generated(&[]);
        let new = back.resolve_generated(&db).expect("3").expect("nouveau");
        assert_ne!(*old, *new);
        assert!(!back.verify("cuisine", &old));
    }

    #[test]
    fn second_launch_reuses_the_hash_and_shows_nothing() {
        let (_dir, db) = temp_db();
        let mut first = generated(&[]);
        let password = first.resolve_generated(&db).expect("1").expect("généré");
        let mut second = generated(&[]);
        assert!(second.resolve_generated(&db).expect("2").is_none());
        assert!(second.verify("cuisine", &password));
        assert_eq!(
            first.fingerprint().expect("1"),
            second.fingerprint().expect("2")
        );
    }

    #[test]
    fn provided_variables_generate_and_store_nothing() {
        let (_dir, db) = temp_db();
        let hash = hash_of("secret");
        for vars in [
            vec![(HASH_VAR, hash.as_str())],
            vec![(PASSWORD_VAR, "secret-de-12-ch")],
        ] {
            let (mut c, _) = creds(&vars).expect("démarre");
            assert!(c.resolve_generated(&db).expect("résolu").is_none());
        }
        assert!(!clear_generated_password(&db).expect("rien"));
    }

    #[test]
    fn clearing_forgets_the_hash_and_a_new_password_follows() {
        let (_dir, db) = temp_db();
        let mut first = generated(&[]);
        let old = first.resolve_generated(&db).expect("1").expect("généré");
        assert!(clear_generated_password(&db).expect("effacé"));
        assert!(!clear_generated_password(&db).expect("idempotent"));
        let mut again = generated(&[]);
        let new = again.resolve_generated(&db).expect("2").expect("nouveau");
        assert_ne!(*old, *new);
        assert_ne!(
            first.fingerprint().expect("1"),
            again.fingerprint().expect("2")
        );
    }

    #[test]
    fn unresolved_generated_credentials_refuse_everyone_and_every_fingerprint() {
        let c = generated(&[(USER_VAR, "marie")]);
        assert!(!c.verify("marie", ""));
        assert!(!c.verify("marie", "secret"));
        let err = c.fingerprint().expect_err("non résolu");
        assert!(err.to_string().contains("resolve_generated"), "{err}");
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
            ("m=65537,t=1,p=1", "reçu m=65537, t=1, p=1"),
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
        for costs in ["m=65536,t=1,p=1", "m=8,t=16,p=1", "m=64,t=1,p=8"] {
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
                .expect("résolu")
        };
        assert_eq!(fp(&h1), fp(&h1));
        assert_ne!(fp(&h1), fp(&h2));
    }
}
