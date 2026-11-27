//! What the chats module reads of a member.

use serde::{Deserialize, Serialize};

/// What the chats module reads of a member's account: the status that keeps a chat open,
/// the first name and locale shown in a chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMember {
    pub status: String,
    pub first_name: Option<String>,
    pub locale: String,
}
