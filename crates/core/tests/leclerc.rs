//! Lecture d'un vrai ticket E.Leclerc (anonymisé : magasin, caisse, téléphone,
//! code-barres et solde de fidélité remplacés ; les libellés d'articles sont réels).

use cuisine_core::{Qty, TicketId, Unit, leclerc, qty_from_label};

const TICKET: &str = include_str!("fixtures/ticket-leclerc.txt");

fn parsed() -> cuisine_core::Ticket {
    leclerc::parse(TicketId::from("0026W02700"), TICKET).expect("ticket de référence lisible")
}

#[test]
fn reads_every_article_once() {
    let t = parsed();
    assert_eq!(t.lines.len(), 14, "le ticket annonce 14 articles");
    // Le bon de réduction porte le libellé d'un article déjà compté : il est après le
    // total, donc ignoré. L'emmental ne doit apparaître qu'une fois.
    let emmental = t
        .lines
        .iter()
        .filter(|l| l.raw.starts_with("EMMENT"))
        .count();
    assert_eq!(emmental, 1);
}

#[test]
fn prices_add_up_to_the_announced_total() {
    let sum: u32 = parsed().lines.iter().filter_map(|l| l.price_cents).sum();
    assert_eq!(sum, 6395, "total brut, avant la remise BRD");
}

#[test]
fn labels_keep_their_quantity_and_lose_price_and_vat() {
    let t = parsed();
    assert_eq!(t.lines[0].raw, "CORNICHON AIGRE DX,KUHNE,360G");
    assert_eq!(t.lines[0].price_cents, Some(220));
    assert_eq!(t.lines[0].count, 1);
    // Libellé coupé à 30 caractères, donc terminé par un nombre.
    assert_eq!(t.lines[7].raw, "NO GRAIN STER. BOEUF,ULTI,1.1K");
}

#[test]
fn quantities_are_read_from_real_labels() {
    let t = parsed();
    let qty = |i: usize| qty_from_label(&t.lines[i].raw, Unit::G);
    assert_eq!(qty(0), Qty::from_f64(360.0), "360G");
    assert_eq!(qty(2), Qty::from_f64(570.0), "2X285G");
    assert_eq!(qty(3), Qty::from_f64(550.0), "550 G, avec une espace");
    assert_eq!(qty(7), Qty::from_f64(1100.0), "1.1K = KG tronqué");
    assert_eq!(
        qty_from_label(&t.lines[5].raw, Unit::Ml),
        Qty::from_f64(75.0),
        "75ML"
    );
    assert_eq!(
        qty(12),
        Qty::from_f64(500.0),
        "GACHE TRANCHEE 500G : quantité sans virgule avant"
    );
    // « 40%MG » n'est pas une quantité ; « 44X85 » et « 6T » ne sont pas interprétés.
    assert_eq!(qty(11), None, "FROMAGE FRAIS SUCRE 40%MG");
    assert_eq!(qty(6), None, "FELIX,44X85 : lot sans unité");
    assert_eq!(qty(10), None, "JAMBON SUP DD 6T : tranches");
}

#[test]
fn a_tampered_article_count_is_refused() {
    let broken = TICKET.replace("Total 14 articles", "Total 13 articles");
    let err = leclerc::parse(TicketId::from("x"), &broken).expect_err("compte faux");
    assert_eq!(
        err,
        leclerc::ParseError::CountMismatch {
            expected: 13,
            found: 14
        }
    );
}

#[test]
fn a_tampered_total_is_refused() {
    let broken = TICKET.replace("Total 14 articles 63.95", "Total 14 articles 99.99");
    let err = leclerc::parse(TicketId::from("x"), &broken).expect_err("somme fausse");
    assert_eq!(
        err,
        leclerc::ParseError::SumMismatch {
            expected: 9999,
            found: 6395
        }
    );
}
