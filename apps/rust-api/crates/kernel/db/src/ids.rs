//! Id lists bound as typed `uuid[]`.

use sqlx::types::Uuid;

/// The ids of `ids` that parse as a UUID, to bind as `$n::uuid[]` against a bare uuid column
/// (`user_id = ANY($1::uuid[])`), which its btree index serves; `col::text = ANY($1)` cannot use
/// it. A string that is not a UUID matches no row, so it is dropped instead of failing the cast.
pub fn uuids(ids: &[String]) -> Vec<Uuid> {
    ids.iter().filter_map(|s| Uuid::parse_str(s).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_uuids() {
        let a = "019a6777-07d3-7965-850b-533c7eb32c2b".to_owned();
        let got = uuids(&[a.clone(), "nope".to_owned(), String::new()]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].to_string(), a);
    }
}
