//! Input checks a schema cannot express. Each returns a bool; the caller refuses with its own
//! error code.

use validator::ValidateEmail;

/// Trims and lower-cases an address.
pub fn normalize_email(s: &str) -> String {
    s.trim().to_lowercase()
}

/// A plain address (no display name), at most 254 characters.
pub fn email(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 254
        && !s.chars().any(|c| c.is_whitespace() || c == '<' || c == '>')
        && s.validate_email()
}

/// A phone number in E.164 form (`+84901234567`).
pub fn e164(s: &str) -> bool {
    let Some(digits) = s.strip_prefix('+') else {
        return false;
    };
    (7..=15).contains(&digits.len())
        && digits.bytes().all(|b| b.is_ascii_digit())
        && !digits.starts_with('0')
}

/// A `MAJOR.MINOR.PATCH` app version.
pub fn version(s: &str) -> bool {
    let mut parts = s.split('.');
    let ok =
        |p: Option<&str>| p.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    ok(parts.next()) && ok(parts.next()) && ok(parts.next()) && parts.next().is_none()
}

/// Whether `v` is one of the allowed values.
pub fn one_of<T: PartialEq>(v: &T, allowed: &[T]) -> bool {
    allowed.contains(v)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn validators() {
        for ok in ["a@b.co", "user.name+tag@example.com", "x@sub.example.org"] {
            assert!(email(ok), "{ok}");
        }
        for bad in [
            "",
            "plain",
            "a@",
            "@b.co",
            "a b@c.co",
            "Name <a@b.co>",
            "a@b.co ",
        ] {
            assert!(!email(bad), "{bad:?}");
        }
        assert!(!email(&format!("{}@example.com", "a".repeat(250))));
        assert_eq!(normalize_email("  Foo@Bar.COM "), "foo@bar.com");

        for ok in ["+84901234567", "+14155552671", "+1234567"] {
            assert!(e164(ok), "{ok}");
        }
        for bad in [
            "84901234567",
            "+0123456789",
            "+123456",
            "+1234567890123456",
            "+84 901234567",
            "+84a01234567",
            "+",
            "",
        ] {
            assert!(!e164(bad), "{bad:?}");
        }

        for ok in ["1.0.0", "10.20.30", "0.0.1"] {
            assert!(version(ok), "{ok}");
        }
        for bad in [
            "1.0",
            "1.0.0.0",
            "1..0",
            "a.b.c",
            "",
            "1.0.0-beta",
            "v1.0.0",
        ] {
            assert!(!version(bad), "{bad:?}");
        }
        assert!(one_of(&"a", &["a", "b"]));
        assert!(!one_of(&"c", &["a", "b"]));
    }
}
