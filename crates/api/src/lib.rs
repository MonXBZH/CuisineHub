//! Types JSON des requêtes et réponses de l'API `/api/…`, partagés par le serveur
//! (`cuisinehub-server`) et l'écran (`cuisine-web`) : un changement d'API casse la compilation
//! des deux côtés. Serde seulement, aucune logique.
//!
//! Les quantités circulent en texte : saisies telles quelles (« 1,5 kg »), lues par le serveur
//! dans l'unité du produit ; renvoyées déjà formatées (`Qty::display`).

use chrono::NaiveDate;
pub use cuisine_core::{Availability, CardId, ProductId, Qty, RecipeId, StepDirection, Unit};
use serde::{Deserialize, Deserializer, Serialize};

/// Partie de l'état qui a changé, annoncée par l'événement SSE `changed` de `GET /api/events`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Topic {
    /// Stock.
    Stock,
    /// Produits.
    Products,
    /// Cartes rapides.
    Cards,
    /// Recettes.
    Recipes,
    /// Courses.
    Shopping,
}

impl Topic {
    /// Toutes les parties : ce que relit un abonné qui a perdu des événements.
    pub const ALL: [Self; 5] = [
        Self::Stock,
        Self::Products,
        Self::Cards,
        Self::Recipes,
        Self::Shopping,
    ];

    /// Donnée de l'événement SSE (`stock`, `products`…).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stock => "stock",
            Self::Products => "products",
            Self::Cards => "cards",
            Self::Recipes => "recipes",
            Self::Shopping => "shopping",
        }
    }
}

/// Corps de toute réponse d'erreur.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorBody {
    /// Message en français, à montrer tel quel.
    pub error: String,
    /// Produit qui porte déjà ce nom (409 à la création ou au renommage).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub existing: Option<ProductId>,
    /// Carte qui existe déjà pour ce produit (409 sur `POST /api/stock/add` en `report`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<CardView>,
}

/// Produit du catalogue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProductView {
    /// Identifiant.
    pub id: ProductId,
    /// Nom affiché.
    pub name: String,
    /// Unité de base.
    pub unit: Unit,
    /// Rayon.
    pub aisle: String,
    /// Conditionnement, formaté.
    pub pack: String,
    /// Conditionnement exact dans l'unité de base, pour les calculs de l'écran (le texte
    /// formaté est arrondi : 1 250 g s'affiche « 1,3 kg »).
    pub pack_qty: Qty,
    /// Pas des −/+, formaté.
    pub step: String,
    /// Conservation en jours.
    pub shelf_days: Option<u32>,
    /// Poids moyen d'une pièce, formaté.
    pub each: Option<String>,
    /// Quantité à garder en stock, formatée.
    pub minimum: Option<String>,
}

/// `POST /api/products`. Quantités en texte ; absentes : défauts de l'unité.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewProduct {
    /// Nom (1 à 80 caractères).
    pub name: String,
    /// Unité de base, fixée pour toujours.
    pub unit: Unit,
    /// Rayon, un des `cuisine_core::AISLES`.
    pub aisle: String,
    /// Conditionnement (« 1 kg »).
    #[serde(default)]
    pub pack: Option<String>,
    /// Pas des −/+.
    #[serde(default)]
    pub step: Option<String>,
    /// Conservation en jours.
    #[serde(default)]
    pub shelf_days: Option<u32>,
    /// Poids moyen d'une pièce, en grammes (« 120 g »).
    #[serde(default)]
    pub each: Option<String>,
    /// Quantité à garder en stock.
    #[serde(default)]
    pub minimum: Option<String>,
}

/// `PATCH /api/products/{id}` : champ absent = inchangé ; `null` = retiré (champs facultatifs).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProductPatch {
    /// Nouveau nom.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Nouveau rayon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aisle: Option<String>,
    /// Nouveau conditionnement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<String>,
    /// Nouveau pas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    /// Conservation en jours.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub shelf_days: Option<Option<u32>>,
    /// Poids moyen d'une pièce, en grammes.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub each: Option<Option<String>>,
    /// Quantité à garder en stock.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub minimum: Option<Option<String>>,
}

/// Champ présent (même `null`) : `Some(valeur)` ; l'absence donne `None` par `default`.
#[allow(
    clippy::option_option,
    reason = "absent, `null` et valeur sont trois cas voulus"
)]
fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::deserialize(deserializer).map(Some)
}

/// `GET /api/stock` : tous les produits, par rayon dans l'ordre du magasin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StockView {
    /// Rayons non vides.
    pub aisles: Vec<AisleView>,
}

/// Un rayon du stock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AisleView {
    /// Nom du rayon.
    pub aisle: String,
    /// Produits du rayon, par nom.
    pub items: Vec<StockItem>,
}

/// Ligne du stock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StockItem {
    /// Produit.
    pub product: ProductId,
    /// Nom affiché.
    pub name: String,
    /// Unité de base.
    pub unit: Unit,
    /// Quantité formatée (« 1,5 kg »).
    pub qty_text: String,
    /// Péremption la plus proche, si connue.
    pub expires: Option<NaiveDate>,
    /// Minimum formaté, s'il existe.
    pub minimum_text: Option<String>,
    /// Vrai si un minimum existe et n'est pas atteint.
    pub below_minimum: bool,
    /// Vrai si la quantité est nulle.
    pub depleted: bool,
}

/// Que faire si une carte rapide existe déjà pour le produit ajouté.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OnDuplicateCard {
    /// Ne rien faire et renvoyer la carte existante (409).
    Report,
    /// Remplacer la carte, puis ajouter au stock.
    Replace,
}

/// `POST /api/stock/add`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddStock {
    /// Produit.
    pub product: ProductId,
    /// Quantité saisie (« 2 kg »).
    pub amount: String,
    /// Conduite si une carte existe déjà.
    pub on_duplicate_card: OnDuplicateCard,
}

/// `POST /api/stock/{product}/step` et `POST /api/cards/{id}/step`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepRequest {
    /// `up` ou `down`.
    pub direction: StepDirection,
}

/// `PUT /api/stock/{product}` : nouvelle quantité (« 0 » pour épuisé).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetStock {
    /// Quantité saisie.
    pub amount: String,
}

/// `PUT /api/stock/{product}/expiry`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetExpiry {
    /// Péremption, ou `null` pour l'effacer.
    pub date: Option<NaiveDate>,
}

/// Carte rapide.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardView {
    /// Identifiant.
    pub id: CardId,
    /// Produit.
    pub product: ProductId,
    /// Nom du produit.
    pub name: String,
    /// Unité du produit.
    pub unit: Unit,
    /// Quantité de la carte, formatée.
    pub qty_text: String,
}

/// `POST /api/recipes` et `PUT /api/recipes/{id}` : recette saisie à la main.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeInput {
    /// Titre (1 à 80 caractères).
    pub title: String,
    /// Nombre de parts de référence des quantités (1 à 100).
    pub servings: u32,
    /// Durée indicative en minutes (0 à 1 440).
    pub minutes: u32,
    /// Ingrédients, dans l'ordre (50 au plus).
    pub ingredients: Vec<IngredientInput>,
    /// Étapes, dans l'ordre (50 au plus, 2 000 caractères chacune).
    pub steps: Vec<String>,
}

/// Ingrédient saisi : suivi (`product` + `amount`, lu dans l'unité du produit) ou non suivi
/// (`label` seul).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IngredientInput {
    /// Libellé (« 1 pincée de sel »).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Produit suivi en stock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product: Option<ProductId>,
    /// Quantité pour les parts de la recette (« 600 g »).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<String>,
}

/// `GET /api/recipes[?q=…]` : les recettes qui répondent, et combien elles sont. Un catalogue
/// importé compte des milliers de fiches : seules les premières sont renvoyées, `total` dit s'il
/// faut affiner la recherche.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipesView {
    /// Recettes renvoyées, par titre.
    pub items: Vec<RecipeSummary>,
    /// Recettes qui répondent à la recherche, `items` comprises.
    pub total: usize,
}

/// Ligne de `GET /api/recipes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipeSummary {
    /// Identifiant.
    pub id: RecipeId,
    /// Titre.
    pub title: String,
    /// Parts de la recette.
    pub servings: u32,
    /// Disponibilité pour ces parts.
    pub availability: Availability,
}

/// `GET /api/recipes/{id}?servings=N` : recette recalculée pour N parts (sans rien enregistrer).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipeView {
    /// Identifiant.
    pub id: RecipeId,
    /// Titre.
    pub title: String,
    /// Parts demandées (celles de la recette par défaut).
    pub servings: u32,
    /// Durée indicative en minutes.
    pub minutes: u32,
    /// Ingrédients, quantités recalculées pour `servings`.
    pub ingredients: Vec<IngredientView>,
    /// Étapes.
    pub steps: Vec<StepView>,
    /// Disponibilité pour `servings` parts.
    pub availability: Availability,
    /// Source de la fiche, pour une recette venue d'ailleurs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceView>,
    /// Vrai si la recette se modifie ici (une recette importée, non : la synchro l'écraserait).
    pub editable: bool,
}

/// Étape affichée. La pesée et les programmes que le hub ne sait pas envoyer sont déjà dits
/// dans `text` par la conversion : rien ne les répète ici.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepView {
    /// Consigne ; vide pour un second réglage de l'étape précédente.
    pub text: String,
    /// Réglage du robot en une ligne (« Manuel — 2 min 30, vitesse 4, 90 °C »).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
    /// Réglage importé d'une fiche, à vérifier avant de le lancer sur le robot.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub review: bool,
    /// Ce qui sort des règles connues du robot, en français.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Source d'une recette venue d'ailleurs ; elle s'affiche sur la fiche.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceView {
    /// Mention à afficher (« Recette officielle Monsieur Cuisine (Lidl) »).
    pub note: String,
    /// Adresse de la fiche d'origine, si elle est connue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// `GET /api/lidl/sync` : où en est la synchro des recettes officielles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncView {
    /// Une synchro tourne.
    pub running: bool,
    /// Étape : `never`, `listing`, `fetching` ou `done`.
    pub stage: String,
    /// Fiches annoncées par le site.
    pub listed: usize,
    /// Fiches à télécharger.
    pub todo: usize,
    /// Fiches déjà traitées.
    pub done: usize,
    /// Fiches enregistrées.
    pub imported: usize,
    /// Fiches abandonnées.
    pub failed: usize,
    /// Recettes retirées, disparues du site.
    pub removed: usize,
    /// Pourquoi la dernière synchro s'est arrêtée, le cas échéant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Ingrédient affiché. Les quantités ne concernent que les ingrédients suivis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IngredientView {
    /// Libellé, ou nom du produit s'il n'y en a pas.
    pub text: String,
    /// Produit suivi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product: Option<ProductId>,
    /// Quantité nécessaire, formatée.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qty_text: Option<String>,
    /// Quantité en stock, formatée.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub have_text: Option<String>,
    /// Ce qui manque, formaté ; absent si le stock suffit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_text: Option<String>,
}

/// `POST /api/recipes/{id}/cook`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CookRequest {
    /// Parts cuisinées (1 à 100).
    pub servings: u32,
}

/// Réponse de la cuisson : `POST /api/cook/{undo}/undo` l'annule pendant `seconds` secondes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cooked {
    /// Identifiant de la cuisson, pour l'annuler.
    pub undo: i64,
    /// Délai d'annulation accepté par le serveur.
    pub seconds: u32,
}

/// `POST /api/recipes/{id}/shopping` : ajoute les besoins de la recette pour `servings` parts
/// (deux ajouts = deux lots, qui se cumulent).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeShopping {
    /// Parts voulues (1 à 100).
    pub servings: u32,
}

/// Réponse de `POST /api/recipes/{id}/shopping`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipeAdded {
    /// Lignes ajoutées (une par produit suivi) ; 0 : rien à ajouter.
    pub added: u32,
}

/// `GET /api/shopping` : liste calculée par le serveur.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShoppingView {
    /// Produits à acheter, par rayon puis par nom.
    pub to_buy: Vec<ToBuy>,
    /// Lignes de recettes en attente que le stock couvre déjà (« Lait — Gratin, 6 parts ») :
    /// rien à acheter, mais on peut les retirer.
    pub covered: Vec<DetailLine>,
    /// Articles libres en attente (sans stock), du plus ancien au plus récent.
    pub free: Vec<FreeItem>,
    /// Achats des 7 derniers jours, du plus récent au plus ancien.
    pub bought: Vec<Bought>,
}

/// Une ligne produit : `max(0, recettes + minimum − stock) + ajouts à la main`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToBuy {
    /// Produit.
    pub product: ProductId,
    /// Nom affiché.
    pub name: String,
    /// Ce qui manque, formaté.
    pub qty_text: String,
    /// Conditionnements à prendre.
    pub packs: u64,
    /// Quantité achetée par défaut (`packs` × conditionnement), formatée.
    pub buy_text: String,
    /// D'où vient la quantité (recettes, minimum, stock, ajouts à la main).
    pub detail: Vec<DetailLine>,
}

/// Une ligne du détail (« Gratin dauphinois, 6 parts — 1 L », « Déjà en stock — −1 L »).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetailLine {
    /// Libellé.
    pub label: String,
    /// Quantité formatée, signée pour le stock déduit.
    pub qty_text: String,
    /// Ligne de courses en attente, pour `DELETE /api/shopping/items/{id}` (recettes et ajouts
    /// à la main seulement).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<i64>,
    /// Produit d'une ligne couverte par le stock, pour son + (`POST
    /// /api/shopping/products/{id}/step`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product: Option<ProductId>,
}

/// Article libre en attente (« éponges »).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreeItem {
    /// Ligne, pour la cocher ou la supprimer.
    pub id: i64,
    /// Libellé.
    pub label: String,
}

/// Un achat de la section « Acheté ».
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bought {
    /// Achat, pour `POST /api/shopping/purchases/{id}/uncheck`.
    pub purchase: i64,
    /// Nom du produit ou libellé de l'article libre.
    pub name: String,
    /// Quantité ajoutée au stock, formatée ; absente pour un article libre.
    pub qty_text: Option<String>,
}

/// `POST /api/shopping/items` : produit et quantité (`product` + `amount`), ou article libre
/// (`label` seul).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewShoppingItem {
    /// Produit suivi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product: Option<ProductId>,
    /// Quantité, dans l'unité du produit (« 1 L »).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<String>,
    /// Libellé libre (1 à 80 caractères).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// `POST /api/shopping/products/{product}/check`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckProduct {
    /// Quantité réellement achetée ; absente : `buy_text`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amount: Option<String>,
}

/// `POST /api/scan` : un code lu par la caméra (ou saisi).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScanRequest {
    /// Code lu ; le serveur le normalise (EAN-13, EAN-8, UPC-A, UPC-E).
    pub code: String,
}

/// `POST /api/scan/link` : rattache le code à un produit, puis ajoute un paquet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScanLink {
    /// Code lu.
    pub code: String,
    /// Produit auquel le rattacher.
    pub product: ProductId,
}

/// Résultat d'un scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Scanned {
    /// Un paquet a été ajouté.
    Added(ScanAdded),
    /// Code inconnu du foyer : fiche à valider.
    Unknown(ScanUnknown),
}

/// Un paquet ajouté ; `POST /api/scan/{undo}/undo` l'annule pendant `seconds` secondes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanAdded {
    /// Identifiant du scan, pour l'annuler.
    pub undo: i64,
    /// Délai d'annulation accepté par le serveur.
    pub seconds: u32,
    /// Produit réapprovisionné.
    pub product: ProductId,
    /// Nom du produit.
    pub name: String,
    /// Quantité réellement ajoutée, formatée.
    pub added: String,
}

/// Code inconnu du foyer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanUnknown {
    /// Code normalisé.
    pub code: String,
    /// Ce qu'Open Food Facts a répondu.
    pub lookup: LookupOutcome,
    /// Pré-remplissage, seulement si le code est connu d'Open Food Facts.
    pub suggestion: Option<ScanSuggestion>,
}

/// Réponse d'Open Food Facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LookupOutcome {
    /// Code connu.
    Found,
    /// Code inconnu du site.
    NotFound,
    /// Pas de réponse (désactivé, plafond, panne).
    Unavailable,
}

/// Fiche produit pré-remplie.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanSuggestion {
    /// Nom proposé.
    pub name: String,
    /// Marques.
    pub brands: Option<String>,
    /// Unité lue dans la contenance.
    pub unit: Option<Unit>,
    /// Conditionnement, relu tel quel par `POST /api/products`.
    pub pack: Option<String>,
    /// Rayon proposé.
    pub aisle: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_distinguishes_absent_from_null() {
        let patch: ProductPatch =
            serde_json::from_str(r#"{"minimum":null,"each":"120 g"}"#).expect("json");
        assert_eq!(patch.minimum, Some(None));
        assert_eq!(patch.each, Some(Some("120 g".to_owned())));
        assert_eq!(patch.shelf_days, None);
        assert_eq!(patch.name, None);
        let back = serde_json::to_value(&patch).expect("json");
        assert_eq!(back, serde_json::json!({"minimum": null, "each": "120 g"}));
    }

    #[test]
    fn all_topics_are_listed_once() {
        let names: std::collections::BTreeSet<_> = Topic::ALL.iter().map(|t| t.as_str()).collect();
        assert_eq!(names.len(), 5);
        assert!(names.contains("shopping") && names.contains("products"));
    }

    #[test]
    fn enums_use_lowercase_words() {
        assert_eq!(
            serde_json::to_value(Topic::Shopping).expect("json"),
            "shopping"
        );
        let add: AddStock = serde_json::from_str(
            r#"{"product":"p-1","amount":"2 kg","on_duplicate_card":"replace"}"#,
        )
        .expect("json");
        assert_eq!(add.on_duplicate_card, OnDuplicateCard::Replace);
        let step: StepRequest = serde_json::from_str(r#"{"direction":"down"}"#).expect("json");
        assert_eq!(step.direction, StepDirection::Down);
    }
}
