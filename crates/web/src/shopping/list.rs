//! Lignes de l'onglet Courses, dans l'ordre affiché, et leurs textes. Les quantités sont celles
//! du serveur, déjà formatées.

use cuisine_api::{Bought, DetailLine, FreeItem, ShoppingView, ToBuy};

/// Titre de la section des achats.
pub const BOUGHT: &str = "Acheté";
/// Titre des lignes de recettes que le stock couvre déjà.
pub const COVERED: &str = "Couvert par le stock";

/// Ligne de la liste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// Produit à acheter.
    Product(ToBuy),
    /// Article libre à acheter.
    Free(FreeItem),
    /// Titre de section avec « Vider » (« Acheté »).
    Heading(&'static str),
    /// Titre de section seul.
    Section(&'static str),
    /// Ligne de recette couverte par le stock, à retirer si on veut.
    Covered(DetailLine),
    /// Achat, barré.
    Bought(Bought),
}

/// Produits (ordre du serveur : rayon puis nom), articles libres, lignes couvertes par le
/// stock, puis « Acheté » ; une section vide n'a pas de titre.
pub fn rows(view: &ShoppingView) -> Vec<Row> {
    let products = view.to_buy.iter().cloned().map(Row::Product);
    let free = view.free.iter().cloned().map(Row::Free);
    let section = (!view.covered.is_empty()).then_some(Row::Section(COVERED));
    let covered = view.covered.iter().cloned().map(Row::Covered);
    let heading = (!view.bought.is_empty()).then_some(Row::Heading(BOUGHT));
    let bought = view.bought.iter().cloned().map(Row::Bought);
    products
        .chain(free)
        .chain(section)
        .chain(covered)
        .chain(heading)
        .chain(bought)
        .collect()
}

/// Clé d'une ligne : elle change avec tout ce que la ligne affiche.
pub fn row_key(row: &Row) -> String {
    match row {
        // Le détail ouvert se relit avec la ligne : il compte dans la clé.
        Row::Product(item) => format!("produit|{item:?}"),
        Row::Free(item) => format!("libre|{}|{}", item.id, item.label),
        Row::Heading(title) => format!("titre|{title}"),
        Row::Section(title) => format!("section|{title}"),
        Row::Covered(line) => format!("couvert|{line:?}"),
        Row::Bought(item) => format!("achat|{item:?}"),
    }
}

/// « (2 paquets) », ou « (2 paquets = 2 L) » quand l'achat dépasse ce qui manque.
pub fn packs_text(item: &ToBuy) -> String {
    let noun = if item.packs == 1 { "paquet" } else { "paquets" };
    if item.buy_text == item.qty_text {
        format!("({} {noun})", item.packs)
    } else {
        format!("({} {noun} = {})", item.packs, item.buy_text)
    }
}

/// En-tête du détail : « Lait — 2 L à acheter ».
pub fn detail_title(item: &ToBuy) -> String {
    format!("{} — {} à acheter", item.name, item.qty_text)
}

/// Ligne du détail lue d'un trait (nom accessible de son bouton « Retirer »).
pub fn detail_text(line: &DetailLine) -> String {
    format!("{} : {}", line.label, line.qty_text)
}

#[cfg(test)]
mod tests {
    use cuisine_api::ProductId;

    use super::*;

    fn milk() -> ToBuy {
        ToBuy {
            product: ProductId::new("p-1"),
            name: "Lait".to_owned(),
            qty_text: "2 L".to_owned(),
            packs: 2,
            buy_text: "2 L".to_owned(),
            detail: vec![
                DetailLine {
                    label: "Gratin dauphinois, 6 parts".to_owned(),
                    qty_text: "1 L".to_owned(),
                    item: Some(4),
                    product: None,
                },
                DetailLine {
                    label: "Minimum à garder".to_owned(),
                    qty_text: "2 L".to_owned(),
                    item: None,
                    product: None,
                },
            ],
        }
    }

    fn sponges() -> FreeItem {
        FreeItem {
            id: 7,
            label: "Éponges".to_owned(),
        }
    }

    fn potatoes() -> Bought {
        Bought {
            purchase: 3,
            name: "Pommes de terre".to_owned(),
            qty_text: Some("2,5 kg".to_owned()),
        }
    }

    fn covered_gratin() -> DetailLine {
        DetailLine {
            label: "Lait — Gratin dauphinois, 6 parts".to_owned(),
            qty_text: "1 L".to_owned(),
            item: Some(9),
            product: None,
        }
    }

    #[test]
    fn lines_covered_by_stock_come_under_their_heading_before_bought() {
        let view = ShoppingView {
            to_buy: vec![],
            covered: vec![covered_gratin()],
            free: vec![sponges()],
            bought: vec![potatoes()],
        };
        assert_eq!(
            rows(&view),
            [
                Row::Free(sponges()),
                Row::Section(COVERED),
                Row::Covered(covered_gratin()),
                Row::Heading(BOUGHT),
                Row::Bought(potatoes()),
            ]
        );
        assert_ne!(
            row_key(&Row::Covered(covered_gratin())),
            row_key(&Row::Section(COVERED))
        );
    }

    #[test]
    fn products_then_free_items_then_bought_under_its_heading() {
        let view = ShoppingView {
            to_buy: vec![milk()],
            covered: vec![],
            free: vec![sponges()],
            bought: vec![potatoes()],
        };
        assert_eq!(
            rows(&view),
            [
                Row::Product(milk()),
                Row::Free(sponges()),
                Row::Heading(BOUGHT),
                Row::Bought(potatoes()),
            ]
        );
    }

    #[test]
    fn no_heading_without_purchases_and_nothing_for_an_empty_list() {
        let view = ShoppingView {
            to_buy: vec![],
            covered: vec![],
            free: vec![sponges()],
            bought: vec![],
        };
        assert_eq!(rows(&view), [Row::Free(sponges())]);
        let empty = ShoppingView {
            to_buy: vec![],
            covered: vec![],
            free: vec![],
            bought: vec![],
        };
        assert_eq!(rows(&empty), Vec::<Row>::new());
    }

    #[test]
    fn keys_differ_by_kind_and_follow_what_is_shown() {
        let keys = [
            row_key(&Row::Product(milk())),
            row_key(&Row::Free(sponges())),
            row_key(&Row::Heading(BOUGHT)),
            row_key(&Row::Bought(potatoes())),
        ];
        for (i, a) in keys.iter().enumerate() {
            for b in &keys[i + 1..] {
                assert_ne!(a, b);
            }
        }
        let mut less = milk();
        less.qty_text = "1 L".to_owned();
        assert_ne!(row_key(&Row::Product(less)), keys[0]);
        let mut detail = milk();
        detail.detail.pop();
        assert_ne!(row_key(&Row::Product(detail)), keys[0]);
        assert_eq!(row_key(&Row::Product(milk())), keys[0]);
    }

    #[test]
    fn packs_are_counted_and_the_bought_amount_shown_when_it_differs() {
        assert_eq!(packs_text(&milk()), "(2 paquets)");
        let one = ToBuy {
            packs: 1,
            qty_text: "250 g".to_owned(),
            buy_text: "250 g".to_owned(),
            ..milk()
        };
        assert_eq!(packs_text(&one), "(1 paquet)");
        let rounded = ToBuy {
            qty_text: "1,5 L".to_owned(),
            ..milk()
        };
        assert_eq!(packs_text(&rounded), "(2 paquets = 2 L)");
    }

    #[test]
    fn detail_title_and_line_text() {
        assert_eq!(detail_title(&milk()), "Lait — 2 L à acheter");
        assert_eq!(
            detail_text(&milk().detail[0]),
            "Gratin dauphinois, 6 parts : 1 L"
        );
    }
}
