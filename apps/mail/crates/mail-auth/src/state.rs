use std::sync::Arc;

use mail_types::EmailSender;
use sqlx::PgPool;

use crate::{config::AuthConfig, keys::SigningKeys};

/// Everything the handlers need. Cheap to clone.
#[derive(Clone)]
pub struct AuthState {
    pub pool: PgPool,
    pub sender: Arc<dyn EmailSender>,
    pub keys: Arc<SigningKeys>,
    pub config: Arc<AuthConfig>,
}

impl AuthState {
    pub fn new(
        pool: PgPool,
        sender: Arc<dyn EmailSender>,
        keys: SigningKeys,
        config: AuthConfig,
    ) -> Self {
        Self {
            pool,
            sender,
            keys: Arc::new(keys),
            config: Arc::new(config),
        }
    }
}
