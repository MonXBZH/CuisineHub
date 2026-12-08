//! Écran de `CuisineHub` : Leptos côté navigateur, servi par le serveur derrière la session.
//! Aucune logique métier ici : l'écran affiche ce que l'API renvoie et envoie les actions.

mod app;

fn main() {
    leptos::mount::mount_to_body(app::App);
}
