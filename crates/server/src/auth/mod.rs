//! Authentification du compte unique : identifiants issus de l'environnement.

mod client;
mod credentials;
mod guard;
mod limiter;
mod pages;
mod routes;
mod secret;
mod sessions;

pub use client::{ClientInfo, TrustedProxy, client_info, may_log_in, safe_next, same_origin};
pub use credentials::{
    Credentials, HASH_VAR, MIN_PASSWORD_CHARS, PASSWORD_VAR, PasswordSource, USER_VAR,
    check_password_length, hash_password,
};
pub use limiter::{Attempt, GLOBAL_MAX, LOCK, Limiter, PER_IP_MAX, WINDOW};
pub use secret::Secret;
pub use sessions::{
    ABSOLUTE_SECS, SLIDING_SECS, SessionToken, TOUCH_EVERY_SECS, create, create_replacing,
    prepare_sessions, purge_expired, reset_if_credentials_changed, revoke, validate,
};

pub use guard::unix_now;
pub use routes::{AuthState, routes};
