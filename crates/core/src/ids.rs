//! Identifiants typés : impossible de passer un identifiant de recette là où on attend un produit.

use std::borrow::Borrow;
use std::fmt;

use serde::{Deserialize, Serialize};

macro_rules! string_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            /// Crée un identifiant à partir de n'importe quelle chaîne.
            pub fn new(id: impl Into<String>) -> Self {
                Self(id.into())
            }

            /// L'identifiant sous forme de texte.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl From<&str> for $name {
            fn from(id: &str) -> Self {
                Self(id.to_owned())
            }
        }

        impl From<String> for $name {
            fn from(id: String) -> Self {
                Self(id)
            }
        }

        impl Borrow<str> for $name {
            fn borrow(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

string_id!(
    /// Produit du catalogue (« pdt », « `lait_coco` »…).
    ProductId
);
string_id!(
    /// Recette (« veloute-potiron », « lidl-756774 »…).
    RecipeId
);
string_id!(
    /// Entrée du planning de la semaine.
    PlanEntryId
);
string_id!(
    /// Carte d'ajout rapide.
    CardId
);
string_id!(
    /// Ticket de caisse (identifiant unique : garantit l'import idempotent).
    TicketId
);
