use rb_kernel_core::AppError;

use super::UseCases;
use crate::domain::{Me, admin_not_found};

impl UseCases {
    /// Role and permissions of the signed-in account for the UI; the server checks every call
    /// regardless.
    pub async fn admin_me(&self, admin_id: &str) -> Result<Me, AppError> {
        match self.repo.account(self.db.conn(), admin_id).await? {
            Some(a) => Ok(Me::of(&a)),
            None => Err(admin_not_found()),
        }
    }
}
