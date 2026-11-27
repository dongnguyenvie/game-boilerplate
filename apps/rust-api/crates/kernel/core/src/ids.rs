//! Row ids: UUID v7 (time-sortable), generated in Rust, never by the database. Ordering
//! by id is chronological, so an id is a stable keyset cursor.

use uuid::Uuid;

/// A new UUID v7.
pub fn new() -> Uuid {
    Uuid::now_v7()
}

/// A new UUID v7 as its canonical string.
pub fn new_string() -> String {
    new().to_string()
}

/// Whether `s` parses as a UUID.
pub fn valid(s: &str) -> bool {
    Uuid::parse_str(s).is_ok()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn v7_ids() {
        let a = new();
        assert_eq!(a.get_version_num(), 7);
        assert!(valid(&a.to_string()));
        let s = new_string();
        assert_eq!(s.len(), 36);
        assert!(valid(&s));
        assert!(!valid("not-a-uuid"));
        assert!(!valid(""));
        let ids: Vec<String> = (0..50)
            .map(|_| {
                std::thread::sleep(std::time::Duration::from_millis(1));
                new_string()
            })
            .collect();
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(ids, sorted, "v7 ids sort chronologically");
    }
}
