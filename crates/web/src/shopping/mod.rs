//! Onglet Courses : une ligne par produit à acheter, détail au toucher, case « Pris » qui
//! barre, section « Acheté ». Le serveur calcule la liste ; l'écran envoie les actions.

mod add;
mod amount;
mod detail;
mod list;
mod rows;

use std::collections::HashMap;

use cuisine_api::{ProductId, Qty, ShoppingView, Topic};
use leptos::prelude::*;

use crate::data::{Data, Status};
use add::ShoppingAdd;
use list::{Row, row_key};
use rows::{BoughtHeading, BoughtRow, CoveredRow, FreeRow, ProductRow};

/// Ce que change une action sur la liste seule.
const SHOPPING: &[Topic] = &[Topic::Shopping];
/// Ce que change un cochage ou un décochage : la liste et le stock.
const SHOPPING_AND_STOCK: &[Topic] = &[Topic::Shopping, Topic::Stock];

/// État de l'onglet gardé hors des lignes : une ligne reconstruite (liste relue après un
/// changement ailleurs) ne perd ni son détail ouvert ni la quantité réglée au −/+.
#[derive(Clone, Copy)]
struct Ui {
    /// Produit dont le détail est ouvert.
    opened: RwSignal<Option<ProductId>>,
    /// Quantité réglée au −/+, par produit ; absente : l'achat par défaut.
    chosen: RwSignal<HashMap<ProductId, Qty>>,
}

impl Ui {
    /// Oublie ce qui concerne les produits sortis de la liste.
    fn keep_listed(self, view: &ShoppingView) {
        let listed = |id: &ProductId| view.to_buy.iter().any(|item| &item.product == id);
        if self
            .opened
            .with_untracked(|open| open.as_ref().is_some_and(|id| !listed(id)))
        {
            self.opened.set(None);
        }
        if self
            .chosen
            .with_untracked(|chosen| chosen.keys().any(|id| !listed(id)))
        {
            self.chosen
                .update(|chosen| chosen.retain(|id, _| listed(id)));
        }
    }
}

/// Onglet Courses.
#[component]
pub fn ShoppingTab(data: Data) -> impl IntoView {
    let adding = RwSignal::new(false);
    let ui = Ui {
        opened: RwSignal::new(None),
        chosen: RwSignal::new(HashMap::new()),
    };
    // Liste jamais lue (première lecture échouée) : rouvrir l'onglet la relit.
    if data.shopping.value.with_untracked(Option::is_none) {
        data.reload(Some(Topic::Shopping));
    }
    Effect::new(move |_| {
        data.shopping.value.with(|view| {
            if let Some(view) = view {
                ui.keep_listed(view);
            }
        });
    });
    let shown = Memo::new(move |_| {
        data.shopping
            .value
            .with(|view| view.as_ref().map(list::rows))
    });
    let empty = move || match shown.get() {
        // Première lecture échouée : relue dès que le serveur répond de nouveau.
        None if data.shopping.status() == Status::Unread => Some("Liste pas encore lue."),
        None => Some("Chargement…"),
        Some(rows) if rows.is_empty() => {
            Some("Rien à acheter : ajoute un article avec « + Ajouter ».")
        }
        Some(_) => None,
    };
    view! {
        <div class="toolbar">
            <h2>"Courses"</h2>
            <button
                class="btn primary"
                type="button"
                aria-expanded=move || adding.get().to_string()
                on:click=move |_| adding.update(|open| *open = !*open)
            >
                "+ Ajouter"
            </button>
        </div>
        {move || adding.get().then(|| view! { <ShoppingAdd data open=adding /> })}
        {move || empty().map(|text| view! { <p class="empty">{text}</p> })}
        <div class="shop">
            <For
                each=move || shown.get().unwrap_or_default()
                key=row_key
                children=move |row| match row {
                    Row::Product(item) => view! { <ProductRow data item ui /> }.into_any(),
                    Row::Free(item) => view! { <FreeRow data item /> }.into_any(),
                    Row::Heading(title) => view! { <BoughtHeading data title /> }.into_any(),
                    Row::Section(title) => view! { <h3>{title}</h3> }.into_any(),
                    Row::Covered(line) => view! { <CoveredRow data line /> }.into_any(),
                    Row::Bought(item) => view! { <BoughtRow data item /> }.into_any(),
                }
            />
        </div>
    }
}

#[cfg(test)]
mod tests {
    use cuisine_api::ToBuy;

    use super::*;

    fn to_buy(id: &str) -> ToBuy {
        ToBuy {
            product: ProductId::new(id),
            name: id.to_owned(),
            qty_text: "1 L".to_owned(),
            packs: 1,
            buy_text: "1 L".to_owned(),
            detail: vec![],
        }
    }

    #[test]
    fn choices_survive_a_reload_and_go_with_their_product() {
        let ui = Ui {
            opened: RwSignal::new(Some(ProductId::new("p-2"))),
            chosen: RwSignal::new(HashMap::from([
                (ProductId::new("p-1"), Qty::units(3000)),
                (ProductId::new("p-2"), Qty::units(2000)),
            ])),
        };
        let both = ShoppingView {
            to_buy: vec![to_buy("p-1"), to_buy("p-2")],
            covered: vec![],
            free: vec![],
            bought: vec![],
        };
        ui.keep_listed(&both);
        assert_eq!(ui.opened.get_untracked(), Some(ProductId::new("p-2")));
        assert_eq!(ui.chosen.with_untracked(HashMap::len), 2);

        let only_first = ShoppingView {
            to_buy: vec![to_buy("p-1")],
            covered: vec![],
            ..both
        };
        ui.keep_listed(&only_first);
        assert_eq!(ui.opened.get_untracked(), None);
        assert_eq!(
            ui.chosen.get_untracked(),
            HashMap::from([(ProductId::new("p-1"), Qty::units(3000))])
        );
    }
}
