//! The member detail page: one entry per section, loaded from the module that owns it. The consumer
//! traits are in `search_users.rs`.

use std::collections::BTreeMap;

use serde_json::Value;

/// The detail page: one entry per section, by section name.
#[derive(Debug, Clone, PartialEq)]
pub struct UserDetail {
    pub id: String,
    pub sections: BTreeMap<String, Value>,
}
