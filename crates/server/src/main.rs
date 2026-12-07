//! Point d'entrée : `cuisinehub-server` lance le serveur, `cuisinehub-server healthcheck`
//! sonde un serveur déjà lancé (code de sortie 0 = en bonne santé), `cuisinehub-server
//! hash-password` produit l'empreinte argon2 du mot de passe.

use std::io::IsTerminal;
use std::net::SocketAddr;

use anyhow::{Context, Result, bail};
use cuisinehub_server::auth::{hash_password, prepare_sessions, unix_now};
use cuisinehub_server::{Config, Database, app, probe};
use tracing_subscriber::EnvFilter;
use zeroize::Zeroizing;

#[tokio::main]
async fn main() -> Result<()> {
    // Ces sous-commandes passent avant la lecture du compte : la sonde Docker (toutes les 30 s)
    // ne doit ni l'exiger ni hacher un mot de passe.
    match std::env::args().nth(1).as_deref() {
        Some("healthcheck") => return probe(Config::probe_addr_from_env()?),
        Some("hash-password") => return print_password_hash(),
        _ => {}
    }
    let config = Config::from_env()?;

    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        // Pas de codes couleur dans les journaux d'un conteneur (Portainer, `docker logs`).
        .with_ansi(std::io::stdout().is_terminal())
        .init();

    for warning in &config.warnings {
        tracing::warn!("{warning}");
    }
    let db = Database::open(&config.db_path)?;
    // Avant d'écouter : un changement de compte déconnecte tout le monde, les expirées partent.
    let (reset, purged) = prepare_sessions(&db, config.credentials.fingerprint(), unix_now())?;
    if reset {
        tracing::info!("compte modifié : toutes les sessions ont été effacées");
    }
    if purged > 0 {
        tracing::info!(purged, "sessions expirées effacées");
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

    axum::serve(
        listener,
        app(db, &config).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .context("serveur HTTP")?;
    tracing::info!("CuisineHub arrêté");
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
    if first.is_empty() {
        bail!("le mot de passe ne peut pas être vide");
    }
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
