//! The plain `{ ok }` acknowledgement several modules answer: one schema, so the contract names it
//! once.

use serde::Serialize;
use utoipa::ToSchema;

// A plain acknowledgement.
#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct OkOutputBody {
    ok: bool,
}

impl OkOutputBody {
    pub fn new(ok: bool) -> Self {
        Self { ok }
    }
}

// The `{ ok }` acknowledgement named `OKOutputBody` (push tokens, marketing unsubscribe, campaign
// test send): a second schema beside `OkOutputBody`, kept so the contract matches.
#[derive(Debug, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = OKOutputBody)]
pub struct OkAckOutputBody {
    ok: bool,
}

impl OkAckOutputBody {
    pub fn new(ok: bool) -> Self {
        Self { ok }
    }
}
