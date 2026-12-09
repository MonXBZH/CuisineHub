//! Recherche à l'écran : lignes du stock et cartes dont le nom contient la saisie, sans tenir
//! compte des accents ni de la casse (`cuisine_core::normalize`, comme le serveur).

use cuisine_api::{CardView, ProductId, ProductView, StockItem, StockView};
use cuisine_core::normalize;

/// Cartes rapides montrées en tête de l'onglet Stock.
pub const RECENT_CARDS: usize = 6;

/// Ligne de la liste du stock : un titre de rayon, puis ses produits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// Titre de rayon.
    Aisle(String),
    /// Produit.
    Item(StockItem),
}

/// Clé d'une ligne : elle change avec tout ce que la ligne affiche, et seulement avec ça.
pub fn row_key(row: &Row) -> String {
    match row {
        Row::Aisle(aisle) => format!("rayon|{aisle}"),
        Row::Item(item) => format!(
            "{}|{}|{}|{:?}|{:?}|{}|{}",
            item.product,
            item.name,
            item.qty_text,
            item.expires,
            item.minimum_text,
            item.below_minimum,
            item.depleted
        ),
    }
}

/// Saisie de recherche, normalisée une seule fois pour toute la liste.
pub struct Needle(String);

impl Needle {
    /// Recherche de `query` (vide : tout).
    pub fn new(query: &str) -> Self {
        Self(normalize(query))
    }

    /// Vrai si `name` contient la saisie.
    pub fn found_in(&self, name: &str) -> bool {
        normalize(name).contains(&self.0)
    }
}

/// Lignes à afficher, dans l'ordre du serveur ; un rayon sans produit trouvé disparaît.
pub fn rows(stock: &StockView, query: &str) -> Vec<Row> {
    let needle = Needle::new(query);
    let mut rows = Vec::new();
    for aisle in &stock.aisles {
        let items: Vec<_> = aisle
            .items
            .iter()
            .filter(|item| needle.found_in(&item.name))
            .cloned()
            .map(Row::Item)
            .collect();
        if !items.is_empty() {
            rows.push(Row::Aisle(aisle.aisle.clone()));
            rows.extend(items);
        }
    }
    rows
}

/// Les cartes les plus récentes (le serveur les renvoie de la plus récente à la plus ancienne).
pub fn recent(cards: &[CardView]) -> &[CardView] {
    &cards[..cards.len().min(RECENT_CARDS)]
}

/// Cartes dont le nom contient `query`.
pub fn find_cards<'a>(cards: &'a [CardView], query: &str) -> Vec<&'a CardView> {
    let needle = Needle::new(query);
    cards
        .iter()
        .filter(|card| needle.found_in(&card.name))
        .collect()
}

/// Produit du catalogue qui porte ce nom (le serveur refuse deux noms égaux une fois normalisés).
pub fn find_product(products: &[ProductView], name: &str) -> Option<ProductId> {
    let name = normalize(name);
    if name.is_empty() {
        return None;
    }
    products
        .iter()
        .find(|product| normalize(&product.name) == name)
        .map(|product| product.id.clone())
}

#[cfg(test)]
mod tests {
    use cuisine_api::{AisleView, CardId, Unit};

    use super::*;

    fn item(name: &str) -> StockItem {
        StockItem {
            product: ProductId::new(format!("p-{name}")),
            name: name.to_owned(),
            unit: Unit::G,
            qty_text: "1 kg".to_owned(),
            expires: None,
            minimum_text: None,
            below_minimum: false,
            depleted: false,
        }
    }

    fn stock() -> StockView {
        StockView {
            aisles: vec![
                AisleView {
                    aisle: "Fruits et légumes".to_owned(),
                    items: vec![item("Oignons"), item("Pommes de terre")],
                },
                AisleView {
                    aisle: "Crèmerie".to_owned(),
                    items: vec![item("Crème fraîche"), item("Lait")],
                },
            ],
        }
    }

    fn card(n: usize, name: &str) -> CardView {
        CardView {
            id: CardId::new(format!("c-{n}")),
            product: ProductId::new(format!("p-{name}")),
            name: name.to_owned(),
            unit: Unit::G,
            qty_text: "500 g".to_owned(),
        }
    }

    fn product(id: &str, name: &str) -> ProductView {
        ProductView {
            id: ProductId::new(id),
            name: name.to_owned(),
            unit: Unit::G,
            aisle: "Épicerie".to_owned(),
            pack: "1 kg".to_owned(),
            pack_qty: cuisine_api::Qty::units(1000),
            step: "100 g".to_owned(),
            shelf_days: None,
            each: None,
            minimum: None,
        }
    }

    fn names(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|row| match row {
                Row::Aisle(aisle) => format!("# {aisle}"),
                Row::Item(item) => item.name.clone(),
            })
            .collect()
    }

    #[test]
    fn needle_is_normalized_once_and_found_in_names() {
        let needle = Needle::new("  CRÈME ");
        assert!(needle.found_in("Crème fraîche"));
        assert!(needle.found_in("creme"));
        assert!(!needle.found_in("Lait"));
        assert!(Needle::new("").found_in("Lait"));
    }

    #[test]
    fn empty_search_keeps_every_aisle_in_server_order() {
        assert_eq!(
            names(&rows(&stock(), "  ")),
            [
                "# Fruits et légumes",
                "Oignons",
                "Pommes de terre",
                "# Crèmerie",
                "Crème fraîche",
                "Lait"
            ]
        );
    }

    #[test]
    fn search_ignores_accents_and_case_and_drops_empty_aisles() {
        assert_eq!(
            names(&rows(&stock(), "CREME")),
            ["# Crèmerie", "Crème fraîche"]
        );
        assert_eq!(
            names(&rows(&stock(), "pommes de")),
            ["# Fruits et légumes", "Pommes de terre"]
        );
        assert_eq!(names(&rows(&stock(), "chocolat")), [] as [String; 0]);
        assert_eq!(rows(&StockView { aisles: vec![] }, ""), []);
    }

    #[test]
    fn recent_keeps_the_first_six_cards() {
        let cards: Vec<_> = (0..8).map(|n| card(n, "Lait")).collect();
        let shown = recent(&cards);
        assert_eq!(shown.len(), RECENT_CARDS);
        assert_eq!(shown[0].id, CardId::new("c-0"));
        assert_eq!(recent(&cards[..2]).len(), 2);
        assert_eq!(recent(&[]), []);
    }

    #[test]
    fn card_search_filters_by_name() {
        let cards = [card(1, "Lait"), card(2, "Lait de coco"), card(3, "Œufs")];
        let found: Vec<_> = find_cards(&cards, "lait")
            .iter()
            .map(|c| c.id.to_string())
            .collect();
        assert_eq!(found, ["c-1", "c-2"]);
        assert_eq!(find_cards(&cards, "").len(), 3);
        assert_eq!(find_cards(&cards, "beurre"), [] as [&CardView; 0]);
    }

    #[test]
    fn product_is_found_by_its_normalized_name_only() {
        let products = [product("p-1", "Pommes de terre"), product("p-2", "Crème")];
        assert_eq!(
            find_product(&products, "  pommes de TERRE "),
            Some(ProductId::new("p-1"))
        );
        assert_eq!(
            find_product(&products, "creme"),
            Some(ProductId::new("p-2"))
        );
        assert_eq!(find_product(&products, "Pommes"), None);
        assert_eq!(find_product(&products, ""), None);
    }
}
