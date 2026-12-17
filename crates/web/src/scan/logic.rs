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

/// Anti-doublon : dernière lecture et son heure (ms).
#[derive(Debug, Default)]
pub struct Repeat {
    last: Option<(String, f64)>,
}

impl Repeat {
    /// Vrai si la lecture compte : autre code, ou même code absent depuis 3 s au moins. Chaque
    /// lecture remet l'horloge à l'heure, si bien qu'un code tenu longtemps ne compte qu'une fois.
    pub fn accept(&mut self, code: &str, now_ms: f64) -> bool {
        let repeated = self
            .last
            .as_ref()
            .is_some_and(|(last, at)| last == code && now_ms - at < REPEAT_MS);
        self.last = Some((code.to_owned(), now_ms));
        !repeated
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
        assert!(repeat.accept("96385074", 200.0));
        // Le lait revient : la dernière lecture était un autre code.
        assert!(repeat.accept(MILK, 400.0));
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
