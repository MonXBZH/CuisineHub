//! Logique métier pure de `CuisineHub`, sans base de données ni réseau.
//!
//! Partagée par le serveur du hub, l'interface (WebAssembly) et l'appli tickets Android.
//! Les fonctions reçoivent la date du jour en paramètre : aucune ne lit l'horloge.
//!
//! - [`Stock`], [`Catalog`] : ce qu'il y a dans la cuisine ;
//! - [`check`], [`Availability`] : ce qu'on peut cuisiner ;
//! - [`allocate`], [`shopping`] : planning de la semaine et liste de courses ;
//! - [`leclerc`], [`parse_ticket`], [`import_ticket`] : tickets de caisse ;
//! - [`Barcode`], [`suggest`] : codes-barres et fiches pré-remplies par Open Food Facts ;
//! - [`QuickCards`] : cartes d'ajout rapide ;
//! - [`check_machine`] : règles de sécurité du robot ;
//! - [`lidl`] : conversion des recettes officielles Monsieur Cuisine ;
//! - [`news`] : le journal des versions, lu dans `CHANGELOG.md`.

mod cards;
mod catalog;
mod feasibility;
mod ids;
pub mod leclerc;
pub mod lidl;
mod machine;
pub mod news;
mod planning;
mod quantity;
mod receipt;
mod recipe;
mod scan;
mod shopping;
mod stock;
mod text;

pub use cards::{DuplicateCard, OnDuplicate, QuickCard, QuickCards, StepDirection, card_step};
pub use catalog::{AISLES, Catalog, Product, is_aisle};
pub use feasibility::{Availability, Feasibility, NeedStatus, check};
pub use ids::{CardId, PlanEntryId, ProductId, RecipeId, TicketId};
pub use machine::{
    MachineIssue, MachineSetting, Program, TEMPERATURES, UnknownProgram, check_machine,
};
pub use planning::{
    ExtraItem, NeedUse, PlanEntry, PlannedNeed, ShoppingItem, Slot, allocate, plan_needs, shopping,
};
pub use quantity::{Amount, AmountError, Qty, QtyDisplay, Unit, amount_for, parse_amount};
pub use receipt::{
    Aliases, ImportOutcome, ImportedTickets, LabelMatch, ReviewLine, ReviewedLine, Ticket,
    TicketLine, import_ticket, match_label, parse_ticket, qty_from_label,
};
pub use recipe::{
    Ingredient, Need, Provenance, Recipe, Recipes, Source, Step, TrackedAmount, Visibility,
};
pub use scan::{Barcode, BarcodeError, Suggestion, aisle_for, pack_from_text, suggest};
pub use shopping::{
    ListEntry, NeedSource, PendingNeed, adjust_step, shopping_list, shopping_list_adjusted,
};
pub use stock::{Stock, StockEntry};
pub use text::normalize;
