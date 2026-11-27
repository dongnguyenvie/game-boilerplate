//! What the support module reads of a member.

use serde::{Deserialize, Serialize};

/// The account behind a signed-in support request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupportMember {
    /// `None` when the account has none.
    pub email: Option<String>,
    pub first_name: Option<String>,
}
