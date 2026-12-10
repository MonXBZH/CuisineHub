//! Squelette de l'écran : trois onglets choisis par le fragment d'URL (`#stock`, `#courses`,
//! `#recettes`), déconnexion par le formulaire `POST /logout` du serveur.

use std::rc::Rc;

use leptos::prelude::*;

use crate::api::{Feedback, UNAVAILABLE};
use crate::data::Data;
use crate::events;
use crate::news::{self, NewsButton, NewsPanel};
use crate::recipes::{CookToast, RecipesTab};
use crate::shopping::ShoppingTab;
use crate::stock::StockTab;

/// Onglet affiché.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Stock,
    Courses,
    Recettes,
}

impl Tab {
    const ALL: [Self; 3] = [Self::Stock, Self::Courses, Self::Recettes];

    /// Onglet du fragment d'URL ; inconnu ou absent : le stock.
    fn from_hash(hash: &str) -> Self {
        match hash.trim_start_matches('#') {
            "courses" => Self::Courses,
            "recettes" => Self::Recettes,
            _ => Self::Stock,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Stock => "stock",
            Self::Courses => "courses",
            Self::Recettes => "recettes",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Stock => "Stock",
            Self::Courses => "Courses",
            Self::Recettes => "Recettes",
        }
    }
}

fn current_tab() -> Tab {
    Tab::from_hash(&window().location().hash().unwrap_or_default())
}

/// Écran complet : en-tête, navigation (latérale ou barre du bas selon la largeur), onglet.
#[component]
pub fn App() -> impl IntoView {
    let (tab, set_tab) = signal(current_tab());
    let news = RwSignal::new(news::unread());
    let feedback = Feedback::default();
    let stock = Data::new(feedback);
    stock.reload(None);
    stock.reread_when_back();
    events::listen(Rc::new(move |changed| stock.reload(changed)));
    // L'écran vit autant que la page : l'écouteur n'est jamais retiré.
    let _listener =
        window_event_listener(leptos::ev::hashchange, move |_| set_tab.set(current_tab()));
    let links = Tab::ALL.map(|t| {
        let on = move || tab.get() == t;
        view! {
            <a href=format!("#{}", t.id()) class:on=on aria-current=move || on().then_some("page")>
                {t.label()}
            </a>
        }
    });
    view! {
        <header>
            <h1>"CuisineHub"</h1>
            <NewsButton open=news />
            <form method="post" action="/logout">
                <button class="btn" type="submit">"Se déconnecter"</button>
            </form>
        </header>
        <nav aria-label="Onglets">{links.into_iter().collect_view()}</nav>
        <main>
            <NewsPanel open=news />
            {move || {
                feedback
                    .banner
                    .get()
                    .then(|| view! { <p class="banner" role="alert">{UNAVAILABLE}</p> })
            }}
            // Refus du serveur, sur tous les onglets (un « Annuler » trop tard compris).
            {move || {
                feedback
                    .message
                    .get()
                    .map(|text| view! { <p class="notice" role="alert">{text}</p> })
            }}
            {move || match tab.get() {
                Tab::Stock => view! { <StockTab data=stock /> }.into_any(),
                Tab::Recettes => view! { <RecipesTab data=stock /> }.into_any(),
                Tab::Courses => view! { <ShoppingTab data=stock /> }.into_any(),
            }}
        </main>
        <CookToast data=stock />
    }
}

#[cfg(test)]
mod tests {
    use super::Tab;

    #[test]
    fn tab_follows_the_url_fragment() {
        assert_eq!(Tab::from_hash(""), Tab::Stock);
        assert_eq!(Tab::from_hash("#stock"), Tab::Stock);
        assert_eq!(Tab::from_hash("#courses"), Tab::Courses);
        assert_eq!(Tab::from_hash("#recettes"), Tab::Recettes);
        assert_eq!(Tab::from_hash("#inconnu"), Tab::Stock);
        for tab in Tab::ALL {
            assert_eq!(Tab::from_hash(&format!("#{}", tab.id())), tab);
        }
    }
}
