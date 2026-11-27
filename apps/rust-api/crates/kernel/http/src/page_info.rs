//! The `pageInfo` of every page: one schema, so the contract names it once and no module
//! repeats it (`check:schema-names`).

use rb_kernel_core::PageInfo;
use serde::Serialize;
use utoipa::ToSchema;

// The cursor state of a page.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schema(as = PageInfo)]
pub struct PageInfoBody {
    has_next_page: bool,
    has_previous_page: bool,
    #[schema(required = true)]
    start_cursor: Option<String>,
    #[schema(required = true)]
    end_cursor: Option<String>,
}

impl From<PageInfo> for PageInfoBody {
    fn from(p: PageInfo) -> Self {
        Self {
            has_next_page: p.has_next_page,
            has_previous_page: p.has_previous_page,
            start_cursor: p.start_cursor,
            end_cursor: p.end_cursor,
        }
    }
}
