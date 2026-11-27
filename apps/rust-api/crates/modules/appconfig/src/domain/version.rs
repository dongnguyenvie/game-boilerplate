/// The `major.minor.patch` prefix of `v` (after trimming), any suffix ignored.
fn parse(v: &str) -> Option<[u64; 3]> {
    let mut rest = v.trim();
    let mut out = [0u64; 3];
    for (i, part) in out.iter_mut().enumerate() {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        *part = rest[..digits].parse().unwrap_or(u64::MAX);
        rest = &rest[digits..];
        if i < 2 {
            rest = rest.strip_prefix('.')?;
        }
    }
    Some(out)
}

/// Whether `version` is strictly below `target`, ignoring any suffix. An unparsable side
/// never counts as outdated (fail-open).
pub fn is_below(version: &str, target: Option<&str>) -> bool {
    let Some(target) = target else { return false };
    match (parse(version), parse(target)) {
        (Some(a), Some(b)) => a < b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::is_below;

    #[test]
    fn is_below_cases() {
        assert!(is_below("1.2.3", Some("1.2.4")));
        assert!(is_below("1.9.9", Some("1.10.0")));
        assert!(!is_below("1.10.0", Some("1.9.9")));
        assert!(!is_below("1.2.3", Some("1.2.3")));
        // A suffix is ignored.
        assert!(!is_below("1.2.3-beta.1", Some("1.2.3")));
        assert!(is_below("1.2.3-beta.1", Some("1.2.4")));
        assert!(is_below(" 1.0.0 ", Some("1.0.1")));
        // Fails open on junk, a short version or no target.
        assert!(!is_below("abc", Some("1.0.0")));
        assert!(!is_below("", Some("1.0.0")));
        assert!(!is_below("1.2", Some("1.2.3")));
        assert!(!is_below("1.0.0", Some("x.y.z")));
        assert!(!is_below("1.0.0", None));
    }
}
