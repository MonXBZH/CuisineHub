//! Pages HTML rendues par le serveur (sans JavaScript ; leur CSS est servie par `/login.css`).

use axum::response::Html;

const STYLE: &str = "\
:root{color-scheme:dark}\
body{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;\
background:#14161a;color:#e8eaed;font:18px/1.4 system-ui,sans-serif}\
main{width:min(92vw,26rem);padding:1.5rem}\
h1{font-size:1.5rem;margin:0 0 1.25rem}\
label{display:block;margin:0 0 .35rem}\
input,button{box-sizing:border-box;width:100%;min-height:52px;margin:0 0 1rem;padding:0 .9rem;\
border-radius:10px;border:1px solid #3a3f47;background:#1f232a;color:inherit;font:inherit}\
button{background:#3b82f6;border-color:#3b82f6;font-weight:600;cursor:pointer}\
.error{background:#4a1f24;border:1px solid #8b3039;border-radius:10px;padding:.8rem .9rem;margin:0 0 1rem}";

/// `GET /login.css` : la feuille des pages du serveur.
pub async fn login_sheet() -> impl axum::response::IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "text/css; charset=utf-8")],
        STYLE,
    )
}

/// Échappe le texte inséré dans le HTML (contenu et attributs entre guillemets).
fn escape(raw: &str) -> String {
    raw.chars()
        .fold(String::with_capacity(raw.len()), |mut out, c| {
            match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\'' => out.push_str("&#39;"),
                c => out.push(c),
            }
            out
        })
}

fn layout(title: &str, body: &str) -> Html<String> {
    Html(format!(
        "<!doctype html><html lang=\"fr\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{title}</title><link rel=\"stylesheet\" href=\"/login.css\"></head><body><main>{body}</main></body></html>"
    ))
}

/// Page de connexion ; `error` est affiché tel quel (échappé), `next` part en champ caché.
pub fn login_page(error: Option<&str>, next: &str) -> Html<String> {
    let error = error.map_or_else(String::new, |e| {
        format!("<p class=\"error\" role=\"alert\">{}</p>", escape(e))
    });
    layout(
        "CuisineHub : connexion",
        &format!(
            "<h1>CuisineHub</h1>{error}\
             <form method=\"post\" action=\"/login\">\
             <label for=\"user\">Identifiant</label>\
             <input id=\"user\" name=\"user\" type=\"text\" autocomplete=\"username\" \
             autocapitalize=\"none\" required>\
             <label for=\"password\">Mot de passe</label>\
             <input id=\"password\" name=\"password\" type=\"password\" \
             autocomplete=\"current-password\" required>\
             <input type=\"hidden\" name=\"next\" value=\"{}\">\
             <button type=\"submit\">Se connecter</button></form>",
            escape(next)
        ),
    )
}

/// Page minimale affichée une fois connecté, en attendant l'interface.
pub fn home_page() -> Html<String> {
    layout(
        "CuisineHub",
        "<h1>Connecté</h1>\
         <form method=\"post\" action=\"/logout\">\
         <button type=\"submit\">Se déconnecter</button></form>",
    )
}
