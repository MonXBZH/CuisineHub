//! Données de l'écran, gardées par l'écran entier : chaque partie relue en entier sur le
//! serveur (avec son numéro de lecture), la recette ouverte et le toast de cuisson. Un onglet
//! peut être quitté et rouvert sans rien perdre.

use std::future::Future;

use cuisine_api::{
    CardView, ProductView, RecipeId, RecipeView, RecipesView, ShoppingView, StockView, Topic,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::de::DeserializeOwned;

use crate::api::{self, Failure, Feedback};
use crate::recipes::Countdown;

/// Où en est la lecture d'une partie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Status {
    /// Jamais lue, lecture en cours.
    Loading,
    /// Jamais lue : sa dernière lecture a échoué. Relue quand le serveur répond de nouveau.
    Unread,
    /// Lue au moins une fois.
    Loaded,
}

/// État d'une partie : `loaded` (une valeur est là), `failed` (sa dernière lecture a échoué).
fn status(loaded: bool, failed: bool) -> Status {
    match (loaded, failed) {
        (true, _) => Status::Loaded,
        (false, true) => Status::Unread,
        (false, false) => Status::Loading,
    }
}

/// Vrai quand le bandeau « serveur absent » vient de disparaître (le serveur répond de nouveau).
fn banner_cleared(was: Option<bool>, now: bool) -> bool {
    was == Some(true) && !now
}

/// Une partie relue en entier sur le serveur.
pub(crate) struct Part<T: Send + Sync + 'static> {
    pub(crate) value: RwSignal<Option<T>>,
    /// Lecture en cours et issue de la précédente (un seul signal : `Data` reste petit).
    reads: RwSignal<Reads>,
}

/// Lectures d'une partie.
#[derive(Debug, Clone, Copy, Default)]
struct Reads {
    /// Numéro de la dernière lecture partie : une réponse plus ancienne arrivée après est
    /// ignorée. Changé sans prévenir personne (seul `failed` s'affiche).
    sequence: u32,
    /// Vrai si la dernière lecture a échoué.
    failed: bool,
}

impl<T: Send + Sync + 'static> Clone for Part<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: Send + Sync + 'static> Copy for Part<T> {}

impl<T: DeserializeOwned + Send + Sync + 'static> Part<T> {
    fn new() -> Self {
        Self {
            value: RwSignal::new(None),
            reads: RwSignal::new(Reads::default()),
        }
    }

    /// Où en est la lecture (suivi réactif).
    pub(crate) fn status(self) -> Status {
        status(
            self.value.with(Option::is_some),
            self.reads.with(|r| r.failed),
        )
    }

    pub(crate) fn fetch(self, path: &str, feedback: Feedback) {
        self.fetch_or(path, feedback, move |failure| feedback.show(failure));
    }

    /// Comme [`Part::fetch`], mais un refus (4xx) va à `refused` au lieu du message.
    pub(crate) fn fetch_or(
        self,
        path: &str,
        feedback: Feedback,
        refused: impl FnOnce(Failure) + 'static,
    ) {
        self.reads
            .update_untracked(|r| r.sequence = r.sequence.wrapping_add(1));
        let ticket = self.reads.with_untracked(|r| r.sequence);
        let path = path.to_owned();
        spawn_local(async move {
            let result = api::get::<T>(&path).await;
            if self.reads.with_untracked(|r| r.sequence) != ticket {
                return;
            }
            let failed = result.is_err();
            if self.reads.with_untracked(|r| r.failed) != failed {
                self.reads.update(|r| r.failed = failed);
            }
            match result {
                Err(failure @ Failure::Refused(_)) => refused(failure),
                result => {
                    if let Some(value) = feedback.check(result) {
                        self.value.set(Some(value));
                    }
                }
            }
        });
    }
}

/// Données des onglets.
#[derive(Clone, Copy)]
pub struct Data {
    pub(crate) stock: Part<StockView>,
    /// Toutes les cartes, de la plus récente à la plus ancienne.
    pub(crate) cards: Part<Vec<CardView>>,
    pub(crate) products: Part<Vec<ProductView>>,
    /// Recettes trouvées par `search`, par titre, et combien répondent en tout.
    pub(crate) recipes: Part<RecipesView>,
    /// Recherche en cours dans les recettes (vide : tout le catalogue). Elle est gardée ici pour
    /// qu'une relecture annoncée par le serveur ne la perde pas.
    pub(crate) search: RwSignal<String>,
    /// Liste de courses.
    pub(crate) shopping: Part<ShoppingView>,
    /// Recette ouverte, pour les parts de `open`.
    pub(crate) recipe: Part<RecipeView>,
    /// Recette ouverte et parts choisies.
    pub(crate) open: RwSignal<Option<(RecipeId, u32)>>,
    /// « Annuler » de la dernière cuisson, montré sur tous les onglets.
    pub(crate) toast: RwSignal<Option<Countdown>>,
    pub(crate) feedback: Feedback,
}

impl Data {
    /// Données vides ; [`Data::reload`] les lit.
    pub fn new(feedback: Feedback) -> Self {
        Self {
            stock: Part::new(),
            cards: Part::new(),
            products: Part::new(),
            recipes: Part::new(),
            search: RwSignal::new(String::new()),
            recipe: Part::new(),
            shopping: Part::new(),
            open: RwSignal::new(None),
            toast: RwSignal::new(None),
            feedback,
        }
    }

    /// Relit ce que `changed` touche (`None` : tout).
    pub fn reload(self, changed: Option<Topic>) {
        for part in Topic::ALL {
            if needs(changed, part) {
                self.fetch(part);
            }
        }
    }

    /// Relit chaque partie jamais lue dès que le bandeau disparaît (le serveur répond de
    /// nouveau) : sans cela, elle resterait sur « Chargement… » jusqu'au prochain changement.
    pub fn reread_when_back(self) {
        Effect::new(move |was: Option<bool>| {
            let banner = self.feedback.banner.get();
            if banner_cleared(was, banner) {
                for part in Topic::ALL {
                    if self.status_untracked(part) == Status::Unread {
                        self.fetch(part);
                    }
                }
            }
            banner
        });
    }

    fn status_untracked(self, part: Topic) -> Status {
        untrack(|| match part {
            Topic::Stock => self.stock.status(),
            Topic::Cards => self.cards.status(),
            Topic::Products => self.products.status(),
            Topic::Recipes => self.recipes.status(),
            Topic::Shopping => self.shopping.status(),
        })
    }

    fn fetch(self, part: Topic) {
        match part {
            Topic::Stock => self.stock.fetch("/stock", self.feedback),
            Topic::Cards => self.cards.fetch("/cards", self.feedback),
            Topic::Products => self.products.fetch("/products", self.feedback),
            Topic::Recipes => {
                let search = self.search.get_untracked();
                let path = if search.is_empty() {
                    "/recipes".to_owned()
                } else {
                    format!("/recipes?q={}", crate::api::in_url(&search))
                };
                self.recipes.fetch(&path, self.feedback);
                self.fetch_recipe();
            }
            Topic::Shopping => self.shopping.fetch("/shopping", self.feedback),
        }
    }

    /// Action de l'utilisateur : message effacé, requête, puis relecture de ce qu'elle change
    /// (sans attendre le flux temps réel, qui peut être coupé).
    pub(crate) fn act<T: 'static>(
        self,
        request: impl Future<Output = Result<T, Failure>> + 'static,
        changes: &'static [Topic],
    ) {
        self.act_with(request, changes, |_| {});
    }

    /// Comme [`Data::act`], puis `failed` si le serveur n'a pas fait l'action.
    pub(crate) fn act_or<T: 'static>(
        self,
        request: impl Future<Output = Result<T, Failure>> + 'static,
        changes: &'static [Topic],
        failed: impl FnOnce() + 'static,
    ) {
        self.act_with(request, changes, |done| {
            if done.is_none() {
                failed();
            }
        });
    }

    /// Comme [`Data::act`], puis `then` avec la réponse (`None` : pas faite).
    pub(crate) fn act_with<T: 'static>(
        self,
        request: impl Future<Output = Result<T, Failure>> + 'static,
        changes: &'static [Topic],
        then: impl FnOnce(Option<T>) + 'static,
    ) {
        self.feedback.message.set(None);
        spawn_local(async move {
            let done = self.feedback.check(request.await);
            if done.is_some() {
                for topic in changes {
                    self.reload(Some(*topic));
                }
            }
            then(done);
        });
    }
}

/// Vrai si un changement de `changed` (ou `None` : tout) oblige à relire `part`. Un produit
/// renommé change aussi les lignes du stock, les cartes, les recettes et les courses ; le stock
/// change la faisabilité des recettes et ce qui manque aux courses.
fn needs(changed: Option<Topic>, part: Topic) -> bool {
    changed.is_none_or(|changed| {
        changed == part
            || changed == Topic::Products
            || (matches!(part, Topic::Recipes | Topic::Shopping) && changed == Topic::Stock)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_part_whose_own_read_failed_is_reread_and_said_unread() {
        assert_eq!(status(false, false), Status::Loading);
        assert_eq!(status(false, true), Status::Unread);
        // Une partie lue garde ce qu'elle montre, même si une relecture a échoué.
        assert_eq!(status(true, true), Status::Loaded);
        assert_eq!(status(true, false), Status::Loaded);
    }

    #[test]
    fn unread_parts_are_reread_when_the_banner_goes_away() {
        assert!(banner_cleared(Some(true), false));
        assert!(
            !banner_cleared(None, false),
            "premier passage : rien à relire"
        );
        assert!(!banner_cleared(Some(false), false));
        assert!(!banner_cleared(Some(true), true));
        assert!(!banner_cleared(Some(false), true));
    }

    #[test]
    fn a_change_reloads_its_part_and_products_reload_their_views() {
        for part in [Topic::Stock, Topic::Cards, Topic::Products] {
            assert!(needs(None, part));
            assert!(needs(Some(part), part));
            assert!(needs(Some(Topic::Products), part));
        }
        assert!(!needs(Some(Topic::Stock), Topic::Cards));
        assert!(!needs(Some(Topic::Cards), Topic::Stock));
        assert!(!needs(Some(Topic::Stock), Topic::Products));
        assert!(!needs(Some(Topic::Shopping), Topic::Stock));
        assert!(!needs(Some(Topic::Recipes), Topic::Cards));
    }

    #[test]
    fn recipes_follow_recipes_stock_and_products() {
        assert!(needs(None, Topic::Recipes));
        assert!(needs(Some(Topic::Recipes), Topic::Recipes));
        // La faisabilité dépend du stock, que le serveur annonce sans `recipes`.
        assert!(needs(Some(Topic::Stock), Topic::Recipes));
        assert!(needs(Some(Topic::Products), Topic::Recipes));
        assert!(!needs(Some(Topic::Cards), Topic::Recipes));
        assert!(!needs(Some(Topic::Shopping), Topic::Recipes));
        assert!(!needs(Some(Topic::Recipes), Topic::Stock));
    }

    #[test]
    fn shopping_follows_shopping_stock_and_products() {
        assert!(needs(None, Topic::Shopping));
        assert!(needs(Some(Topic::Shopping), Topic::Shopping));
        // Le stock change ce qui manque ; un produit renommé ou son minimum changent les lignes.
        assert!(needs(Some(Topic::Stock), Topic::Shopping));
        assert!(needs(Some(Topic::Products), Topic::Shopping));
        assert!(!needs(Some(Topic::Cards), Topic::Shopping));
        assert!(!needs(Some(Topic::Recipes), Topic::Shopping));
        assert!(!needs(Some(Topic::Shopping), Topic::Cards));
    }
}
