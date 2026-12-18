//! Scanner de l'onglet Stock : caméra arrière, code connu → +1 paquet, « Annuler le dernier »,
//! saisie manuelle. Le serveur compte et normalise ; l'écran ne fait que lire et envoyer.

mod camera;
pub(crate) mod logic;
mod unknown;

use std::time::Duration;

use cuisine_api::{ScanAdded, ScanRequest, ScanUnknown, Scanned, Topic};
use leptos::html::Video;
use leptos::prelude::*;
use leptos::task::spawn_local;
use web_sys::MediaStream;

use crate::api;
use crate::data::Data;
use logic::{Repeat, can_undo, code_from_detection};
use unknown::UnknownSheet;

/// Cadence de lecture de l'image (≈ 5 lectures par seconde).
const TICK: Duration = Duration::from_millis(200);
/// `HAVE_CURRENT_DATA` : la vidéo a une image à lire.
const HAVE_CURRENT_DATA: u16 = 2;
const NO_DETECTOR: &str = "Ce navigateur ne lit pas les codes-barres : saisis le code.";
const NO_CAMERA: &str = "Caméra indisponible ou refusée : saisis le code.";
const SCAN_TOPICS: &[Topic] = &[Topic::Stock];

/// Ligne de la session, la plus récente en tête.
#[derive(Debug, Clone, PartialEq)]
enum Line {
    /// Paquet ajouté, à l'heure `at_ms` (horloge de l'écran) ; `undone` : annulé.
    Added {
        added: ScanAdded,
        at_ms: f64,
        undone: bool,
    },
    /// Code inconnu du foyer, ignoré.
    Unknown(String),
}

/// Scan que « Annuler le dernier » viserait : dernière ligne ajoutée non annulée, si le
/// serveur l'accepte encore.
fn undo_target(lines: &[Line], now_ms: f64) -> Option<i64> {
    let (added, at_ms) = lines.iter().find_map(|line| match line {
        Line::Added {
            added,
            at_ms,
            undone: false,
        } => Some((added, *at_ms)),
        _ => None,
    })?;
    can_undo(at_ms, now_ms, added.seconds).then_some(added.undo)
}

/// État du scanner, partagé par la boucle de lecture, les boutons et les nettoyages.
#[derive(Clone, Copy)]
struct Scanner {
    data: Data,
    video: NodeRef<Video>,
    stream: StoredValue<Option<MediaStream>, LocalStorage>,
    detector: StoredValue<Option<camera::Detector>, LocalStorage>,
    /// Numéro d'ouverture du flux : un flux arrivé après un arrêt est éteint aussitôt.
    epoch: StoredValue<u32>,
    /// Une lecture d'image est en cours.
    detecting: StoredValue<bool>,
    repeat: StoredValue<Repeat>,
    /// Une requête de scan est en cours.
    sending: RwSignal<bool>,
    undoing: RwSignal<bool>,
    lines: RwSignal<Vec<Line>>,
    /// Code inconnu dont la fiche est ouverte : la caméra est en pause.
    unknown: RwSignal<Option<ScanUnknown>>,
    /// Pourquoi la caméra ne sert pas.
    trouble: RwSignal<Option<&'static str>>,
    manual: RwSignal<bool>,
    typed: RwSignal<String>,
    /// Heure de l'écran, remise à jour à chaque tour (délai d'annulation).
    now: RwSignal<f64>,
}

impl Scanner {
    fn new(data: Data) -> Self {
        Self {
            data,
            video: NodeRef::new(),
            stream: StoredValue::new_local(None),
            detector: StoredValue::new_local(None),
            epoch: StoredValue::new(0),
            detecting: StoredValue::new(false),
            repeat: StoredValue::new(Repeat::default()),
            sending: RwSignal::new(false),
            undoing: RwSignal::new(false),
            lines: RwSignal::new(Vec::new()),
            unknown: RwSignal::new(None),
            trouble: RwSignal::new(None),
            manual: RwSignal::new(false),
            typed: RwSignal::new(String::new()),
            now: RwSignal::new(js_sys::Date::now()),
        }
    }

    /// Caméra inutilisable : message clair et saisie manuelle ouverte.
    fn give_up(self, why: &'static str) {
        self.stop_camera();
        self.trouble.set(Some(why));
        self.manual.set(true);
    }

    /// Ouvre la caméra arrière (sauf si elle a déjà été jugée inutilisable).
    fn start(self) {
        if self.trouble.get_untracked().is_some() {
            return;
        }
        self.stop_camera();
        let mine = self.epoch.get_value();
        spawn_local(async move {
            let opened = camera::open().await;
            if self.epoch.try_get_value() != Some(mine) {
                // Arrêté (ou fermé) pendant l'ouverture : la caméra ne doit pas rester allumée.
                if let Ok(stream) = &opened {
                    camera::stop(stream);
                }
                return;
            }
            match opened {
                Ok(stream) => {
                    if let Some(video) = self.video.get_untracked() {
                        camera::show(&video, &stream);
                    }
                    self.stream.set_value(Some(stream));
                }
                Err(_) => self.give_up(NO_CAMERA),
            }
        });
    }

    /// Éteint la caméra (toutes les pistes) ; une ouverture en cours sera éteinte à son arrivée.
    fn stop_camera(self) {
        self.epoch
            .update_value(|epoch| *epoch = epoch.wrapping_add(1));
        if let Some(stream) = self.stream.try_update_value(Option::take).flatten() {
            camera::stop(&stream);
        }
        if let Some(video) = self.video.get_untracked() {
            video.set_src_object(None);
        }
    }

    /// Ferme la fiche et rend la caméra ; la pause compte comme une présence : aucun code
    /// encore dans l'image n'est recompté.
    fn close_sheet(self) {
        self.unknown.set(None);
        self.repeat.update_value(|r| r.resume(js_sys::Date::now()));
    }

    /// « Ignorer » : rien n'est envoyé, le code reste dans la liste.
    fn dismiss_sheet(self) {
        if let Some(sheet) = self.unknown.get_untracked() {
            self.lines
                .update(|lines| lines.insert(0, Line::Unknown(sheet.code)));
            self.close_sheet();
        }
    }

    /// Fin d'un rattachement du code `code` : ligne ajoutée, et fiche fermée si c'est encore la
    /// sienne ; en cas de refus la fiche reste. Sans effet si le scanner est déjà fermé.
    fn settle(self, code: &str, done: Option<Scanned>) {
        let Some(same) = self
            .unknown
            .try_with_untracked(|sheet| sheet.as_ref().is_some_and(|sheet| sheet.code == code))
        else {
            return;
        };
        if let Some(Scanned::Added(added)) = done {
            self.push_added(added);
            if same {
                self.close_sheet();
            }
        }
    }

    fn push_added(self, added: ScanAdded) {
        camera::vibrate();
        let line = Line::Added {
            added,
            at_ms: js_sys::Date::now(),
            undone: false,
        };
        self.lines.update(|lines| lines.insert(0, line));
    }

    /// Un tour de boucle : lit l'image si rien n'est en cours.
    fn tick(self) {
        self.now.set(js_sys::Date::now());
        if self.detecting.get_value()
            || self.sending.get_untracked()
            || self.unknown.with_untracked(Option::is_some)
        {
            return;
        }
        let Some(video) = self.video.get_untracked() else {
            return;
        };
        let Some(stream) = self.stream.get_value() else {
            return;
        };
        if video.src_object().is_none() {
            // Flux arrivé avant la vidéo : il est branché ici.
            camera::show(&video, &stream);
        }
        if video.ready_state() < HAVE_CURRENT_DATA {
            return;
        }
        let Some(detector) = self.detector.get_value() else {
            return;
        };
        self.detecting.set_value(true);
        spawn_local(async move {
            let found = camera::detect(&detector, &video).await;
            if self.detecting.try_set_value(false).is_some() {
                return; // scanner fermé entre-temps
            }
            // Une saisie manuelle partie entre-temps : l'image n'est pas consommée.
            if self.sending.get_untracked() || self.unknown.with_untracked(Option::is_some) {
                return;
            }
            let codes = found
                .iter()
                .filter_map(|(raw, format)| code_from_detection(raw, format))
                .collect();
            let now = js_sys::Date::now();
            if let Some(Some(code)) = self.repeat.try_update_value(|r| r.first_new(codes, now)) {
                self.send(&code, false);
            }
        });
    }

    /// `POST /api/scan` ; `manual` : code saisi à la main.
    fn send(self, code: &str, manual: bool) {
        self.sending.set(true);
        let request = api::post::<Scanned>(
            "/scan".to_owned(),
            ScanRequest {
                code: code.to_owned(),
            },
        );
        self.data.act_with(request, SCAN_TOPICS, move |done| {
            if self.sending.try_set(false).is_some() {
                return; // scanner fermé entre-temps
            }
            // Le temps de la requête n'est pas une absence des codes devant la caméra.
            self.repeat.update_value(|r| r.resume(js_sys::Date::now()));
            match done {
                Some(Scanned::Added(added)) => self.push_added(added),
                Some(Scanned::Unknown(unknown)) => self.unknown.set(Some(unknown)),
                None => return,
            }
            if manual {
                self.typed.set(String::new());
            }
        });
    }

    /// « Annuler le dernier » ; refus (409 trop tard) : le message du serveur.
    fn undo(self) {
        let now = js_sys::Date::now();
        let Some(undo) = self.lines.with_untracked(|lines| undo_target(lines, now)) else {
            return;
        };
        self.undoing.set(true);
        let request = api::post_done(format!("/scan/{undo}/undo"), None::<()>);
        self.data.act_with(request, SCAN_TOPICS, move |done| {
            if self.undoing.try_set(false).is_some() || done.is_none() {
                return;
            }
            self.lines.update(|lines| {
                for line in lines {
                    if let Line::Added { added, undone, .. } = line
                        && added.undo == undo
                    {
                        *undone = true;
                    }
                }
            });
        });
    }

    /// Caméra éteinte en arrière-plan, rallumée au retour.
    fn follow_visibility(self) {
        if camera::hidden() {
            self.stop_camera();
        } else {
            self.start();
        }
    }
}

/// Scanner : caméra, liste de la session, annulation, saisie manuelle.
#[component]
pub fn ScanPanel(data: Data, open: RwSignal<bool>) -> impl IntoView {
    let scanner = Scanner::new(data);
    match camera::detector_available().then(camera::detector) {
        Some(Ok(detector)) => scanner.detector.set_value(Some(detector)),
        _ => scanner.give_up(NO_DETECTOR),
    }
    scanner.start();
    match set_interval_with_handle(move || scanner.tick(), TICK) {
        Ok(handle) => on_cleanup(move || handle.clear()),
        Err(_) => scanner.give_up(NO_CAMERA),
    }
    let visibility =
        window_event_listener_untyped("visibilitychange", move |_| scanner.follow_visibility());
    on_cleanup(move || {
        visibility.remove();
        scanner.stop_camera();
    });

    let undoable = Memo::new(move |_| {
        let now = scanner.now.get();
        scanner
            .lines
            .with(|lines| undo_target(lines, now))
            .is_some()
    });
    let finish = move |_| {
        scanner.stop_camera();
        open.set(false);
    };
    view! {
        <section class="scan card" aria-label="Scanner">
            <h3>"Scanner"</h3>
            <video
                node_ref=scanner.video
                autoplay=true
                muted=true
                playsinline=true
                hidden=move || scanner.trouble.with(Option::is_some)
            ></video>
            {move || scanner.unknown.get().map(|sheet| view! { <UnknownSheet scanner sheet /> })}
            {move || scanner.trouble.get().map(|why| view! { <p class="notice" role="alert">{why}</p> })}
            <ul class="scan-lines" aria-live="polite">
                {move || scanner.lines.get().into_iter().map(line_view).collect_view()}
            </ul>
            <div class="fields">
                <button
                    class="btn"
                    type="button"
                    disabled=move || !undoable.get() || scanner.undoing.get()
                    on:click=move |_| scanner.undo()
                >
                    "Annuler le dernier"
                </button>
                <button
                    class="btn"
                    type="button"
                    aria-expanded=move || scanner.manual.get().to_string()
                    on:click=move |_| scanner.manual.update(|open| *open = !*open)
                >
                    "Saisir le code"
                </button>
                <button class="btn primary" type="button" on:click=finish>
                    "Terminer"
                </button>
            </div>
            {move || scanner.manual.get().then(|| view! { <ManualEntry scanner /> })}
        </section>
    }
}

/// Une ligne de la session : « ✓ Lait +1 L », rayée une fois annulée.
fn line_view(line: Line) -> impl IntoView {
    match line {
        Line::Added { added, undone, .. } => view! {
            <li class:undone=undone>{format!("✓ {} +{}", added.name, added.added)}</li>
        }
        .into_any(),
        Line::Unknown(code) => view! { <li>{format!("Code inconnu : {code}")}</li> }.into_any(),
    }
}

/// Saisie du code à la main : même suite que la caméra (refus 422 : message du serveur).
#[component]
fn ManualEntry(scanner: Scanner) -> impl IntoView {
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let code = scanner.typed.get_untracked().trim().to_owned();
        // Une fiche ouverte ne se remplace pas : « Ignorer » ou « Créer » d'abord.
        let sheet_open = scanner.unknown.with_untracked(Option::is_some);
        if !code.is_empty() && !scanner.sending.get_untracked() && !sheet_open {
            scanner.send(&code, true);
        }
    };
    view! {
        <form class="fields" on:submit=submit>
            <input
                inputmode="numeric"
                autocomplete="off"
                aria-label="Code-barres"
                placeholder="Code-barres (8 à 13 chiffres)"
                required
                bind:value=scanner.typed
            />
            <button class="btn primary" type="submit" disabled=move || scanner.sending.get() || scanner.unknown.with(Option::is_some)>
                "Envoyer"
            </button>
        </form>
    }
}

#[cfg(test)]
mod tests {
    use cuisine_api::ProductId;

    use super::*;

    fn added(undo: i64, at_ms: f64, undone: bool) -> Line {
        Line::Added {
            added: ScanAdded {
                undo,
                seconds: 900,
                product: ProductId::new("p-1"),
                name: "Lait".to_owned(),
                added: "1 L".to_owned(),
            },
            at_ms,
            undone,
        }
    }

    #[test]
    fn undo_targets_the_latest_line_not_yet_undone() {
        let lines = [
            Line::Unknown("96385074".to_owned()),
            added(3, 3_000.0, true),
            added(2, 2_000.0, false),
            added(1, 1_000.0, false),
        ];
        assert_eq!(undo_target(&lines, 5_000.0), Some(2));
        assert_eq!(undo_target(&[], 5_000.0), None);
    }

    #[test]
    fn undo_is_off_once_the_latest_line_is_too_old() {
        let lines = [added(2, 0.0, false), added(1, 0.0, false)];
        assert_eq!(undo_target(&lines, 900_000.0), Some(2));
        assert_eq!(undo_target(&lines, 900_001.0), None);
    }
}
