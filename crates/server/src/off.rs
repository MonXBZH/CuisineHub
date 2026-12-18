//! Client Open Food Facts : retrouve le nom d'un code-barres inconnu.
//!
//! Le site tolère peu de requêtes par adresse : une seule à la fois, au plus [`RATE_MAX`] par
//! minute, et au-delà on répond « indisponible » tout de suite plutôt que de risquer un bannissement.

use std::collections::VecDeque;
use std::io::Read;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cuisine_core::Barcode;
use serde_json::Value;
use tokio::sync::Mutex;

use crate::store::is_invisible;
use crate::store::scan::Cached;

/// Délai de connexion, d'écriture, de lecture et total d'une requête.
const TIMEOUT: Duration = Duration::from_secs(4);
/// Attente de son tour (une requête à la fois), au plus.
const TURN_WAIT: Duration = Duration::from_secs(4);
/// Fenêtre du plafond de requêtes.
const RATE_WINDOW: Duration = Duration::from_secs(60);
/// Requêtes par fenêtre, au plus (le site tolère 15 par minute et par adresse).
const RATE_MAX: usize = 10;
/// Corps de réponse lu, au plus.
const BODY_MAX: u64 = 256 * 1024;
const NAME_MAX: usize = 80;
const BRANDS_MAX: usize = 80;
const QUANTITY_MAX: usize = 40;
const TAGS_MAX: usize = 50;
const TAG_MAX_LEN: usize = 80;
const FIELDS: &str = "product_name,product_name_fr,brands,quantity,categories_tags";

/// Une réponse d'Open Food Facts, ou l'impossibilité d'en obtenir une.
pub(crate) enum Lookup {
    /// Le code est connu, ou bien le site dit ne pas le connaître.
    Answer(Cached),
    /// Désactivé, plafond atteint, tour non obtenu, panne ou réponse inexploitable.
    Unavailable,
}

struct Inner {
    base: String,
    agent: ureq::Agent,
    /// Instants des requêtes récentes ; son verrou, gardé pendant l'appel, sérialise les requêtes.
    recent: Arc<Mutex<VecDeque<Instant>>>,
}

/// Client Open Food Facts (`None` : désactivé).
#[derive(Clone)]
pub(crate) struct Off(Option<Arc<Inner>>);

impl Off {
    pub(crate) fn new(base: Option<String>) -> Self {
        Self(base.map(|base| {
            Arc::new(Inner {
                base,
                agent: agent(),
                recent: Arc::new(Mutex::new(VecDeque::new())),
            })
        }))
    }

    pub(crate) async fn lookup(&self, code: &Barcode) -> Lookup {
        let Some(inner) = &self.0 else {
            return Lookup::Unavailable;
        };
        let Ok(mut recent) =
            tokio::time::timeout(TURN_WAIT, Arc::clone(&inner.recent).lock_owned()).await
        else {
            tracing::warn!(code = code.as_str(), "Open Food Facts : tour non obtenu");
            return Lookup::Unavailable;
        };
        let now = Instant::now();
        while recent
            .front()
            .is_some_and(|t| now.duration_since(*t) >= RATE_WINDOW)
        {
            recent.pop_front();
        }
        if recent.len() >= RATE_MAX {
            tracing::warn!(code = code.as_str(), "Open Food Facts : plafond atteint");
            return Lookup::Unavailable;
        }
        recent.push_back(now);
        let url = format!(
            "{}/api/v2/product/{}.json?fields={FIELDS}",
            inner.base,
            code.as_str()
        );
        let agent = inner.agent.clone();
        // Le verrou part avec l'appel bloquant : il n'est rendu qu'à la fin de la requête, même si
        // l'appelant abandonne l'attente (client parti, délai du serveur).
        let fetched = tokio::task::spawn_blocking(move || {
            let result = fetch(&agent, &url);
            drop(recent);
            result
        })
        .await;
        let answer = fetched
            .ok()
            .flatten()
            .and_then(|(s, body)| parse_answer(s, &body));
        if answer.is_none() {
            tracing::warn!(
                code = code.as_str(),
                "Open Food Facts : pas de réponse exploitable"
            );
        }
        answer.map_or(Lookup::Unavailable, Lookup::Answer)
    }
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(TIMEOUT)
        .timeout_read(TIMEOUT)
        .timeout_write(TIMEOUT)
        .timeout(TIMEOUT)
        // Une redirection mènerait ailleurs que chez Open Food Facts : elle compte comme une panne.
        .redirects(0)
        .user_agent(concat!(
            "CuisineHub/",
            env!("CARGO_PKG_VERSION"),
            " (https://github.com/MonXBZH/CuisineHub)"
        ))
        .build()
}

/// Statut et corps de la réponse ; `None` en cas de panne réseau, de 5xx ou de corps trop gros.
fn fetch(agent: &ureq::Agent, url: &str) -> Option<(u16, String)> {
    let response = match agent.get(url).call() {
        Ok(response) => response,
        Err(ureq::Error::Status(404, _)) => return Some((404, String::new())),
        Err(_) => return None,
    };
    let status = response.status();
    let mut body = Vec::new();
    response
        .into_reader()
        .take(BODY_MAX + 1)
        .read_to_end(&mut body)
        .ok()?;
    if body.len() as u64 > BODY_MAX {
        return None;
    }
    Some((status, String::from_utf8(body).ok()?))
}

/// Lit la réponse du site : inconnu (404 ou `status` 0), trouvé (`status` 1, nom éventuellement absent), ou `None`.
fn parse_answer(status: u16, body: &str) -> Option<Cached> {
    let unknown = Cached {
        found: false,
        name: None,
        brands: None,
        quantity: None,
        categories: Vec::new(),
    };
    if status == 404 {
        return Some(unknown);
    }
    if status != 200 {
        return None;
    }
    let json: Value = serde_json::from_str(body).ok()?;
    match json.get("status")?.as_i64()? {
        0 => Some(unknown),
        1 => {
            let product = json.get("product")?;
            let text = |key: &str, max: usize| clean(product.get(key)?.as_str()?, max);
            Some(Cached {
                found: true,
                name: text("product_name_fr", NAME_MAX).or_else(|| text("product_name", NAME_MAX)),
                brands: text("brands", BRANDS_MAX),
                quantity: text("quantity", QUANTITY_MAX),
                categories: tags(product.get("categories_tags")),
            })
        }
        _ => None,
    }
}

/// Texte sans caractères de contrôle ni invisibles, espaces réduits, tronqué ; `None` si vide.
fn clean(raw: &str, max_chars: usize) -> Option<String> {
    let spaced: String = raw
        .chars()
        .filter(|c| c.is_whitespace() || !(c.is_control() || is_invisible(*c)))
        .collect();
    let text: String = spaced
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max_chars)
        .collect();
    let text = text.trim_end().to_owned();
    (!text.is_empty()).then_some(text)
}

/// Étiquettes `[a-z0-9:-]` de 80 caractères au plus, 50 au plus ; les autres sont écartées.
fn tags(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|t| {
            !t.is_empty()
                && t.len() <= TAG_MAX_LEN
                && t.bytes()
                    .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b':' | b'-'))
        })
        .take(TAGS_MAX)
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::Router;
    use axum::extract::State;
    use axum::http::{HeaderMap, StatusCode, Uri};
    use axum::routing::get;

    use super::*;

    const FOUND: &str = r#"{"status":1,"product":{"product_name":"Hazelnut spread","product_name_fr":"Pâte à tartiner","brands":"Nutella","quantity":"400 g","categories_tags":["en:spreads","fr:pâtes","en:sweet"]}}"#;

    fn code() -> Barcode {
        Barcode::parse("3017620422003").expect("code valide")
    }

    #[test]
    fn parse_found_prefers_french_name() {
        let got = parse_answer(200, FOUND).expect("trouvé");
        assert!(got.found);
        assert_eq!(got.name.as_deref(), Some("Pâte à tartiner"));
        assert_eq!(got.brands.as_deref(), Some("Nutella"));
        assert_eq!(got.quantity.as_deref(), Some("400 g"));
        assert_eq!(got.categories, ["en:spreads", "en:sweet"]);
        let en = r#"{"status":1,"product":{"product_name":"Spread","product_name_fr":""}}"#;
        assert_eq!(
            parse_answer(200, en).expect("trouvé").name.as_deref(),
            Some("Spread")
        );
    }

    #[test]
    fn parse_404_and_status_0_are_unknown() {
        for (status, body) in [(404, ""), (404, "<html>"), (200, r#"{"status":0}"#)] {
            let got = parse_answer(status, body).expect("inconnu");
            assert!(!got.found && got.name.is_none() && got.categories.is_empty());
        }
    }

    #[test]
    fn parse_found_without_usable_name_is_cached_nameless() {
        for body in [
            r#"{"status":1,"product":{"quantity":"400 g"}}"#,
            r#"{"status":1,"product":{"product_name":" \u0007 ","quantity":"400 g"}}"#,
        ] {
            let got = parse_answer(200, body).expect("trouvé");
            assert!(got.found && got.name.is_none());
            assert_eq!(got.quantity.as_deref(), Some("400 g"));
        }
    }

    #[test]
    fn parse_garbage_is_none() {
        for (status, body) in [
            (200, "pas du json"),
            (200, "{}"),
            (200, r#"{"status":2}"#),
            (500, r#"{"status":1}"#),
            (302, ""),
        ] {
            assert_eq!(parse_answer(status, body), None, "{status} {body}");
        }
    }

    #[test]
    fn parse_strips_control_chars_and_truncates_long_name() {
        let long = format!("Pâtes \u{0007}\u{202E}{}", "é".repeat(5_000));
        let body = serde_json::json!({"status":1,"product":{"product_name":long,
            "brands":"A\nB  \u{200B}C","quantity":"x".repeat(100)}})
        .to_string();
        let got = parse_answer(200, &body).expect("trouvé");
        let name = got.name.expect("nom");
        assert_eq!(name.chars().count(), 80);
        assert!(name.starts_with("Pâtes é") && !name.contains(['\u{7}', '\u{202E}']));
        assert_eq!(got.brands.as_deref(), Some("A B C"));
        assert_eq!(got.quantity.expect("contenance").chars().count(), 40);
    }

    #[test]
    fn parse_drops_odd_category_tags() {
        let too_long = "a".repeat(81);
        let tags: Vec<String> = ["en:ok", "EN:Upper", "a b", "", "é", &too_long]
            .iter()
            .map(|t| (*t).to_owned())
            .chain((0..60).map(|i| format!("en:t{i}")))
            .collect();
        let body = serde_json::json!({"status":1,"product":{"product_name":"X",
            "categories_tags":tags}})
        .to_string();
        let got = parse_answer(200, &body).expect("trouvé");
        assert_eq!(got.categories.len(), 50);
        assert_eq!(got.categories[0], "en:ok");
        assert_eq!(got.categories[1], "en:t0");
    }

    #[derive(Default)]
    struct Fake {
        calls: AtomicUsize,
        running: AtomicUsize,
        overlaps: AtomicUsize,
        seen: std::sync::Mutex<Vec<(String, String)>>,
        delay_ms: u64,
        body: String,
        status: u16,
    }

    async fn answer(
        State(fake): State<Arc<Fake>>,
        uri: Uri,
        headers: HeaderMap,
    ) -> (StatusCode, String) {
        fake.calls.fetch_add(1, Ordering::SeqCst);
        if fake.running.fetch_add(1, Ordering::SeqCst) > 0 {
            fake.overlaps.fetch_add(1, Ordering::SeqCst);
        }
        let agent = headers
            .get("user-agent")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        fake.seen
            .lock()
            .expect("verrou")
            .push((uri.to_string(), agent));
        tokio::time::sleep(Duration::from_millis(fake.delay_ms)).await;
        fake.running.fetch_sub(1, Ordering::SeqCst);
        (
            StatusCode::from_u16(fake.status).expect("statut"),
            fake.body.clone(),
        )
    }

    async fn serve(fake: Fake) -> (String, Arc<Fake>) {
        let fake = Arc::new(fake);
        let app = Router::new().fallback(get(answer)).with_state(fake.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("port");
        let base = format!("http://{}", listener.local_addr().expect("adresse"));
        tokio::spawn(async move { axum::serve(listener, app).await });
        (base, fake)
    }

    fn found_fake() -> Fake {
        Fake {
            body: FOUND.to_owned(),
            status: 200,
            ..Fake::default()
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn lookup_against_fake_server_found() {
        let (base, fake) = serve(found_fake()).await;
        let Lookup::Answer(got) = Off::new(Some(base)).lookup(&code()).await else {
            panic!("réponse attendue");
        };
        assert!(got.found && got.name.as_deref() == Some("Pâte à tartiner"));
        let seen = fake.seen.lock().expect("verrou");
        let (uri, agent) = &seen[0];
        assert!(
            uri.starts_with("/api/v2/product/3017620422003.json?fields="),
            "{uri}"
        );
        assert!(uri.contains("categories_tags"), "{uri}");
        assert!(
            agent.starts_with("CuisineHub/") && !agent.contains('@'),
            "{agent}"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn lookup_404_is_an_unknown_answer_and_5xx_is_unavailable() {
        let (base, _) = serve(Fake {
            status: 404,
            ..Fake::default()
        })
        .await;
        let Lookup::Answer(got) = Off::new(Some(base)).lookup(&code()).await else {
            panic!("inconnu attendu");
        };
        assert!(!got.found);
        let (base, _) = serve(Fake {
            status: 503,
            ..Fake::default()
        })
        .await;
        assert!(matches!(
            Off::new(Some(base)).lookup(&code()).await,
            Lookup::Unavailable
        ));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn lookup_server_down_is_unavailable() {
        let off = Off::new(Some("http://127.0.0.1:1".to_owned()));
        assert!(matches!(off.lookup(&code()).await, Lookup::Unavailable));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn lookup_disabled_is_unavailable_without_call() {
        assert!(matches!(
            Off::new(None).lookup(&code()).await,
            Lookup::Unavailable
        ));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn lookup_rate_cap_answers_unavailable_after_10_calls_in_60_s() {
        let (base, fake) = serve(found_fake()).await;
        let off = Off::new(Some(base));
        for _ in 0..10 {
            assert!(matches!(off.lookup(&code()).await, Lookup::Answer(_)));
        }
        assert!(matches!(off.lookup(&code()).await, Lookup::Unavailable));
        assert_eq!(fake.calls.load(Ordering::SeqCst), 10);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn lookup_huge_body_is_unavailable() {
        let (base, _) = serve(Fake {
            status: 200,
            body: "x".repeat(1024 * 1024),
            ..Fake::default()
        })
        .await;
        assert!(matches!(
            Off::new(Some(base)).lookup(&code()).await,
            Lookup::Unavailable
        ));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_lookups_run_one_after_the_other() {
        let (base, fake) = serve(Fake {
            delay_ms: 300,
            ..found_fake()
        })
        .await;
        let off = Off::new(Some(base));
        let code = code();
        let (a, b) = tokio::join!(off.lookup(&code), off.lookup(&code));
        assert!(matches!(a, Lookup::Answer(_)) && matches!(b, Lookup::Answer(_)));
        assert_eq!(fake.calls.load(Ordering::SeqCst), 2);
        assert_eq!(fake.overlaps.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn abandoned_lookup_still_holds_its_turn() {
        let (base, fake) = serve(Fake {
            delay_ms: 300,
            ..found_fake()
        })
        .await;
        let off = Off::new(Some(base));
        let code = code();
        let abandoned = tokio::time::timeout(Duration::from_millis(50), off.lookup(&code)).await;
        assert!(abandoned.is_err(), "le premier appel devait être abandonné");
        assert!(matches!(off.lookup(&code).await, Lookup::Answer(_)));
        assert_eq!(fake.calls.load(Ordering::SeqCst), 2);
        assert_eq!(fake.overlaps.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn redirect_is_never_followed() {
        let hits = Arc::new(AtomicUsize::new(0));
        let counted = hits.clone();
        let app = Router::new()
            .route(
                "/target",
                get(move || async move {
                    counted.fetch_add(1, Ordering::SeqCst);
                    FOUND
                }),
            )
            .fallback(get(|| async {
                (StatusCode::FOUND, [("location", "/target")], "")
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("port");
        let base = format!("http://{}", listener.local_addr().expect("adresse"));
        tokio::spawn(async move { axum::serve(listener, app).await });
        assert!(matches!(
            Off::new(Some(base)).lookup(&code()).await,
            Lookup::Unavailable
        ));
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }
}
