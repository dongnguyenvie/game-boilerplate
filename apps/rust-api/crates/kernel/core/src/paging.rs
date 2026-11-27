//! Cursor (keyset) pages of every list: `first` + `after` in, `{ data, pageInfo }` out.
//! Fetch `size + 1` rows ([`PageInput::fetch_limit`]) and hand them to [`build`]; the extra row
//! only sets `hasNextPage`.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::error::AppError;

/// Page size when `first` is absent or not positive.
pub const DEFAULT_FIRST: usize = 20;
/// Largest page size; a bigger `first` is clamped.
pub const MAX_FIRST: usize = 100;

/// Query parameters of a paged operation.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PageInput {
    /// Page size (1..=100, default 20).
    #[serde(default)]
    pub first: i64,
    /// `endCursor` of the previous page.
    #[serde(default)]
    pub after: Option<String>,
}

impl PageInput {
    /// `first` within its limits.
    pub fn size(&self) -> usize {
        match usize::try_from(self.first) {
            Ok(0) | Err(_) => DEFAULT_FIRST,
            Ok(n) => n.min(MAX_FIRST),
        }
    }

    /// The row limit to query with: `size + 1`.
    pub fn fetch_limit(&self) -> usize {
        self.size() + 1
    }

    /// The `after` cursor when present and not empty.
    pub fn after(&self) -> Option<&str> {
        self.after.as_deref().filter(|a| !a.is_empty())
    }
}

/// The cursor state of a page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageInfo {
    /// Whether more rows follow.
    pub has_next_page: bool,
    /// Whether the page was requested with an `after` cursor.
    pub has_previous_page: bool,
    /// Cursor of the first row, `null` on an empty page.
    pub start_cursor: Option<String>,
    /// Cursor of the last row, `null` on an empty page.
    pub end_cursor: Option<String>,
}

/// The body of a paged operation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Page<T> {
    /// The rows.
    pub data: Vec<T>,
    /// The cursor state.
    pub page_info: PageInfo,
}

/// Turns a keyset payload into an opaque cursor (base64url JSON). Clients never parse it.
pub fn encode<C: Serialize>(payload: &C) -> Result<String, AppError> {
    let raw = serde_json::to_vec(payload).map_err(AppError::internal)?;
    Ok(URL_SAFE_NO_PAD.encode(raw))
}

/// Reads a cursor, or refuses with 400 `INVALID_CURSOR`.
pub fn decode<C: DeserializeOwned>(cursor: &str) -> Result<C, AppError> {
    URL_SAFE_NO_PAD
        .decode(cursor)
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .ok_or_else(|| AppError::bad_request(codes::INVALID_CURSOR, ""))
}

/// Makes a page from rows fetched with limit `size + 1`: the extra row, if any, is dropped and
/// sets `hasNextPage`. `cursor_of` gives the keyset payload of a row.
pub fn build<T, C: Serialize>(
    mut rows: Vec<T>,
    input: &PageInput,
    cursor_of: impl Fn(&T) -> C,
) -> Result<Page<T>, AppError> {
    let size = input.size();
    let has_next_page = rows.len() > size;
    rows.truncate(size);
    let (start_cursor, end_cursor) = match (rows.first(), rows.last()) {
        (Some(first), Some(last)) => (
            Some(encode(&cursor_of(first))?),
            Some(encode(&cursor_of(last))?),
        ),
        _ => (None, None),
    };
    Ok(Page {
        data: rows,
        page_info: PageInfo {
            has_next_page,
            has_previous_page: input.after().is_some(),
            start_cursor,
            end_cursor,
        },
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    fn input(first: i64, after: Option<&str>) -> PageInput {
        PageInput {
            first,
            after: after.map(str::to_owned),
        }
    }

    #[test]
    fn page_size_bounds() {
        assert_eq!(input(0, None).size(), 20);
        assert_eq!(input(-5, None).size(), 20);
        assert_eq!(input(1, None).size(), 1);
        assert_eq!(input(100, None).size(), 100);
        assert_eq!(input(101, None).size(), 100);
        assert_eq!(input(i64::MAX, None).size(), 100);
        assert_eq!(input(10, None).fetch_limit(), 11);
        assert_eq!(input(0, None).fetch_limit(), 21);
        assert_eq!(input(0, Some("")).after(), None);
        assert_eq!(input(0, Some("x")).after(), Some("x"));
    }

    #[test]
    fn build_page() {
        let cursor = |n: &u32| serde_json::json!({ "id": n });
        let page = build(vec![1u32, 2, 3], &input(2, None), cursor).unwrap();
        assert_eq!(page.data, vec![1, 2]);
        assert!(page.page_info.has_next_page);
        assert!(!page.page_info.has_previous_page);
        let start: serde_json::Value =
            decode(page.page_info.start_cursor.as_deref().unwrap()).unwrap();
        let end: serde_json::Value = decode(page.page_info.end_cursor.as_deref().unwrap()).unwrap();
        assert_eq!(start["id"], 1);
        assert_eq!(end["id"], 2);

        let page = build(vec![1u32, 2], &input(2, Some("c")), cursor).unwrap();
        assert_eq!(page.data.len(), 2);
        assert!(!page.page_info.has_next_page);
        assert!(page.page_info.has_previous_page);

        let page = build(Vec::<u32>::new(), &input(2, None), cursor).unwrap();
        assert!(page.data.is_empty());
        assert_eq!(page.page_info.start_cursor, None);
        assert_eq!(page.page_info.end_cursor, None);
        let json = serde_json::to_value(&page).unwrap();
        assert!(json["pageInfo"]["startCursor"].is_null());
        assert_eq!(json["pageInfo"]["hasNextPage"], false);
    }

    #[test]
    fn cursor_round_trip() {
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        struct K {
            id: String,
            n: i32,
        }
        let k = K {
            id: "abc".into(),
            n: 7,
        };
        let c = encode(&k).unwrap();
        assert!(!c.contains('=') && !c.contains('+') && !c.contains('/'));
        assert_eq!(decode::<K>(&c).unwrap(), k);

        let bad_b64 = decode::<K>("!!!not base64!!!").unwrap_err();
        assert_eq!(bad_b64.status(), 400);
        assert_eq!(bad_b64.code(), codes::INVALID_CURSOR);
        let bad_json = decode::<K>(&URL_SAFE_NO_PAD.encode(b"nope")).unwrap_err();
        assert_eq!(bad_json.code(), codes::INVALID_CURSOR);
        let wrong_shape = decode::<K>(&URL_SAFE_NO_PAD.encode(b"{\"x\":1}")).unwrap_err();
        assert_eq!(wrong_shape.code(), codes::INVALID_CURSOR);
    }
}
