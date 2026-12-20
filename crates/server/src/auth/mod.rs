//! Authentification du compte unique : identifiants issus de l'environnement.

mod client;
mod credentials;
mod guard;
mod known_clients;
mod limiter;
mod pages;
mod routes;
mod secret;
mod sessions;

pub use client::{ClientInfo, TrustedProxy, client_info, may_log_in, safe_next, same_origin};
pub use credentials::{
    Credentials, DEFAULT_USER, HASH_VAR, MIN_PASSWORD_CHARS, PASSWORD_VAR, PasswordSource,
    USER_VAR, check_password_length, clear_generated_password, hash_password,
};
pub use known_clients::load_known_clients;
pub use limiter::{
    Attempt, GLOBAL_MAX, KNOWN_KEYS_MAX, LOCK, Limiter, PER_IP_MAX, Refusal, WINDOW,
};
pub use secret::Secret;
pub use sessions::{
    ABSOLUTE_SECS, SLIDING_SECS, SessionToken, TOUCH_EVERY_SECS, create, create_replacing,
    prepare_sessions, purge_expired, reset_if_credentials_changed, revoke, validate,
};

pub(crate) use client::first_time;
pub(crate) use guard::session_token;
pub use guard::unix_now;
pub(crate) use routes::security_headers;
pub use routes::{AuthState, routes};
