//! Valeur sensible dont l'affichage est toujours masqué.

use std::fmt;

use zeroize::Zeroizing;

/// Texte secret (identifiant, empreinte) : `Debug` et `Display` n'en montrent rien, la mémoire est effacée à la libération quand c'est possible
/// (la valeur d'origine, si l'appelant la garde, n'est pas effacée).
#[derive(Clone)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    /// Enveloppe une valeur sensible.
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(Zeroizing::new(value.into()))
    }

    /// Accès explicite à la valeur ; à n'utiliser que pour la comparer ou la hacher.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[masqué]")
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[masqué]")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_and_display_are_masked_but_expose_works() {
        let s = Secret::new("hunter2");
        assert_eq!(format!("{s:?}"), "[masqué]");
        assert_eq!(s.to_string(), "[masqué]");
        assert_eq!(s.expose(), "hunter2");
    }
}
