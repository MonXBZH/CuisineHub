//! Écran de `CuisineHub` : Leptos côté navigateur, servi par le serveur derrière la session.
//! Aucune logique métier ici : l'écran affiche ce que l'API renvoie et envoie les actions.

// `Data` est un sac de signaux `Copy` (chacun n'est qu'un renvoi vers l'arène de Leptos) : il se
// passe par valeur partout, comme les propriétés d'un composant. Depuis qu'il porte la recherche
// des recettes, il dépasse de quelques octets le seuil de clippy, qui voudrait des `&Data` dans
// toute l'application — contre le sens du cadre, et sans rien gagner.
#![allow(
    clippy::large_types_passed_by_value,
    reason = "Data est un ensemble de signaux Copy, passé par valeur comme le veut Leptos"
)]

mod api;
mod app;
mod data;
mod events;
mod news;
mod recipes;
mod scan;
mod shopping;
mod stock;

fn main() {
    leptos::mount::mount_to_body(app::App);
}
