//! Règles du scan côté écran, sans navigateur (testées sur l'hôte) : code lu par la caméra,
//! anti-doublon de 3 s, délai d'annulation.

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

    /// Lectures d'une image : toutes remettent leur horloge à l'heure ; le premier code qui
    /// compte est rendu (un seul envoi par image).
    pub fn first_new(&mut self, codes: Vec<String>, now_ms: f64) -> Option<String> {
        let mut first = None;
        for code in codes {
            if self.accept(&code, now_ms) && first.is_none() {
                first = Some(code);
            }
        }
        first
    }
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
        // Le beurre a été vu dans la même image : il ne compte pas au tour suivant.
        assert_eq!(repeat.first_new(frame(), 200.0), None);
        assert_eq!(repeat.first_new(vec![BUTTER.to_owned()], 400.0), None);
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
    fn undo_allowed_until_900_s_only() {
        assert!(can_undo(1_000.0, 1_000.0, 900));
        assert!(can_undo(1_000.0, 901_000.0, 900));
        assert!(!can_undo(1_000.0, 901_001.0, 900));
        assert!(!can_undo(1_000.0, 500.0, 900), "horloge revenue en arrière");
        assert!(!can_undo(1_000.0, 1_000.0, 0));
    }
}
