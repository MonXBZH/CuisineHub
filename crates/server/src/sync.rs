//! Synchronisation des recettes officielles Monsieur Cuisine (Lidl).
//!
//! Rien n'est livré avec l'application : les fiches arrivent sur l'instance du foyer quand on
//! lance une synchro, et n'en sortent pas (recettes privées, jamais republiées). La synchro est
//! incrémentale : la liste du site annonce la date de mise à jour de chaque fiche, seules les
//! nouvelles et les modifiées sont retéléchargées, et celles qui ont disparu du site sont
//! retirées.
//!
//! Une seule synchro à la fois, une requête par seconde, et chaque fiche est enregistrée dans sa
//! propre transaction : la base n'est jamais retenue longtemps et une synchro interrompue reprend
//! où elle s'était arrêtée au lancement suivant.

use std::collections::HashSet;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cuisine_api::Topic;
use cuisine_core::lidl::{self, ListResponse, RecipeResponse};
use serde::de::DeserializeOwned;
use tokio::sync::watch;

use crate::api::Events;
use crate::auth::unix_now;
use crate::db::Database;
use crate::store::{products, recipes};

/// Attente entre deux requêtes au site : la synchro est un travail de fond, pas une course.
const SPACING: Duration = Duration::from_secs(1);
/// Essais d'une même requête avant d'abandonner la fiche.
const ATTEMPTS: u32 = 3;
/// Pages de liste lues, au plus : une borne si le site annonçait un nombre déraisonnable.
const PAGES_MAX: u32 = 500;
/// Attente maximale d'une lecture ou d'une connexion.
const TIMEOUT: Duration = Duration::from_secs(30);
/// Durée totale d'une requête, au plus : `TIMEOUT` ne borne qu'une lecture, et une réponse
/// envoyée au compte-gouttes retiendrait le fil (et retarderait « Arrêter ») bien plus longtemps.
const REQUEST_MAX: Duration = Duration::from_secs(60);
/// Longueur maximale d'un message d'erreur gardé : il peut citer un morceau de réponse du site.
const ERROR_MAX_CHARS: usize = 200;
/// Part des recettes déjà importées en dessous de laquelle une liste est jugée tronquée : on ne
/// retire alors rien du tout (voir [`Sync::work`]).
const TRUSTED_LIST_RATIO: usize = 2;
/// Corps de réponse lu, au plus.
const BODY_MAX: u64 = 4 * 1024 * 1024;
/// Langue demandée au site.
const LANG: &str = "fr-FR";
/// Type d'appareil annoncé pour lire une fiche : sans lui, le site tait le nom des ingrédients.
/// La liste, elle, se lit sans — avec cet en-tête, sa pagination sert une fiche deux fois et en
/// saute une autre (voir [`Sync::list`]).
const DEVICE_WEB: &str = "web";
/// Nom annoncé au site. Générique : il ne dit rien du foyer.
const AGENT_NAME: &str = "cuisine-hub (usage personnel)";
/// Ce que dit une synchro qu'on a arrêtée.
const STOPPED: &str = "Synchro arrêtée.";

/// Étape en cours d'une synchro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    /// Aucune synchro n'a encore tourné.
    Never,
    /// Lecture de la liste du site.
    Listing,
    /// Téléchargement des fiches nouvelles ou modifiées.
    Fetching,
    /// Terminée (`error` dit si elle a échoué).
    Done,
}

impl Stage {
    /// Mot de l'étape, tel que l'API l'annonce.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Never => "never",
            Self::Listing => "listing",
            Self::Fetching => "fetching",
            Self::Done => "done",
        }
    }
}

/// Avancement d'une synchro, relu par l'écran.
#[derive(Debug, Clone)]
pub(crate) struct Progress {
    /// Une synchro est en cours.
    pub(crate) running: bool,
    /// Étape en cours.
    pub(crate) stage: Stage,
    /// Fiches annoncées par le site.
    pub(crate) listed: usize,
    /// Fiches à télécharger (nouvelles ou modifiées).
    pub(crate) todo: usize,
    /// Fiches déjà traitées.
    pub(crate) done: usize,
    /// Fiches enregistrées.
    pub(crate) imported: usize,
    /// Fiches abandonnées (site ou fiche inutilisable).
    pub(crate) failed: usize,
    /// Recettes retirées, disparues du site.
    pub(crate) removed: usize,
    /// Pourquoi la synchro s'est arrêtée, le cas échéant.
    pub(crate) error: Option<String>,
}

impl Default for Progress {
    fn default() -> Self {
        Self {
            running: false,
            stage: Stage::Never,
            listed: 0,
            todo: 0,
            done: 0,
            imported: 0,
            failed: 0,
            removed: 0,
            error: None,
        }
    }
}

/// Synchro du foyer : une à la fois, son avancement, et de quoi l'arrêter.
#[derive(Clone)]
pub(crate) struct Sync {
    progress: Arc<Mutex<Progress>>,
    stop: Arc<AtomicBool>,
    /// Arrêt du serveur : une synchro d'une heure ne doit pas faire attendre l'extinction.
    shutdown: watch::Receiver<bool>,
}

impl Sync {
    /// Aucune synchro lancée. `shutdown` passe à vrai à l'arrêt du serveur.
    pub(crate) fn new(shutdown: watch::Receiver<bool>) -> Self {
        Self {
            progress: Arc::new(Mutex::new(Progress::default())),
            stop: Arc::new(AtomicBool::new(false)),
            shutdown,
        }
    }

    /// Avancement à cet instant.
    pub(crate) fn progress(&self) -> Progress {
        self.locked().clone()
    }

    /// Lance une synchro dans une tâche de fond ; faux si une tourne déjà.
    pub(crate) fn start(&self, db: Database, events: Events) -> bool {
        {
            let mut progress = self.locked();
            if progress.running {
                return false;
            }
            // Sous le même verrou que `running` : un arrêt demandé entre les deux serait perdu
            // alors que `stop` aurait répondu que c'était pris en compte.
            self.stop.store(false, Ordering::Relaxed);
            *progress = Progress {
                running: true,
                stage: Stage::Listing,
                ..Progress::default()
            };
        }
        let this = self.clone();
        tokio::task::spawn_blocking(move || this.run(&db, &events));
        true
    }

    /// Demande l'arrêt de la synchro en cours ; faux si aucune ne tourne.
    pub(crate) fn stop(&self) -> bool {
        if !self.locked().running {
            return false;
        }
        self.stop.store(true, Ordering::Relaxed);
        true
    }

    /// Verrou repris après une panique : l'avancement n'est qu'un compteur, le reprendre tel
    /// quel ne fait rien de faux.
    fn locked(&self) -> std::sync::MutexGuard<'_, Progress> {
        self.progress.lock().unwrap_or_else(|poisoned| {
            self.progress.clear_poison();
            poisoned.into_inner()
        })
    }

    fn change(&self, f: impl FnOnce(&mut Progress)) {
        f(&mut self.locked());
    }

    /// Vrai si l'arrêt a été demandé, à la main ou parce que le serveur s'éteint.
    fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || *self.shutdown.borrow()
    }

    /// Toute la synchro, hors du runtime : ce que lance [`Sync::start`].
    fn run(&self, db: &Database, events: &Events) {
        // Une panique dans la tâche laisserait sinon la synchro « en cours » pour toujours :
        // `start` répondrait 409 et `stop` ne ferait plus rien jusqu'au redémarrage.
        let _ended = Ended(self.clone());
        let outcome = self.work(db, events);
        self.change(|progress| {
            if let Err(err) = &outcome {
                progress.error = Some(short(err));
            }
        });
        let progress = self.progress();
        match outcome {
            Ok(()) => tracing::info!(
                imported = progress.imported,
                failed = progress.failed,
                removed = progress.removed,
                "synchro des recettes terminée"
            ),
            Err(err) => tracing::warn!(error = %short(&err), "synchro des recettes abandonnée"),
        }
        // Même partielle, une synchro a changé les recettes : les écrans relisent.
        events.publish(Topic::Recipes);
    }

    fn work(&self, db: &Database, events: &Events) -> Result<(), String> {
        let agent = agent();
        let (listed, doubled) = without_doubles(self.list(&agent)?);
        if doubled > 0 {
            self.change(|progress| progress.listed = listed.len());
        }
        let known = db
            .with_conn(|conn| Ok(recipes::imported_versions(conn)?))
            .map_err(|err| err.to_string())?;
        let todo: Vec<(u64, String)> = listed
            .iter()
            .filter(|(id, updated)| known.get(&id.to_string()) != Some(updated))
            .cloned()
            .collect();
        self.change(|progress| {
            progress.stage = Stage::Fetching;
            progress.todo = todo.len();
        });
        tracing::info!(
            listed = listed.len(),
            todo = todo.len(),
            "synchro des recettes : fiches à télécharger"
        );
        for (id, updated) in todo {
            if self.stopping() {
                return Err(STOPPED.to_owned());
            }
            std::thread::sleep(SPACING);
            self.fetch(db, &agent, id, &updated);
            // L'écran voit la liste se remplir au fil de l'eau, sans un événement par fiche.
            if self.progress().done.is_multiple_of(50) {
                events.publish(Topic::Recipes);
            }
        }
        if self.stopping() {
            return Err(STOPPED.to_owned());
        }
        // Ce qui n'est plus chez la source est retiré — mais une liste tronquée (bug du site,
        // filtre qui change, `PAGES_MAX` atteint) ferait supprimer des recettes bien vivantes, et
        // leurs lignes de courses avec. Si le site en annonce bien moins qu'on en a, on ne retire
        // rien et on le dit.
        if listed.len() * TRUSTED_LIST_RATIO < known.len() {
            return Err(format!(
                "Le site n'a annoncé que {} recettes alors que le hub en a {} : les fiches \
                 téléchargées sont gardées, mais rien n'a été retiré.",
                listed.len(),
                known.len()
            ));
        }
        // Une fiche servie deux fois veut dire qu'une autre n'a pas été servie du tout : la liste
        // est incomplète sans qu'on sache de quoi, donc elle ne peut pas dire ce qui a disparu.
        if doubled > 0 {
            return Err(format!(
                "La liste du site a servi {doubled} fiche{s} deux fois : il en manque autant. Les \
                 fiches téléchargées sont gardées, mais rien n'a été retiré.",
                s = if doubled > 1 { "s" } else { "" }
            ));
        }
        let live: HashSet<String> = listed.iter().map(|(id, _)| id.to_string()).collect();
        let removed = db
            .with_conn(|conn| {
                let tx = conn.transaction()?;
                let removed = recipes::delete_gone(&tx, &live)?;
                tx.commit()?;
                Ok(removed)
            })
            .map_err(|err| err.to_string())?;
        self.change(|progress| progress.removed = removed);
        Ok(())
    }

    /// Liste complète du site : identifiant et date de mise à jour de chaque fiche.
    ///
    /// Le nombre de pages est celui de la **première** réponse. Le relire à chaque page laisserait
    /// une réponse incomplète (corps d'erreur renvoyé en 200, limitation de débit) ramener le
    /// total à une page : la liste tronquée passerait alors pour le catalogue entier, et tout le
    /// reste serait retiré comme disparu du site.
    fn list(&self, agent: &ureq::Agent) -> Result<Vec<(u64, String)>, String> {
        let first: ListResponse = get(agent, &lidl::list_url(1), None)?;
        let pages = first.pages();
        if pages > PAGES_MAX {
            return Err(format!(
                "Le site annonce {pages} pages de liste : trop pour être vrai, rien n'a été lu."
            ));
        }
        let mut listed = first.entries();
        if listed.is_empty() {
            return Err("Le site n'a renvoyé aucune recette.".to_owned());
        }
        self.change(|progress| progress.listed = listed.len());
        for page in 2..=pages {
            if self.stopping() {
                return Err(STOPPED.to_owned());
            }
            std::thread::sleep(SPACING);
            let entries = get::<ListResponse>(agent, &lidl::list_url(page), None)?.entries();
            // Une page vide au milieu d'une liste annoncée plus longue : on ne sait pas ce qui
            // manque, donc on s'arrête avant d'avoir touché à quoi que ce soit.
            if entries.is_empty() {
                return Err(format!(
                    "La page {page} sur {pages} de la liste est revenue vide : liste incomplète, \
                     rien n'a été changé."
                ));
            }
            listed.extend(entries);
            self.change(|progress| progress.listed = listed.len());
        }
        Ok(listed)
    }

    /// Une fiche : téléchargée, convertie et enregistrée. Un échec ne fait perdre que la fiche.
    fn fetch(&self, db: &Database, agent: &ureq::Agent, id: u64, updated: &str) {
        let outcome = get::<RecipeResponse>(agent, &lidl::recipe_url(id), Some(DEVICE_WEB))
            .and_then(|response| Self::store(db, &response, id, updated));
        self.change(|progress| {
            progress.done += 1;
            match &outcome {
                Ok(()) => progress.imported += 1,
                Err(_) => progress.failed += 1,
            }
        });
        if let Err(err) = outcome {
            tracing::warn!(recipe = id, error = %short(&err), "fiche abandonnée");
        }
    }

    /// Conversion et enregistrement d'une fiche, dans sa propre transaction.
    ///
    /// La **liste** fait foi, pour l'identifiant comme pour la date : c'est elle que la synchro
    /// suivante comparera. Prendre ceux du corps de la fiche ferait retélécharger la fiche à
    /// chaque passage dès qu'ils diffèrent, ou la ferait retirer comme absente de la liste.
    fn store(
        db: &Database,
        response: &RecipeResponse,
        id: u64,
        updated: &str,
    ) -> Result<(), String> {
        db.with_conn(|conn| {
            let tx = conn.transaction()?;
            let catalog = products::catalog(&tx)?;
            let converted = lidl::convert(response, &catalog)?;
            recipes::import(&tx, &converted.recipe, &id.to_string(), updated, unix_now())?;
            tx.commit()?;
            Ok(())
        })
        .map_err(|err| err.to_string())
    }
}

/// Fin d'une synchro, quoi qu'il arrive : même si la tâche panique, elle ne reste pas
/// « en cours ».
struct Ended(Sync);

impl Drop for Ended {
    fn drop(&mut self) {
        self.0.change(|progress| {
            progress.running = false;
            progress.stage = Stage::Done;
        });
    }
}

/// Client HTTP de la synchro.
fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(TIMEOUT)
        .timeout_read(TIMEOUT)
        .timeout_write(TIMEOUT)
        .timeout(REQUEST_MAX)
        // L'API ne redirige pas : suivre une redirection mènerait ailleurs que sur le site
        // (une autre machine, ou du http). Un 3xx devient une erreur, et la fiche est abandonnée.
        .redirects(0)
        .user_agent(AGENT_NAME)
        .build()
}

/// Liste débarrassée de ses doublons, et combien de fiches y étaient en double.
///
/// Le site pagine sans ordre stable : la fiche qui change de page entre deux requêtes est servie
/// deux fois, et sa voisine ne l'est jamais. Un doublon est donc la trace certaine qu'il manque
/// une fiche à l'appel, et la liste ne vaut plus pour décider d'une suppression.
fn without_doubles(served: Vec<(u64, String)>) -> (Vec<(u64, String)>, usize) {
    let total = served.len();
    let mut seen = HashSet::new();
    let listed: Vec<(u64, String)> = served
        .into_iter()
        .filter(|(id, _)| seen.insert(*id))
        .collect();
    let doubled = total - listed.len();
    (listed, doubled)
}

/// Une réponse JSON du site, réessayée sur un refus passager (429, 5xx).
fn get<T: DeserializeOwned>(
    agent: &ureq::Agent,
    url: &str,
    device: Option<&str>,
) -> Result<T, String> {
    let mut last = String::from("aucun essai");
    for attempt in 1..=ATTEMPTS {
        let mut request = agent
            .get(url)
            .set("Accept", "application/json")
            .set("Accept-Language", LANG);
        if let Some(device) = device {
            request = request.set("device-type", device);
        }
        match request.call() {
            Ok(response) => {
                return serde_json::from_reader(response.into_reader().take(BODY_MAX))
                    .map_err(|err| format!("réponse illisible : {err}"));
            }
            Err(ureq::Error::Status(code, _)) if retryable(code) && attempt < ATTEMPTS => {
                last = format!("le site a répondu {code}");
                std::thread::sleep(SPACING * 5 * attempt);
            }
            Err(ureq::Error::Status(code, _)) => return Err(format!("le site a répondu {code}")),
            Err(err) => return Err(err.to_string()),
        }
    }
    Err(last)
}

/// Message d'erreur ramené à une ligne bornée : il cite parfois un morceau de réponse du site,
/// qui n'a pas à remplir le journal ni l'écran.
fn short(message: &str) -> String {
    let flat: String = message
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(ERROR_MAX_CHARS)
        .collect();
    flat.trim().to_owned()
}

/// Vrai pour un refus qui peut passer en réessayant.
const fn retryable(code: u16) -> bool {
    matches!(code, 429 | 500 | 502 | 503 | 504)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_passing_refusals_are_retried() {
        for code in [429, 500, 502, 503, 504] {
            assert!(retryable(code), "{code}");
        }
        for code in [400, 401, 403, 404, 410, 418, 501] {
            assert!(!retryable(code), "{code}");
        }
    }

    /// Synchro neuve, avec un serveur qui ne s'éteint pas.
    fn sync() -> Sync {
        Sync::new(watch::channel(false).1)
    }

    #[test]
    fn a_fresh_sync_has_never_run() {
        let sync = sync();
        let progress = sync.progress();
        assert!(!progress.running);
        assert_eq!(progress.stage, Stage::Never);
        assert_eq!(progress.listed, 0);
        assert!(progress.error.is_none());
    }

    #[test]
    fn stopping_without_a_running_sync_does_nothing() {
        let sync = sync();
        assert!(!sync.stop(), "rien à arrêter");
        assert!(!sync.stopping(), "aucun arrêt en attente");
    }

    #[test]
    fn a_running_sync_refuses_a_second_one_and_accepts_a_stop() {
        let sync = sync();
        // Marquée en cours sans lancer de tâche : `start` demanderait un runtime.
        sync.change(|progress| progress.running = true);
        assert!(sync.stop(), "l'arrêt est accepté");
        assert!(sync.stopping());
    }

    #[test]
    fn a_sheet_served_twice_is_kept_once_and_betrays_a_missing_one() {
        let served = vec![
            (1, "a".to_owned()),
            (2, "b".to_owned()),
            (1, "a".to_owned()),
            (3, "c".to_owned()),
        ];
        let (listed, doubled) = without_doubles(served);
        assert_eq!(doubled, 1, "une fiche en double, donc une autre manquante");
        assert_eq!(
            listed.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            vec![1, 2, 3],
            "la liste garde son ordre, la fiche n'est comptée qu'une fois"
        );
        let (clean, none) = without_doubles(vec![(7, "a".to_owned()), (8, "b".to_owned())]);
        assert_eq!(none, 0, "une liste saine ne signale rien");
        assert_eq!(clean.len(), 2);
    }

    #[test]
    fn a_truncated_list_is_not_trusted_to_delete() {
        // La garde de `work` : au moins la moitié de ce qu'on a déjà, sinon on ne retire rien.
        let trusted = |listed: usize, known: usize| listed * TRUSTED_LIST_RATIO >= known;
        assert!(trusted(0, 0), "première synchro : rien à protéger");
        assert!(
            trusted(2_800, 2_847),
            "quelques fiches retirées du site, c'est normal"
        );
        assert!(trusted(1_424, 2_847), "la moitié passe encore");
        assert!(
            !trusted(1_423, 2_847),
            "moins de la moitié : liste suspecte"
        );
        assert!(
            !trusted(1, 2_847),
            "une seule page revenue : liste tronquée"
        );
    }

    #[test]
    fn a_message_from_the_site_cannot_flood_the_log_or_the_screen() {
        let flood = format!("réponse illisible : {}", "x".repeat(10_000));
        assert_eq!(short(&flood).chars().count(), ERROR_MAX_CHARS);
        assert_eq!(
            short("deux\nlignes\tet une tabulation"),
            "deux lignes et une tabulation",
            "un message tient sur une ligne"
        );
    }

    #[test]
    fn shutting_the_server_down_stops_a_running_sync() {
        let (shutdown, listen) = watch::channel(false);
        let sync = Sync::new(listen);
        sync.change(|progress| progress.running = true);
        assert!(!sync.stopping(), "rien ne l'arrête encore");
        shutdown.send(true).expect("signal d'arrêt");
        assert!(
            sync.stopping(),
            "l'extinction du serveur n'a pas à attendre une heure de téléchargement"
        );
    }

    #[test]
    fn a_sync_that_panics_does_not_stay_running_for_ever() {
        let sync = sync();
        sync.change(|progress| progress.running = true);
        // Ce que fait la garde de `run` quand la tâche se défait, panique comprise.
        drop(Ended(sync.clone()));
        let progress = sync.progress();
        assert!(
            !progress.running,
            "une nouvelle synchro doit pouvoir partir"
        );
        assert_eq!(progress.stage, Stage::Done);
    }

    #[test]
    fn the_agent_announces_nothing_about_the_household() {
        assert!(!AGENT_NAME.contains('@'), "{AGENT_NAME}");
        assert!(AGENT_NAME.contains("cuisine-hub"), "{AGENT_NAME}");
    }
}
