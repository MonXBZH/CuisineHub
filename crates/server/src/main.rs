//! Point d'entrée : `cuisinehub-server` lance le serveur, `cuisinehub-server healthcheck`
//! sonde un serveur déjà lancé (code de sortie 0 = en bonne santé), `cuisinehub-server
//! hash-password` produit l'empreinte argon2 du mot de passe, `cuisinehub-server reset-password`
//! efface le mot de passe généré (un nouveau sortira au prochain lancement).

use std::io::IsTerminal;

use anyhow::{Context, Result, bail};
use cuisinehub_server::auth::{
    PasswordSource, check_password_length, clear_generated_password, hash_password,
    prepare_sessions, unix_now,
};
use cuisinehub_server::{Config, Database, app_until, probe, serve};
use tracing_subscriber::EnvFilter;
use zeroize::Zeroizing;

#[tokio::main]
async fn main() -> Result<()> {
    // Ces sous-commandes passent avant la lecture du compte : la sonde Docker (toutes les 30 s)
    // ne doit ni l'exiger ni hacher un mot de passe.
    match std::env::args().nth(1).as_deref() {
        Some("healthcheck") => return probe(Config::probe_addr_from_env()?),
        Some("hash-password") => return print_password_hash(),
        Some("reset-password") => return reset_generated_password(),
        _ => {}
    }
    let mut config = Config::from_env()?;

    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        // Pas de codes couleur dans les journaux d'un conteneur (Portainer, `docker logs`).
        .with_ansi(std::io::stdout().is_terminal())
        .init();

    for warning in &config.warnings {
        tracing::warn!("{warning}");
    }
    let db = Database::open(&config.db_path)?;
    // Avant `prepare_sessions` : l'empreinte des identifiants doit déjà contenir celle du mot de passe généré.
    let user = config.credentials.user().to_owned();
    if let Some(password) = config.credentials.resolve_generated(&db)? {
        let line = Zeroizing::new(format!(
            "aucun mot de passe fourni : identifiant « {user} », mot de passe généré « {} » \
             (affiché une seule fois ; pose CUISINEHUB_PASSWORD_HASH ou lance reset-password pour en changer)",
            *password
        ));
        tracing::warn!("{}", *line);
        // RUST_LOG=error filtrerait la ligne : l'empreinte est déjà stockée, le mot de passe ne doit pas se perdre.
        if !tracing::enabled!(tracing::Level::WARN) {
            eprintln!("{}", *line);
        }
    } else if config.credentials.source() == PasswordSource::Generated {
        tracing::info!("mot de passe généré au premier lancement en usage");
    }
    // Avant d'écouter : un changement de compte déconnecte tout le monde, les expirées partent.
    let (reset, purged) = prepare_sessions(&db, config.credentials.fingerprint()?, unix_now())?;
    if reset {
        tracing::info!("compte modifié : toutes les sessions ont été effacées");
    }
    if purged > 0 {
        tracing::info!(purged, "sessions expirées effacées");
    }
    let bought = db.with_conn(|conn| {
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let purged = cuisinehub_server::store::shopping::purge(&tx, unix_now())?;
        tx.commit()?;
        Ok(purged)
    })?;
    if bought > 0 {
        tracing::info!(purged = bought, "achats de plus de 7 jours effacés");
    }
    let listener = tokio::net::TcpListener::bind(config.addr)
        .await
        .with_context(|| format!("écoute sur {}", config.addr))?;
    tracing::info!(
        version = cuisinehub_server::version(),
        addr = %config.addr,
        db = %config.db_path.display(),
        "CuisineHub démarré"
    );

    let (stop, stopped) = tokio::sync::watch::channel(false);
    serve(listener, app_until(db, &config, stopped), async move {
        shutdown_signal().await;
        // Ferme les flux temps réel, sans quoi l'arrêt attendrait les écrans connectés.
        let _ = stop.send(true);
    })
    .await;
    tracing::info!("CuisineHub arrêté");
    Ok(())
}

/// Efface le mot de passe généré : le prochain lancement en produit un nouveau.
fn reset_generated_password() -> Result<()> {
    let path = Config::db_path_from_env();
    // `Database::open` créerait une base vide : un mauvais chemin doit échouer, pas réussir en silence.
    if !path.exists() {
        bail!("base introuvable : {}", path.display());
    }
    let db = Database::open(&path)?;
    let note = "sans effet tant que CUISINEHUB_PASSWORD_HASH ou CUISINEHUB_PASSWORD est posé ; redémarre CuisineHub ensuite";
    if clear_generated_password(&db)? {
        println!(
            "mot de passe généré effacé : redémarre CuisineHub pour en obtenir un nouveau (tous les appareils seront déconnectés). Note : {note}"
        );
    } else {
        println!("aucun mot de passe généré à effacer. Note : {note}");
    }
    Ok(())
}

/// Demande le mot de passe deux fois et imprime son empreinte argon2id (seule, sur stdout).
fn print_password_hash() -> Result<()> {
    let (first, second) = if std::io::stdin().is_terminal() {
        (
            Zeroizing::new(rpassword::prompt_password("Mot de passe : ")?),
            Zeroizing::new(rpassword::prompt_password("Encore une fois : ")?),
        )
    } else {
        // Sans terminal (tube, `docker run` sans -t), rpassword lirait /dev/tty : on lit stdin.
        let mut lines = std::io::stdin().lines();
        let mut next = || {
            lines
                .next()
                .transpose()
                .map(|line| Zeroizing::new(line.unwrap_or_default()))
        };
        (next()?, next()?)
    };
    check_password_length(&first)?;
    if first != second {
        bail!("les deux saisies sont différentes");
    }
    println!("{}", hash_password(&first)?);
    Ok(())
}

/// Attend Ctrl+C ou SIGTERM (`docker stop`) pour terminer proprement les requêtes en cours.
async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(err) = tokio::signal::ctrl_c().await {
            tracing::error!(error = %err, "écoute de Ctrl+C impossible");
            std::future::pending::<()>().await;
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(err) => {
                tracing::error!(error = %err, "écoute de SIGTERM impossible");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
    tracing::info!("arrêt demandé");
}
