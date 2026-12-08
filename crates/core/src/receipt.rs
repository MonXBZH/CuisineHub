//! Tickets de caisse : lecture des libellés, rapprochement avec le catalogue, import idempotent.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use chrono::NaiveDate;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::catalog::Catalog;
use crate::ids::{ProductId, TicketId};
use crate::quantity::{Qty, Unit};
use crate::stock::Stock;
use crate::text::{normalize, prefix_match, significant_words};

/// Quantité dans un libellé : « 2.5KG », « 6X1L », « 20CL », « 1.1K ».
// shortcut: `K` seul = KG amputé par la coupe des libellés Leclerc à 30 caractères ;
// à revoir si un libellé fait suivre un nombre d'un K qui ne désigne pas des kilos.
static QTY_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?-u)(?:(\d+)\s*X\s*)?(\d+(?:\.\d+)?)\s*(KG|K|G|CL|ML|L)\b").expect("regex valide")
});

/// Nombre de pièces : « X12 ».
static COUNT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?-u)\bX\s*(\d+)\b").expect("regex valide"));

/// Confiance d'une correspondance exacte (alias ou correction mémorisée).
const EXACT_CONFIDENCE: f32 = 1.0;
/// Confiance d'une devinette : base + bonus par mot commun, plafonnée sous le seuil de relecture.
const GUESS_BASE: f32 = 0.35;
const GUESS_PER_WORD: f32 = 0.2;
const GUESS_MAX: f32 = 0.75;

/// Ticket de caisse.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ticket {
    /// Identifiant unique du ticket.
    pub id: TicketId,
    /// Lignes d'articles.
    pub lines: Vec<TicketLine>,
}

/// Ligne d'un ticket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketLine {
    /// Libellé abrégé du magasin (« PDT CONSO 2.5KG »).
    pub raw: String,
    /// Nombre d'articles.
    #[serde(default = "one")]
    pub count: u32,
    /// Prix de la ligne, en centimes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_cents: Option<u32>,
    /// Code-barres, s'il figure sur le ticket.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ean: Option<String>,
}

const fn one() -> u32 {
    1
}

/// Table des libellés connus : libellé normalisé sans quantité → produit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Aliases(BTreeMap<String, ProductId>);

impl FromIterator<(String, ProductId)> for Aliases {
    /// Les clés sont normalisées au chargement.
    fn from_iter<I: IntoIterator<Item = (String, ProductId)>>(iter: I) -> Self {
        Self(iter.into_iter().map(|(k, p)| (normalize(&k), p)).collect())
    }
}

impl Aliases {
    /// Produit associé à une clé normalisée.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&ProductId> {
        self.0.get(key)
    }

    /// Correspondances, dans l'ordre des clés.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &ProductId)> {
        self.0.iter().map(|(k, p)| (k.as_str(), p))
    }

    /// Mémorise une correction de relecture (la clé est normalisée).
    pub fn insert(&mut self, key: &str, product: ProductId) {
        self.0.insert(normalize(key), product);
    }
}

/// Quantité lue dans un libellé, convertie dans l'unité de base `unit` ;
/// `None` si absente ou incompatible (des kg pour un liquide).
#[must_use]
pub fn qty_from_label(raw: &str, unit: Unit) -> Option<Qty> {
    let text = raw.to_uppercase().replace(',', ".");
    if let Some(c) = QTY_RE.captures(&text) {
        let count: f64 = match c.get(1) {
            Some(m) => m.as_str().parse().ok()?,
            None => 1.0,
        };
        let value: f64 = c[2].parse().ok()?;
        let (factor, is_mass) = match &c[3] {
            "KG" | "K" => (1000.0, true),
            "G" => (1.0, true),
            "L" => (1000.0, false),
            "CL" => (10.0, false),
            _ => (1.0, false), // ML
        };
        if (unit == Unit::G && is_mass) || (unit == Unit::Ml && !is_mass) {
            return Qty::from_f64(count * value * factor).filter(|q| !q.is_zero());
        }
    }
    if unit == Unit::Pc {
        let count: u64 = COUNT_RE.captures(&text)?[1].parse().ok()?;
        return (count > 0).then(|| Qty::units(count));
    }
    None
}

/// Résultat du rapprochement d'un libellé.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LabelMatch {
    /// Produit retenu, s'il y en a un.
    pub product: Option<ProductId>,
    /// 1 = correspondance exacte ; en dessous, devinette à faire relire.
    pub confidence: f32,
    /// Libellé normalisé sans quantité (clé de la table d'alias).
    pub key: String,
}

/// Libellé abrégé → produit : correspondance exacte dans la table d'alias, sinon le produit qui
/// partage le plus de mots (préfixes) avec le libellé.
// shortcut: recouvrement de mots seulement ; le vrai pipeline ajoutera un repli plus fin.
#[must_use]
pub fn match_label(raw: &str, catalog: &Catalog, aliases: &Aliases) -> LabelMatch {
    let key = label_key(raw);
    if let Some(product) = aliases.get(&key) {
        return LabelMatch {
            product: Some(product.clone()),
            confidence: EXACT_CONFIDENCE,
            key,
        };
    }
    let words: Vec<&str> = significant_words(&key).collect();
    let mut best: Option<(&ProductId, usize)> = None;
    for (id, product) in catalog.iter() {
        let vocab = product.vocabulary();
        let score = words
            .iter()
            .filter(|w| vocab.iter().any(|v| prefix_match(w, v)))
            .count();
        if score > best.map_or(0, |(_, s)| s) {
            best = Some((id, score));
        }
    }
    match best {
        Some((id, score)) => LabelMatch {
            product: Some(id.clone()),
            confidence: guess_confidence(score),
            key,
        },
        None => LabelMatch {
            product: None,
            confidence: 0.0,
            key,
        },
    }
}

fn label_key(raw: &str) -> String {
    let text = raw.to_uppercase().replace(',', ".");
    let without_qty = QTY_RE.replace_all(&text, " ");
    normalize(&COUNT_RE.replace_all(&without_qty, " "))
}

fn guess_confidence(score: usize) -> f32 {
    let score = f32::from(u16::try_from(score).unwrap_or(u16::MAX));
    (GUESS_BASE + GUESS_PER_WORD * score).min(GUESS_MAX)
}

/// Ligne de ticket prête à relire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewLine {
    /// Position dans le ticket.
    pub index: usize,
    /// Libellé d'origine.
    pub raw: String,
    /// Nombre d'articles.
    pub count: u32,
    /// Prix de la ligne, en centimes.
    pub price_cents: Option<u32>,
    /// Code-barres.
    pub ean: Option<String>,
    /// Produit proposé.
    pub product: Option<ProductId>,
    /// Confiance de la proposition.
    pub confidence: f32,
    /// Clé de la table d'alias.
    pub key: String,
    /// Quantité à ajouter au stock (tous articles confondus).
    pub qty: Qty,
}

impl ReviewLine {
    /// Ligne acceptée telle que proposée.
    #[must_use]
    pub fn to_reviewed(&self) -> ReviewedLine {
        ReviewedLine {
            product: self.product.clone(),
            qty: self.qty,
            skip: false,
        }
    }
}

/// Lignes d'un ticket avec produit et quantité proposés. Sans quantité lisible dans le libellé,
/// on compte un conditionnement par article.
#[must_use]
pub fn parse_ticket(ticket: &Ticket, catalog: &Catalog, aliases: &Aliases) -> Vec<ReviewLine> {
    ticket
        .lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let m = match_label(&line.raw, catalog, aliases);
            let each = m
                .product
                .as_ref()
                .and_then(|p| catalog.get(p))
                .map_or(Qty::ZERO, |p| {
                    qty_from_label(&line.raw, p.unit)
                        .or_else(|| (!p.pack.is_zero()).then_some(p.pack))
                        .unwrap_or(Qty::units(1))
                });
            ReviewLine {
                index,
                raw: line.raw.clone(),
                count: line.count.max(1),
                price_cents: line.price_cents,
                ean: line.ean.clone(),
                product: m.product,
                confidence: m.confidence,
                key: m.key,
                qty: each.times(line.count.max(1)),
            }
        })
        .collect()
}

/// Ligne validée à la relecture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewedLine {
    /// Produit retenu (`None` = article hors stock, ignoré).
    pub product: Option<ProductId>,
    /// Quantité à ajouter.
    pub qty: Qty,
    /// Ligne écartée à la relecture.
    #[serde(default)]
    pub skip: bool,
}

/// Tickets déjà importés, avec leur jour d'import.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ImportedTickets(BTreeMap<TicketId, NaiveDate>);

impl FromIterator<(TicketId, NaiveDate)> for ImportedTickets {
    fn from_iter<I: IntoIterator<Item = (TicketId, NaiveDate)>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

impl ImportedTickets {
    /// Vrai si le ticket a déjà été importé.
    #[must_use]
    pub fn contains(&self, id: &TicketId) -> bool {
        self.0.contains_key(id)
    }

    /// Tickets importés et jour d'import.
    pub fn iter(&self) -> impl Iterator<Item = (&TicketId, &NaiveDate)> {
        self.0.iter()
    }
}

/// Résultat d'un import de ticket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ImportOutcome {
    /// Ticket rangé dans le stock.
    Imported {
        /// Nombre de lignes ajoutées.
        added: usize,
    },
    /// Ticket déjà importé : rien n'a changé.
    AlreadyImported,
}

/// Range un ticket relu dans le stock. Idempotent : un ticket déjà importé ne change rien.
///
/// `today` est la date **locale** du foyer (pas UTC), sinon les péremptions décalent d'un jour.
/// Côté serveur, l'idempotence doit aussi reposer sur une contrainte d'unicité de l'identifiant
/// du ticket, dans la même transaction que la mise à jour du stock.
pub fn import_ticket(
    stock: &mut Stock,
    imported: &mut ImportedTickets,
    catalog: &Catalog,
    ticket: &TicketId,
    lines: &[ReviewedLine],
    today: NaiveDate,
) -> ImportOutcome {
    if imported.contains(ticket) {
        return ImportOutcome::AlreadyImported;
    }
    let mut added = 0;
    for line in lines.iter().filter(|l| !l.skip && !l.qty.is_zero()) {
        if let Some(product) = &line.product {
            stock.add(catalog, product, line.qty, today);
            added += 1;
        }
    }
    imported.0.insert(ticket.clone(), today);
    ImportOutcome::Imported { added }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_key_strips_quantities() {
        assert_eq!(label_key("LAIT 1/2 ECR UHT 6X1L"), "LAIT 1 2 ECR UHT");
        assert_eq!(label_key("OEUFS PA X12"), "OEUFS PA");
        assert_eq!(label_key("PDT CONSO 2,5KG"), "PDT CONSO");
    }

    #[test]
    fn comma_decimal_is_accepted() {
        assert_eq!(qty_from_label("PDT 2,5KG", Unit::G), Some(Qty::units(2500)));
    }

    #[test]
    fn truncated_kilo_is_read_but_needs_a_word_boundary() {
        // Les libellés Leclerc sont coupés à 30 caractères : « 1.1KG » y finit en « 1.1K ».
        assert_eq!(
            qty_from_label("NO GRAIN STER. BOEUF,ULTI,1.1K", Unit::G),
            Some(Qty::units(1100))
        );
        assert_eq!(qty_from_label("RIZ 2K", Unit::G), Some(Qty::units(2000)));
        assert_eq!(
            qty_from_label("RIZ 2K500", Unit::G),
            None,
            "pas de frontière"
        );
        // Les autres unités tronquées restent non lues, donc sans quantité devinée.
        assert_eq!(qty_from_label("SSD DENT TA 75M", Unit::Ml), None);
    }

    #[test]
    fn pieces_without_count_give_nothing() {
        assert_eq!(qty_from_label("POIREAUX BTE", Unit::Pc), None);
    }

    #[test]
    fn guess_confidence_is_capped_below_review_threshold() {
        assert!((guess_confidence(1) - 0.55).abs() < 1e-6);
        assert!((guess_confidence(5) - GUESS_MAX).abs() < 1e-6);
    }
}
