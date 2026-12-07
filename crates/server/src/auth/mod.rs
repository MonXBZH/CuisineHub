//! Authentification du compte unique : identifiants issus de l'environnement.

mod client;
mod credentials;
mod secret;
mod sessions;

pub use client::{ClientInfo, TrustedProxy, client_info, may_log_in, safe_next, same_origin};
pub use credentials::{
    Credentials, HASH_VAR, PASSWORD_VAR, PasswordSource, USER_VAR, hash_password,
};
pub use secret::Secret;
pub use sessions::{
    ABSOLUTE_SECS, SLIDING_SECS, SessionToken, TOUCH_EVERY_SECS, create, purge_expired,
    reset_if_credentials_changed, revoke, validate,
};
