//! Normalisation de texte, partagée par la lecture des tickets et l'import des recettes.

use unicode_normalization::UnicodeNormalization;

/// Mots d'au moins cette longueur comptent dans les rapprochements (« DE », « AU » sont ignorés).
pub(crate) const MIN_WORD_LEN: usize = 3;

/// Majuscules ASCII sans accents ni ponctuation, espaces simples :
/// « Crème fraîche, épaisse » → « CREME FRAICHE EPAISSE », « Œuf » → « OEUF ».
#[must_use]
pub fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.to_uppercase().nfd() {
        match c {
            // Diacritiques combinants (accents séparés de leur lettre par la décomposition NFD).
            '\u{0300}'..='\u{036F}' => {}
            'Œ' => out.push_str("OE"),
            'Æ' => out.push_str("AE"),
            'A'..='Z' | '0'..='9' => out.push(c),
            _ => out.push(' '),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Mots significatifs d'un texte déjà normalisé.
pub(crate) fn significant_words(normalized: &str) -> impl Iterator<Item = &str> {
    normalized.split(' ').filter(|w| w.len() >= MIN_WORD_LEN)
}

/// Deux mots se rapprochent si l'un commence par l'autre (« CHAMP » ↔ « CHAMPIGNON »).
pub(crate) fn prefix_match(a: &str, b: &str) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_accents_punctuation_and_extra_spaces() {
        assert_eq!(
            normalize("  Crème   fraîche, épaisse! "),
            "CREME FRAICHE EPAISSE"
        );
        assert_eq!(normalize("LAIT 1/2 ÉCR."), "LAIT 1 2 ECR");
    }

    #[test]
    fn expands_ligatures() {
        assert_eq!(normalize("Œuf"), "OEUF");
        assert_eq!(normalize("bœuf"), "BOEUF");
        assert_eq!(normalize("ex æquo"), "EX AEQUO");
    }

    #[test]
    fn empty_input_gives_empty_output() {
        assert_eq!(normalize(""), "");
        assert_eq!(normalize("--"), "");
    }

    #[test]
    fn prefix_match_is_symmetric() {
        assert!(prefix_match("CHAMP", "CHAMPIGNON"));
        assert!(prefix_match("CHAMPIGNON", "CHAMP"));
        assert!(!prefix_match("SAUMON", "LARDONS"));
    }
}
