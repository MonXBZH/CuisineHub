//! Cartes d'ajout rapide.
//!
//! Chaque ajout manuel crée une carte (denrée + quantité) qu'on rappelle d'un appui. Toutes les
//! cartes sont gardées, une seule par denrée. Les boutons −/+ ne changent que la carte ; seul
//! « Ajouter » touche au stock (voir [`crate::Stock::add`]).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::ids::{CardId, ProductId};
use crate::quantity::{Qty, Unit};

/// Carte d'ajout rapide.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickCard {
    /// Identifiant, conservé quand la carte est remplacée.
    pub id: CardId,
    /// Denrée ajoutée.
    pub product: ProductId,
    /// Dernière quantité mémorisée.
    pub qty: Qty,
    /// Création (ou remplacement).
    pub created: DateTime<Utc>,
    /// Dernière utilisation : ordonne les cartes récentes.
    pub used: DateTime<Utc>,
}

/// Que faire si une carte existe déjà pour la denrée.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnDuplicate {
    /// Ne rien changer et signaler la carte existante.
    Report,
    /// Remplacer la carte existante (même identifiant).
    Replace,
}

/// Sens d'un bouton −/+.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StepDirection {
    /// Bouton +.
    Up,
    /// Bouton −.
    Down,
}

/// Une carte existe déjà pour cette denrée ; rien n'a changé.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("une carte existe déjà pour « {} »", existing.product)]
pub struct DuplicateCard {
    /// La carte existante.
    pub existing: QuickCard,
}

/// Pas des boutons −/+ : 500 g ou 500 ml, une pièce pour ce qui se compte.
#[must_use]
pub const fn card_step(unit: Unit) -> Qty {
    match unit {
        Unit::G | Unit::Ml => Qty::units(500),
        Unit::Pc => Qty::units(1),
    }
}

/// Ensemble des cartes, dans l'ordre de création.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct QuickCards(Vec<QuickCard>);

impl FromIterator<QuickCard> for QuickCards {
    /// Charge des cartes enregistrées ; s'il y en a plusieurs pour une denrée, la dernière gagne.
    fn from_iter<I: IntoIterator<Item = QuickCard>>(iter: I) -> Self {
        let mut cards: Vec<QuickCard> = Vec::new();
        for card in iter {
            cards.retain(|c| c.product != card.product);
            cards.push(card);
        }
        Self(cards)
    }
}

impl QuickCards {
    /// Nombre de cartes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Vrai s'il n'y a aucune carte.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Cartes dans l'ordre de création.
    pub fn iter(&self) -> impl Iterator<Item = &QuickCard> {
        self.0.iter()
    }

    /// Carte d'une denrée.
    #[must_use]
    pub fn find_by_product(&self, product: &ProductId) -> Option<&QuickCard> {
        self.0.iter().find(|c| &c.product == product)
    }

    /// Enregistre une carte pour `product`. Si une carte existe déjà pour cette denrée :
    /// [`OnDuplicate::Report`] ne change rien et la renvoie en erreur ;
    /// [`OnDuplicate::Replace`] la remplace en gardant son identifiant.
    ///
    /// # Errors
    /// [`DuplicateCard`] si une carte existe et que `on_duplicate` vaut `Report`.
    pub fn save(
        &mut self,
        product: &ProductId,
        qty: Qty,
        now: DateTime<Utc>,
        on_duplicate: OnDuplicate,
    ) -> Result<CardId, DuplicateCard> {
        let existing = self.0.iter().position(|c| &c.product == product);
        let id = match (existing, on_duplicate) {
            (Some(i), OnDuplicate::Report) => {
                return Err(DuplicateCard {
                    existing: self.0[i].clone(),
                });
            }
            (Some(i), OnDuplicate::Replace) => self.0.remove(i).id,
            (None, _) => CardId::new(format!("{product}-{}", now.timestamp_millis())),
        };
        self.0.push(QuickCard {
            id: id.clone(),
            product: product.clone(),
            qty,
            created: now,
            used: now,
        });
        Ok(id)
    }

    /// Note l'utilisation d'une carte. Renvoie `false` si elle n'existe pas.
    pub fn mark_used(&mut self, id: &CardId, now: DateTime<Utc>) -> bool {
        self.find_mut(id).map(|c| c.used = now).is_some()
    }

    /// Change la quantité d'une carte d'un pas, aligné sur le pas et jamais en dessous d'un pas
    /// (une carte à zéro n'ajouterait rien). Renvoie `false` si la carte n'existe pas.
    pub fn step(&mut self, id: &CardId, direction: StepDirection, unit: Unit) -> bool {
        let step = card_step(unit).hundredths();
        self.find_mut(id)
            .map(|c| {
                let q = c.qty.hundredths();
                let next = match direction {
                    StepDirection::Up => (q / step + 1).saturating_mul(step),
                    StepDirection::Down => {
                        q.div_ceil(step).saturating_mul(step).saturating_sub(step)
                    }
                };
                c.qty = Qty::from_hundredths(next.max(step));
            })
            .is_some()
    }

    /// Cartes de la plus récemment utilisée à la plus ancienne (`limit` premières si donné).
    #[must_use]
    pub fn recent(&self, limit: Option<usize>) -> Vec<&QuickCard> {
        let mut cards: Vec<&QuickCard> = self.0.iter().collect();
        cards.sort_by_key(|c| std::cmp::Reverse(c.used));
        cards.truncate(limit.unwrap_or(usize::MAX));
        cards
    }

    fn find_mut(&mut self, id: &CardId) -> Option<&mut QuickCard> {
        self.0.iter_mut().find(|c| &c.id == id)
    }
}
