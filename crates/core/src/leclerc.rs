//! Tickets de caisse E.Leclerc : texte imprimé → [`Ticket`].
//!
//! Le ticket est à colonnes fixes, une ligne par article : `LIBELLÉ … PRIX CODE_TVA`.
//! Les lignes sont lues **par la fin** plutôt que par position de colonne, parce que la
//! mise en page survit mal à l'extraction (PDF, HTML).
//!
//! La ligne « Total N articles M.MM » clôt les achats : tout ce qui suit — bons de
//! réduction, reçu bancaire, tickets de jeu — est ignoré. Un bon de réduction porte le
//! libellé d'un article déjà compté ; l'importer ajouterait l'article une seconde fois.
//!
//! Le nombre d'articles et la somme annoncés servent de contrôle : un ticket qui ne
//! tombe pas juste est **refusé**, jamais importé à moitié.

// shortcut: le contrôle compte des lignes et des centimes, pas des libellés. Une mise en
// page inconnue dont le nombre de lignes et la somme tombent juste passerait malgré un
// libellé aberrant — c'est possible pour un article vendu au poids, dont le format n'a
// pas encore été observé. À revoir dès qu'un ticket avec pesée sera disponible.

use std::sync::LazyLock;

use regex::Regex;
use thiserror::Error;

use crate::ids::TicketId;
use crate::receipt::{Ticket, TicketLine};

// Les chiffres sont bornés à `[0-9]` : `\d` accepterait les chiffres arabo-indiens ou
// pleine chasse, que `parse` rejetterait ensuite. `\s` reste Unicode, pour les espaces
// insécables que produisent les extractions PDF et HTML.

/// Ligne d'article : libellé, prix, code TVA (1 ou 2 sur les tickets vus).
static ITEM_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?<label>\S.*?)\s+(?<price>[0-9]+[.,][0-9]{2})\s+[0-9]$").expect("regex valide")
});

/// Ligne de total : « Total 14 articles 63.95 ». C'est le total **brut**, avant remises.
static TOTAL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^total\s+(?<count>[0-9]+)\s+articles?\s+(?<amount>[0-9]+[.,][0-9]{2})$")
        .expect("regex valide")
});

/// Ticket illisible : rien n'est importé.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ParseError {
    /// Pas de ligne « Total N articles » : mise en page inconnue ou texte tronqué.
    #[error("ligne de total absente")]
    MissingTotal,
    /// Le nombre de lignes lues ne correspond pas à celui annoncé.
    #[error("{found} articles lus, {expected} annoncés")]
    CountMismatch {
        /// Nombre d'articles annoncé par le ticket.
        expected: usize,
        /// Nombre de lignes effectivement lues.
        found: usize,
    },
    /// La somme des lignes ne correspond pas au total annoncé (en centimes).
    #[error("somme des lignes {found} centimes, total annoncé {expected}")]
    SumMismatch {
        /// Total annoncé par le ticket, en centimes.
        expected: u32,
        /// Somme des prix lus, en centimes.
        found: u32,
    },
    /// Un nombre du ticket déborde ou ne se lit pas : aucune valeur de repli n'est
    /// inventée, sinon elle pourrait coïncider avec le total et valider un ticket faux.
    #[error("nombre illisible ou hors limites")]
    Unreadable,
    /// Le texte contient plusieurs tickets : lequel importer n'est pas décidable ici.
    #[error("plusieurs tickets dans le même texte")]
    SeveralTickets,
}

/// « 63.95 » ou « 63,95 » → 6395 centimes. Les deux décimales sont garanties par la regex.
fn cents(text: &str) -> Option<u32> {
    text.replace(['.', ','], "").parse().ok()
}

/// Texte d'un ticket E.Leclerc → [`Ticket`] prêt pour [`parse_ticket`](crate::parse_ticket).
///
/// Chaque ligne compte pour un article : c'est ce que confirme le total du ticket.
/// L'identifiant vient de l'appelant (il est fourni par l'API, pas imprimé de façon stable) ;
/// c'est lui qui rend l'import idempotent.
///
/// # Errors
/// [`ParseError`] si le ticket n'annonce pas de total, en annonce plusieurs, si un nombre
/// est illisible, ou si le nombre d'articles ou la somme des prix ne correspond pas à ce
/// que le ticket annonce.
pub fn parse(id: TicketId, text: &str) -> Result<Ticket, ParseError> {
    let mut lines = Vec::new();
    let mut total = None;
    // Le balayage continue après le total, pour repérer un second ticket au lieu de
    // n'en importer silencieusement que la première moitié.
    for raw in text.lines() {
        let line = raw.trim();
        if let Some(c) = TOTAL_RE.captures(line) {
            if total.is_some() {
                return Err(ParseError::SeveralTickets);
            }
            total = Some((
                c["count"]
                    .parse::<usize>()
                    .map_err(|_| ParseError::Unreadable)?,
                cents(&c["amount"]).ok_or(ParseError::Unreadable)?,
            ));
        } else if total.is_none()
            && let Some(c) = ITEM_RE.captures(line)
        {
            lines.push(TicketLine {
                raw: c["label"].to_owned(),
                count: 1,
                price_cents: cents(&c["price"]),
                ean: None,
            });
        }
    }
    let (expected_count, expected_sum) = total.ok_or(ParseError::MissingTotal)?;
    if lines.len() != expected_count {
        return Err(ParseError::CountMismatch {
            expected: expected_count,
            found: lines.len(),
        });
    }
    // Une ligne sans prix lisible annule le ticket : l'écarter de la somme reviendrait à
    // désactiver le contrôle pour cette ligne.
    let found = lines
        .iter()
        .try_fold(0_u32, |sum, l| sum.checked_add(l.price_cents?))
        .ok_or(ParseError::Unreadable)?;
    if found != expected_sum {
        return Err(ParseError::SumMismatch {
            expected: expected_sum,
            found,
        });
    }
    Ok(Ticket { id, lines })
}

#[cfg(test)]
mod tests {
    use super::{ParseError, parse};
    use crate::ids::TicketId;

    fn id() -> TicketId {
        TicketId::from("t1")
    }

    #[test]
    fn reads_items_and_skips_section_headers() {
        let t = parse(
            id(),
            " >> TOTAL ELDPH \n CORNICHON,360G 2.20 2 \n >> PRODUITS FRAIS \n BEURRE,500G 1.57 2 \n ---------- \n Total 2 articles 3.77 \n",
        )
        .expect("ticket valide");
        assert_eq!(t.lines.len(), 2);
        assert_eq!(t.lines[0].raw, "CORNICHON,360G");
        assert_eq!(t.lines[0].count, 1);
    }

    #[test]
    fn too_few_lines_is_refused() {
        assert_eq!(
            parse(id(), "CORNICHON,360G 2.20 2\nTotal 2 articles 3.77\n"),
            Err(ParseError::CountMismatch {
                expected: 2,
                found: 1
            })
        );
    }

    #[test]
    fn stops_at_total_and_ignores_what_follows() {
        let t = parse(
            id(),
            "CORNICHON,360G 2.20 2\nBEURRE,500G 1.57 2\nTotal 2 articles 3.77\nBEURRE,500G 0.50 2\n",
        )
        .expect("ticket valide");
        assert_eq!(t.lines.len(), 2, "le bon de réduction est ignoré");
        assert_eq!(t.lines[1].price_cents, Some(157));
    }

    #[test]
    fn header_lines_are_not_mistaken_for_items() {
        let t = parse(
            id(),
            " Tel : 02.99.77.50.50 \n Caisse 002-0166 27 novembre 2026 12:14 \n 990031935263310026W02700 \n TTC TVA \n LAIT 1L 1.20 2 \n Total 1 article 1.20 \n",
        )
        .expect("ticket valide");
        assert_eq!(t.lines.len(), 1);
        assert_eq!(t.lines[0].raw, "LAIT 1L");
    }

    #[test]
    fn comma_decimals_are_accepted() {
        let t = parse(id(), "LAIT 1L 1,20 2\nTotal 1 article 1,20\n").expect("ticket valide");
        assert_eq!(t.lines[0].price_cents, Some(120));
    }

    #[test]
    fn missing_total_is_refused() {
        assert_eq!(
            parse(id(), "LAIT 1L 1.20 2\n"),
            Err(ParseError::MissingTotal)
        );
    }

    #[test]
    fn a_second_ticket_is_refused_instead_of_half_imported() {
        assert_eq!(
            parse(
                id(),
                "LAIT 1L 1.20 2\nTotal 1 article 1.20\nPAIN 1.00 2\nTotal 1 article 1.00\n"
            ),
            Err(ParseError::SeveralTickets)
        );
    }

    #[test]
    fn an_out_of_range_total_is_refused_not_clamped() {
        // Un repli à u32::MAX aurait pu coïncider avec une somme elle-même plafonnée.
        assert_eq!(
            parse(id(), "LAIT 1L 1.20 2\nTotal 1 article 99999999999.99\n"),
            Err(ParseError::Unreadable)
        );
    }

    #[test]
    fn non_ascii_digits_are_not_items() {
        // « ١.٢٠ » serait accepté par \d puis rejeté par parse : la regex l'écarte avant.
        assert_eq!(
            parse(id(), "LAIT 1L ١.٢٠ 2\nTotal 1 article 1.20\n"),
            Err(ParseError::CountMismatch {
                expected: 1,
                found: 0
            })
        );
    }

    #[test]
    fn carriage_returns_are_tolerated() {
        let t = parse(id(), "LAIT 1L 1.20 2\r\nTotal 1 article 1.20\r\n").expect("ticket valide");
        assert_eq!(t.lines[0].raw, "LAIT 1L");
    }

    #[test]
    fn wrong_sum_is_refused() {
        assert_eq!(
            parse(id(), "LAIT 1L 1.20 2\nTotal 1 article 9.99\n"),
            Err(ParseError::SumMismatch {
                expected: 999,
                found: 120
            })
        );
    }

    #[test]
    fn label_keeps_its_quantity_and_drops_the_price() {
        let t = parse(
            id(),
            "NO GRAIN STER. BOEUF,ULTI,1.1K 7.14 1\nTotal 1 article 7.14\n",
        )
        .expect("ticket valide");
        assert_eq!(t.lines[0].raw, "NO GRAIN STER. BOEUF,ULTI,1.1K");
    }
}
