//! Conversion des recettes officielles monsieur-cuisine.com vers le modèle du hub.
//!
//! L'API publique (celle qu'utilise Toque, `core/recipes/McOnline.kt`) renvoie des fiches dont
//! les champs sont souvent absents ou nuls : tout est optionnel à la lecture, et la conversion
//! préfère « ingrédient non suivi » à un rapprochement douteux. Le téléchargement lui-même
//! (réseau, cadence, cache) vit hors de cette crate.

use std::cmp::{Ordering, Reverse};
use std::num::NonZeroU32;
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;
use thiserror::Error;

use crate::catalog::Catalog;
use crate::ids::{ProductId, RecipeId};
use crate::machine::{MachineSetting, Program};
use crate::quantity::{Qty, Unit};
use crate::recipe::{Ingredient, Provenance, Recipe, Source, Step, TrackedAmount, Visibility};
use crate::text::{normalize, prefix_match, significant_words};

/// Mention de source des recettes importées.
const SOURCE_NOTE: &str = "Recette officielle Monsieur Cuisine (Lidl)";
/// Adresse de l'API publique des recettes officielles (celle de l'application du robot).
pub const API: &str = "https://mc-api.tecpal.com";
/// Type d'appareil du Monsieur Cuisine Smart (le Connect : « MC2.0 »).
pub const DEVICE: &str = "MC3.0";
/// Fiches par page de liste.
pub const PAGE_SIZE: u32 = 100;
/// Parts retenues quand la fiche n'en indique pas.
const DEFAULT_SERVINGS: u32 = 4;
/// Vitesse maximale du robot.
const MAX_SPEED: f64 = 10.0;
/// Température par défaut du rissolage.
const ROAST_DEFAULT_TEMP: f64 = 130.0;
/// Température de la cuisson vapeur.
const STEAM_TEMP: u16 = 120;
/// Vitesse du programme pétrir.
const KNEAD_SPEED: u8 = 4;

/// Adresse d'une page de la liste des recettes officielles du Smart.
#[must_use]
pub fn list_url(page: u32) -> String {
    format!(
        "{API}/api/v2/recipes/page/{page}/size/{PAGE_SIZE}\
         ?filters%5BdeviceTypes%5D%5B%5D={DEVICE}&filters%5Bsource%5D%5B%5D=official"
    )
}

/// Adresse d'une fiche.
#[must_use]
pub fn recipe_url(id: u64) -> String {
    format!("{API}/api/v2/recipes/{id}")
}

// ---------- Format de l'API (lecture tolérante) ----------

/// Réponse d'une page de liste : de quoi savoir quoi télécharger sans lire les fiches.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ListResponse {
    #[serde(default)]
    data: Option<ListData>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ListData {
    total_page: Option<u32>,
    recipes: Option<Vec<ListEntry>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ListEntry {
    id: Option<u64>,
    last_updated: Option<String>,
}

impl ListResponse {
    /// Nombre de pages annoncé, au moins une.
    #[must_use]
    pub fn pages(&self) -> u32 {
        self.data
            .as_ref()
            .and_then(|d| d.total_page)
            .unwrap_or(1)
            .max(1)
    }

    /// Fiches de la page : identifiant et date de mise à jour annoncée. Une fiche sans
    /// identifiant est ignorée.
    #[must_use]
    pub fn entries(&self) -> Vec<(u64, String)> {
        self.data
            .as_ref()
            .and_then(|d| d.recipes.as_deref())
            .unwrap_or_default()
            .iter()
            .filter_map(|e| {
                let id = e.id.filter(|&id| id > 0)?;
                Some((id, e.last_updated.clone().unwrap_or_default()))
            })
            .collect()
    }
}

/// Réponse de `/api/v2/recipes/{id}`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct RecipeResponse {
    #[serde(default)]
    data: Option<ResponseData>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ResponseData {
    #[serde(default)]
    recipe: Option<ApiRecipe>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ApiRecipe {
    id: Option<u64>,
    name: Option<String>,
    duration: Option<f64>,
    last_updated: Option<String>,
    device_types: Option<Vec<String>>,
    default_serving_size_id: Option<u64>,
    serving_sizes: Option<Vec<ServingSize>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct ServingSize {
    id: Option<u64>,
    amount: Option<f64>,
    ingredients: Option<Vec<ApiIngredient>>,
    steps: Option<Vec<ApiStep>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct ApiIngredient {
    order: Option<f64>,
    amount: Option<Amount>,
    unit: Option<String>,
    name: Option<String>,
}

/// Quantité tantôt en texte (« 1/2 »), tantôt en nombre.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum Amount {
    Text(String),
    Number(f64),
}

impl Amount {
    fn as_text(&self) -> String {
        match self {
            Self::Text(s) => s.clone(),
            Self::Number(n) => n.to_string(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ApiStep {
    order: Option<f64>,
    name: Option<String>,
    description: Option<String>,
    device_setting: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct DeviceSetting {
    mode: Option<String>,
    reverse: Option<bool>,
    settings: Option<Vec<DeviceStep>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct DeviceStep {
    order: Option<f64>,
    time: Option<f64>,
    speed: Option<f64>,
    speed_float: Option<f64>,
    temperature: Option<f64>,
    weight: Option<f64>,
}

// ---------- Résultat ----------

/// Recette Lidl convertie, avec ses métadonnées de synchronisation.
#[derive(Debug, Clone, PartialEq)]
pub struct LidlRecipe {
    /// Recette au format du hub (tiers, privée, source renseignée).
    pub recipe: Recipe,
    /// Identifiant dans l'API.
    pub api_id: u64,
    /// Date de dernière mise à jour côté site (synchro incrémentale).
    pub updated: String,
    /// Appareils compatibles (« MC3.0 » = Smart).
    pub device_types: Vec<String>,
}

/// Fiche inutilisable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ConvertError {
    /// La réponse ne contient pas de recette.
    #[error("réponse sans recette")]
    MissingRecipe,
    /// La recette n'a pas d'identifiant.
    #[error("recette sans identifiant")]
    MissingId,
    /// La recette n'a pas de nom.
    #[error("recette sans nom")]
    MissingName,
}

/// Fiche de l'API → recette du hub.
///
/// # Errors
/// [`ConvertError`] si la fiche n'a pas de recette, d'identifiant ou de nom.
pub fn convert(response: &RecipeResponse, catalog: &Catalog) -> Result<LidlRecipe, ConvertError> {
    let r = response
        .data
        .as_ref()
        .and_then(|d| d.recipe.as_ref())
        .ok_or(ConvertError::MissingRecipe)?;
    let api_id = r.id.filter(|&id| id > 0).ok_or(ConvertError::MissingId)?;
    let title = r.name.as_deref().map(str::trim).filter(|n| !n.is_empty());
    let title = title.ok_or(ConvertError::MissingName)?.to_owned();

    let sizes = r.serving_sizes.as_deref().unwrap_or_default();
    let default_size = sizes
        .iter()
        .find(|s| s.id.is_some() && s.id == r.default_serving_size_id)
        .or_else(|| sizes.first());
    let empty = ServingSize::default();
    let size = default_size.unwrap_or(&empty);

    let servings = size
        .amount
        .filter(|a| *a > 0.0)
        .and_then(|a| NonZeroU32::new(to_u32(a)))
        .unwrap_or(NonZeroU32::new(DEFAULT_SERVINGS).unwrap_or(NonZeroU32::MIN));

    Ok(LidlRecipe {
        recipe: Recipe {
            id: RecipeId::new(format!("lidl-{api_id}")),
            title,
            servings,
            minutes: r.duration.map_or(0, to_u32),
            provenance: Provenance::ThirdParty {
                source: Source {
                    url: None,
                    note: SOURCE_NOTE.to_owned(),
                },
            },
            visibility: Visibility::Private,
            ingredients: ingredients(size.ingredients.as_deref().unwrap_or_default(), catalog),
            steps: steps(size.steps.as_deref().unwrap_or_default()),
        },
        api_id,
        updated: r.last_updated.clone().unwrap_or_default(),
        device_types: r.device_types.clone().unwrap_or_default(),
    })
}

// ---------- Ingrédients ----------

/// « 3 citrons non traités » : quantité (et unité) écrites dans le nom.
static LEADING_QTY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^([0-9]+(?:[.,][0-9]+)?|½|¼|¾)[ \t]*(kg|g|cl|ml|l)?[ \t]+(.+)$")
        .expect("regex valide")
});

fn ingredients(raw: &[ApiIngredient], catalog: &Catalog) -> Vec<Ingredient> {
    let mut sorted: Vec<&ApiIngredient> = raw
        .iter()
        .filter(|i| i.name.as_deref().is_some_and(|n| !n.trim().is_empty()))
        .collect();
    sorted.sort_by(|a, b| by_order(a.order, b.order));
    sorted.into_iter().map(|i| ingredient(i, catalog)).collect()
}

fn ingredient(i: &ApiIngredient, catalog: &Catalog) -> Ingredient {
    let amount = i.amount.as_ref().map_or_default(Amount::as_text);
    let amount = amount
        .strip_suffix(".0")
        .unwrap_or(&amount)
        .trim()
        .to_owned();
    let unit = i.unit.clone().unwrap_or_default();
    let name = i.name.clone().unwrap_or_default();
    let label = [amount.as_str(), unit.trim(), name.trim()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");

    // Certaines fiches mettent la quantité dans le nom et laissent `amount` vide.
    let lead = if amount.is_empty() {
        LEADING_QTY_RE.captures(&name)
    } else {
        None
    };
    let (amount, unit, name) = match &lead {
        Some(c) => (
            c[1].to_owned(),
            c.get(2).map_or(unit.clone(), |m| m.as_str().to_owned()),
            c[3].to_owned(),
        ),
        None => (amount, unit, name.clone()),
    };

    let tracked = match_ingredient(&name, catalog).and_then(|product| {
        let p = catalog.get(&product)?;
        let qty = to_base(&amount, &unit, p.unit, p.each)?;
        Some(TrackedAmount { product, qty })
    });
    Ingredient {
        label: Some(label),
        tracked,
    }
}

/// Nom d'ingrédient → produit du stock. Le mot principal du produit doit apparaître dans le nom,
/// sinon rien : mieux vaut « non suivi » que faux (« saumon fumé » n'est pas « lardons fumés »).
///
/// Le meilleur produit est celui qui reconnaît le plus de mots du nom ; à égalité, celui dont il
/// reste le moins de mots inutilisés, car il est alors désigné en entier (« pommes » désigne
/// « Pomme », pas « Pomme de terre »). Deux produits aussi plausibles ne sont pas départagés :
/// rapprocher au hasard retirerait du stock un produit que personne n'a cuisiné.
#[must_use]
pub fn match_ingredient(name: &str, catalog: &Catalog) -> Option<ProductId> {
    let normalized = normalize(name);
    let words: Vec<&str> = significant_words(&normalized).collect();
    // (produit, mots du nom reconnus, mots du produit laissés de côté)
    let mut candidates: Vec<(&ProductId, usize, usize)> = Vec::new();
    for (id, product) in catalog.iter() {
        let head = product.head_word();
        if head.is_empty() || !words.iter().any(|w| prefix_match(w, &head)) {
            continue;
        }
        let vocab = product.vocabulary();
        let score = words
            .iter()
            .filter(|w| vocab.iter().any(|v| prefix_match(w, v)))
            .count();
        if score > 0 {
            candidates.push((id, score, vocab.len().saturating_sub(score)));
        }
    }
    let rank = |&(_, score, extra): &(&ProductId, usize, usize)| (Reverse(score), extra);
    let best = *candidates.iter().min_by_key(|c| rank(c))?;
    let ambiguous = candidates.iter().filter(|c| rank(c) == rank(&best)).count() > 1;
    (!ambiguous).then(|| best.0.clone())
}

static FRACTION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(\d+)\s*/\s*(\d+)$").expect("regex valide"));
static NUMBER_PREFIX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:\d+(?:\.\d*)?|\.\d+)").expect("regex valide"));

/// Quantité dans l'unité de base du produit, ou `None` si non convertible
/// (« c. à soupe », « pincée »…). `each` : poids moyen d'une pièce d'un produit au poids.
#[must_use]
pub fn to_base(amount: &str, unit: &str, base: Unit, each: Option<Qty>) -> Option<Qty> {
    let n = parse_amount(amount).filter(|n| *n > 0.0)?;
    let u = normalize(unit).to_lowercase();
    let mass = match u.as_str() {
        "g" | "gr" => Some(1.0),
        "kg" => Some(1000.0),
        _ => None,
    };
    let volume = match u.as_str() {
        "ml" => Some(1.0),
        "cl" => Some(10.0),
        "dl" => Some(100.0),
        "l" => Some(1000.0),
        _ => None,
    };
    let piece_word = |extra: &[&str]| {
        u.is_empty() || ["piece", "pieces"].contains(&u.as_str()) || extra.contains(&u.as_str())
    };
    let value = match (base, mass, volume) {
        // shortcut: pour un liquide, 1 g ≈ 1 ml (huile, lait…) ; densité par produit si l'écart gêne.
        (Unit::G, Some(m), _) | (Unit::Ml, Some(m), None) => n * m,
        (Unit::Ml, _, Some(v)) => n * v,
        (Unit::G, None, _) if piece_word(&[]) => n * each?.to_f64(),
        (Unit::Pc, _, _) if piece_word(&["gousse", "gousses", "unite", "unites"]) => n,
        _ => return None,
    };
    Qty::from_f64(value).filter(|q| !q.is_zero())
}

/// « 1/2 », « ½ », « 2,5 », « 2-3 » (→ 2, comme `parseFloat`).
fn parse_amount(amount: &str) -> Option<f64> {
    let a = amount
        .replace(',', ".")
        .replace('½', "1/2")
        .replace('¼', "1/4")
        .replace('¾', "3/4");
    let a = a.trim();
    if let Some(c) = FRACTION_RE.captures(a) {
        let num: f64 = c[1].parse().ok()?;
        let den: f64 = c[2].parse().ok()?;
        return (den > 0.0).then(|| num / den);
    }
    NUMBER_PREFIX_RE.find(a)?.as_str().parse().ok()
}

// ---------- Étapes ----------

static BREAK_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)<br\s*/?>|</p>|</li>").expect("regex valide"));
static TAG_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").expect("regex valide"));
static SPACES_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[ \t\u{a0}]{2,}").expect("regex valide"));
static NEWLINES_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\n{3,}").expect("regex valide"));

/// HTML simple de l'API → texte brut (sauts de ligne gardés).
#[must_use]
pub fn plain_text(html: &str) -> String {
    let text = BREAK_RE.replace_all(html, "\n");
    let text = TAG_RE.replace_all(&text, "");
    let text = text
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "’")
        .replace("&rsquo;", "’");
    let text = SPACES_RE.replace_all(&text, " ");
    NEWLINES_RE.replace_all(&text, "\n\n").trim().to_owned()
}

/// Étapes de la fiche. Comme dans Toque, un réglage sans texte est rattaché à l'étape précédente
/// qui décrit le geste ; tout réglage importé est marqué « à vérifier ».
fn steps(raw: &[ApiStep]) -> Vec<Step> {
    let mut sorted: Vec<&ApiStep> = raw.iter().collect();
    sorted.sort_by(|a, b| by_order(a.order, b.order));

    let mut out: Vec<Step> = Vec::new();
    for s in sorted {
        let description = plain_text(s.description.as_deref().unwrap_or_default());
        let name = s.name.as_deref().unwrap_or_default().trim();
        let Some(device) = device_setting(s.device_setting.as_ref()) else {
            let text = if description.is_empty() {
                name
            } else {
                &description
            };
            if !text.is_empty() {
                out.push(Step {
                    text: text.to_owned(),
                    ..Step::default()
                });
            }
            continue;
        };
        push_device_steps(&mut out, &device, &description, name);
    }
    out
}

/// Réglage de l'étape ; un objet vide ou absent n'en est pas un.
fn device_setting(value: Option<&serde_json::Value>) -> Option<DeviceSetting> {
    let object = value?.as_object().filter(|o| !o.is_empty())?;
    Some(serde_json::from_value(serde_json::Value::Object(object.clone())).unwrap_or_default())
}

fn push_device_steps(out: &mut Vec<Step>, device: &DeviceSetting, text: &str, name: &str) {
    let mode = device.mode.as_deref().unwrap_or_default().to_lowercase();
    let mut settings: Vec<DeviceStep> = device.settings.clone().unwrap_or_default();
    settings.sort_by(|a, b| by_order(a.order, b.order));
    if settings.is_empty() {
        settings.push(DeviceStep::default());
    }

    for (k, st) in settings.iter().enumerate() {
        let label = if k == 0 { text } else { "" };
        if mode == "scale" {
            let grams = st.weight.map_or(0, to_u32);
            if grams > 0 {
                let text = if label.is_empty() {
                    format!("Peser {grams} g")
                } else {
                    label.to_owned()
                };
                out.push(Step {
                    text,
                    weigh_grams: Some(grams),
                    ..Step::default()
                });
            } else if !label.is_empty() {
                out.push(Step {
                    text: label.to_owned(),
                    ..Step::default()
                });
            }
            continue;
        }
        let Some(machine) = machine(&mode, st, device.reverse.unwrap_or(false)) else {
            out.push(manual_step(&mode, label, name));
            continue;
        };
        match out.last_mut() {
            Some(prev) if label.is_empty() && can_take_setting(prev) => {
                prev.machine = Some(machine);
                prev.review = true;
            }
            _ => out.push(Step {
                text: label.to_owned(),
                machine: Some(machine),
                review: true,
                ..Step::default()
            }),
        }
    }
}

fn can_take_setting(step: &Step) -> bool {
    step.machine.is_none()
        && step.weigh_grams.is_none()
        && step.manual.is_none()
        && !step.text.is_empty()
}

/// Programme non pris en charge par Toque : étape à faire à la main.
fn manual_step(mode: &str, label: &str, name: &str) -> Step {
    let note = if mode == "food_processor" {
        let program = if name.is_empty() {
            "programme Smart"
        } else {
            name
        };
        format!("Trancheuse-râpe ({program}) : à lancer à la main sur le robot.")
    } else {
        format!("Programme « {mode} » non pris en charge : à faire à la main.")
    };
    let text = if label.is_empty() {
        note
    } else {
        format!("{label}\n{note}")
    };
    Step {
        text,
        manual: Some(mode.to_owned()),
        ..Step::default()
    }
}

/// Mode de l'API → réglage Toque, ou `None` si Toque ne sait pas l'exécuter.
fn machine(mode: &str, st: &DeviceStep, reverse: bool) -> Option<MachineSetting> {
    let seconds = st.time.map_or(0, to_u32);
    let setting = |program, speed, temperature, reverse| MachineSetting {
        program,
        seconds,
        speed,
        temperature,
        reverse,
    };
    match mode {
        "customized" => {
            let speed = st
                .speed_float
                .or(st.speed)
                .unwrap_or(0.0)
                .ceil()
                .clamp(0.0, MAX_SPEED);
            let temperature = st.temperature.unwrap_or(0.0);
            Some(setting(
                Program::Manuel,
                to_u8(speed),
                to_u16(temperature),
                reverse,
            ))
        }
        "turbo" => Some(setting(Program::Turbo, 10, 0, false)),
        "steaming" => Some(setting(Program::Vapeur, 0, STEAM_TEMP, false)),
        "roasting" => {
            let temperature = st
                .temperature
                .filter(|t| *t != 0.0)
                .unwrap_or(ROAST_DEFAULT_TEMP);
            Some(setting(Program::Rissoler, 1, to_u16(temperature), true))
        }
        m if m.starts_with("kneading") => Some(setting(Program::Petrir, KNEAD_SPEED, 0, false)),
        _ => None,
    }
}

// ---------- Conversions numériques bornées ----------

fn by_order(a: Option<f64>, b: Option<f64>) -> Ordering {
    a.unwrap_or(0.0).total_cmp(&b.unwrap_or(0.0))
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "valeur arrondie et bornée à la plage du type juste avant"
)]
fn to_u32(v: f64) -> u32 {
    if v.is_nan() {
        0
    } else {
        v.round().clamp(0.0, f64::from(u32::MAX)) as u32
    }
}

fn to_u16(v: f64) -> u16 {
    u16::try_from(to_u32(v)).unwrap_or(u16::MAX)
}

fn to_u8(v: f64) -> u8 {
    u8::try_from(to_u32(v)).unwrap_or(u8::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_strips_html_and_entities() {
        assert_eq!(
            plain_text("<p>Mettre&nbsp;l&#39;oignon</p><p>Mixer &amp; servir</p>"),
            "Mettre l’oignon\nMixer & servir"
        );
        assert_eq!(plain_text("a<br/>b<br>c"), "a\nb\nc");
        assert_eq!(plain_text(""), "");
    }

    #[test]
    fn parse_amount_handles_fractions_and_prefixes() {
        assert_eq!(parse_amount("1/2"), Some(0.5));
        assert_eq!(parse_amount("¾"), Some(0.75));
        assert_eq!(parse_amount("2,5"), Some(2.5));
        assert_eq!(parse_amount("2-3"), Some(2.0));
        assert_eq!(parse_amount("1/0"), None);
        assert_eq!(parse_amount("quelques"), None);
    }

    #[test]
    fn unknown_mode_becomes_manual_step() {
        let st = DeviceStep::default();
        assert!(machine("food_processor", &st, false).is_none());
        let step = manual_step("mystere", "Râper", "");
        assert_eq!(step.manual.as_deref(), Some("mystere"));
        assert!(step.text.starts_with("Râper\n"));
    }

    #[test]
    fn numeric_conversions_are_bounded() {
        assert_eq!(to_u32(-5.0), 0);
        assert_eq!(to_u32(f64::NAN), 0);
        assert_eq!(to_u8(300.0), u8::MAX);
        assert_eq!(to_u16(4.5), 5);
    }
}
