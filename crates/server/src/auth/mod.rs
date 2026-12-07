//! Authentification du compte unique : identifiants issus de l'environnement.

mod credentials;
mod secret;
mod sessions;

pub use credentials::{
    Credentials, HASH_VAR, PASSWORD_VAR, PasswordSource, USER_VAR, hash_password,
};
pub use secret::Secret;
pub use sessions::{
    ABSOLUTE_SECS, SLIDING_SECS, SessionToken, TOUCH_EVERY_SECS, create, purge_expired,
    reset_if_credentials_changed, revoke, validate,
};
