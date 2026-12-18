//! Règles du scan côté écran, sans navigateur (testées sur l'hôte) : code lu par la caméra,
//! anti-doublon de 3 s, délai d'annulation.

use cuisine_api::LookupOutcome;
use cuisine_core::Barcode;

/// Code tenu devant la caméra : relu dans ce délai, il ne compte pas une deuxième fois.
const REPEAT_MS: f64 = 3_000.0;

/// Code normalisé d'une lecture de `BarcodeDetector` ; `None` : format non suivi ou contrôle faux.
pub fn code_from_detection(raw: &str, format: &str) -> Option<String> {
    let code = match format {
        "upc_e" => Barcode::from_upc_e(raw),
        "ean_13" | "ean_8" | "upc_a" => Barcode::parse(raw),
        _ => return None,
    };
    code.ok().map(|code| code.as_str().to_owned())
}

/// Anti-doublon : chaque code vu depuis moins de 3 s, avec l'heure (ms) de sa dernière lecture.
/// Une horloge par code : deux codes dans l'image ne s'ajoutent pas à tour de rôle.
#[derive(Debug, Default)]
pub struct Repeat {
    seen: Vec<(String, f64)>,
}

impl Repeat {
    /// Vrai si la lecture compte : code absent depuis 3 s au moins. Chaque lecture remet
    /// l'horloge du code à l'heure, si bien qu'un code tenu longtemps ne compte qu'une fois.
    pub fn accept(&mut self, code: &str, now_ms: f64) -> bool {
        self.seen.retain(|(_, at)| now_ms - at < REPEAT_MS);
        if let Some((_, at)) = self.seen.iter_mut().find(|(seen, _)| seen == code) {
            *at = now_ms;
            return false;
        }
        self.seen.push((code.to_owned(), now_ms));
        true
    }

    /// Fin d'une pause (requête, fiche) : tous les codes connus comptent comme présents à `now_ms`.
    pub fn resume(&mut self, now_ms: f64) {
        for (_, at) in &mut self.seen {
            *at = now_ms;
        }
    }

    /// Lectures d'une image : les codes déjà connus remettent leur horloge à l'heure ; le
    /// premier code neuf est rendu et noté (un seul envoi par image). Les autres codes neufs ne
    /// sont pas notés : un tour suivant les enverra, un par un.
    pub fn first_new(&mut self, codes: Vec<String>, now_ms: f64) -> Option<String> {
        let mut first = None;
        for code in codes {
            let known = self
                .seen
                .iter()
                .any(|(seen, at)| *seen == code && now_ms - at < REPEAT_MS);
            if (known || first.is_none()) && self.accept(&code, now_ms) {
                first = Some(code);
            }
        }
        first
    }
}

/// Message d'une recherche Open Food Facts sans fiche ; `None` : une fiche existe.
pub fn lookup_message(outcome: LookupOutcome) -> Option<&'static str> {
    match outcome {
        LookupOutcome::NotFound => Some("Produit inconnu d'Open Food Facts"),
        LookupOutcome::Unavailable => Some("Recherche impossible pour l'instant"),
        LookupOutcome::Found => None,
    }
}

/// Paquet à proposer pour l'unité choisie : celui d'Open Food Facts seulement dans son unité
/// (« 500 » g n'a pas de sens en pièces) ; sinon rien, le serveur applique son défaut.
pub fn pack_for(
    suggested_unit: Option<&str>,
    suggested_pack: Option<&str>,
    chosen_unit: &str,
) -> Option<String> {
    (suggested_unit == Some(chosen_unit))
        .then_some(suggested_pack)
        .flatten()
        .map(str::to_owned)
}

/// Vrai si un scan fait à `scanned_at_ms` peut encore être annulé à `now_ms` (délai du serveur).
pub fn can_undo(scanned_at_ms: f64, now_ms: f64, seconds: u32) -> bool {
    seconds > 0 && (0.0..=f64::from(seconds) * 1_000.0).contains(&(now_ms - scanned_at_ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MILK: &str = "3017620422003";
    const BUTTER: &str = "96385074";

    #[test]
    fn repeat_same_code_held_10_s_counts_once() {
        let mut repeat = Repeat::default();
        let accepted = (0..=50)
            .filter(|tick| repeat.accept(MILK, f64::from(*tick) * 200.0))
            .count();
        assert_eq!(accepted, 1);
    }

    #[test]
    fn repeat_same_code_after_4_s_gap_counts_twice() {
        let mut repeat = Repeat::default();
        assert!(repeat.accept(MILK, 1_000.0));
        assert!(!repeat.accept(MILK, 3_999.0), "moins de 3 s : même article");
        assert!(repeat.accept(MILK, 7_999.0), "retiré 4 s puis remontré");
    }

    #[test]
    fn repeat_other_code_is_accepted_at_once() {
        let mut repeat = Repeat::default();
        assert!(repeat.accept(MILK, 0.0));
        assert!(repeat.accept(BUTTER, 200.0));
        // Le lait revient vite : chaque code garde sa propre horloge.
        assert!(!repeat.accept(MILK, 400.0));
        assert!(repeat.accept(MILK, 3_400.0));
    }

    #[test]
    fn repeat_two_codes_alternating_count_once_each() {
        let mut repeat = Repeat::default();
        let mut accepted = Vec::new();
        for tick in 0..50_u32 {
            let code = if tick % 2 == 0 { MILK } else { BUTTER };
            if repeat.accept(code, f64::from(tick) * 200.0) {
                accepted.push(code);
            }
        }
        assert_eq!(accepted, [MILK, BUTTER]);
    }

    #[test]
    fn a_frame_refreshes_every_code_and_sends_the_first_new_one() {
        let mut repeat = Repeat::default();
        let frame = || vec![MILK.to_owned(), BUTTER.to_owned()];
        assert_eq!(repeat.first_new(frame(), 0.0).as_deref(), Some(MILK));
        // Le beurre n'a pas été envoyé : il passe au tour suivant, puis plus rien.
        assert_eq!(repeat.first_new(frame(), 200.0).as_deref(), Some(BUTTER));
        assert_eq!(repeat.first_new(frame(), 400.0), None);
        assert_eq!(repeat.first_new(vec![BUTTER.to_owned()], 600.0), None);
    }

    #[test]
    fn two_new_codes_in_one_frame_are_both_sent_on_successive_ticks() {
        let mut repeat = Repeat::default();
        let frame = || vec![MILK.to_owned(), BUTTER.to_owned()];
        let sent: Vec<_> = (0..5)
            .filter_map(|tick| repeat.first_new(frame(), f64::from(tick) * 200.0))
            .collect();
        assert_eq!(sent, [MILK, BUTTER]);
    }

    #[test]
    fn pause_counts_as_presence() {
        let mut repeat = Repeat::default();
        let frame = || vec![MILK.to_owned(), BUTTER.to_owned()];
        assert_eq!(repeat.first_new(frame(), 0.0).as_deref(), Some(MILK));
        assert_eq!(repeat.first_new(frame(), 200.0).as_deref(), Some(BUTTER));
        repeat.resume(20_000.0);
        assert_eq!(repeat.first_new(frame(), 20_200.0), None);
        // Absents plus de 3 s après la reprise : de nouveau comptés.
        assert_eq!(repeat.first_new(vec![], 23_300.0), None);
        assert_eq!(repeat.first_new(frame(), 23_400.0).as_deref(), Some(MILK));
    }

    #[test]
    fn lookup_message_matches_the_spec() {
        assert_eq!(
            lookup_message(LookupOutcome::NotFound),
            Some("Produit inconnu d'Open Food Facts")
        );
        assert_eq!(
            lookup_message(LookupOutcome::Unavailable),
            Some("Recherche impossible pour l'instant")
        );
        assert_eq!(lookup_message(LookupOutcome::Found), None);
    }

    #[test]
    fn upc_e_detection_is_expanded() {
        assert_eq!(
            code_from_detection("01234565", "upc_e").as_deref(),
            Some("0012345000065")
        );
        assert_eq!(
            code_from_detection("036000291452", "upc_a").as_deref(),
            Some("0036000291452")
        );
        assert_eq!(
            code_from_detection("96385074", "ean_8").as_deref(),
            Some("96385074")
        );
        assert_eq!(code_from_detection(MILK, "ean_13").as_deref(), Some(MILK));
    }

    #[test]
    fn unknown_format_is_ignored() {
        assert_eq!(code_from_detection(MILK, "qr_code"), None);
        assert_eq!(code_from_detection(MILK, ""), None);
    }

    #[test]
    fn bad_check_digit_is_ignored() {
        assert_eq!(code_from_detection("3017620422004", "ean_13"), None);
        assert_eq!(code_from_detection("01234566", "upc_e"), None);
    }

    #[test]
    fn pack_is_kept_only_in_the_suggested_unit() {
        assert_eq!(
            pack_for(Some("g"), Some("500"), "g").as_deref(),
            Some("500")
        );
        assert_eq!(pack_for(Some("g"), Some("500"), "pc"), None);
        assert_eq!(pack_for(None, Some("500"), "g"), None);
        assert_eq!(pack_for(Some("g"), None, "g"), None);
        assert_eq!(pack_for(None, None, "g"), None);
    }

    #[test]
    fn undo_allowed_until_900_s_only() {
        assert!(can_undo(1_000.0, 1_000.0, 900));
        assert!(can_undo(1_000.0, 901_000.0, 900));
        assert!(!can_undo(1_000.0, 901_001.0, 900));
        assert!(!can_undo(1_000.0, 500.0, 900), "horloge revenue en arrière");
        assert!(!can_undo(1_000.0, 1_000.0, 0));
    }
}
