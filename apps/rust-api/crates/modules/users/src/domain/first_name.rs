//! The first-name rules.

use std::sync::LazyLock;

use rb_kernel_core::{AppError, codes};
use regex::Regex;
use unicode_normalization::UnicodeNormalization;

use super::{FIRST_NAME_MAX, errors::invalid_first_name};

static FIRST_NAME_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    #[allow(clippy::expect_used)]
    Regex::new(r"^[\p{L}\p{M}][\p{L}\p{M} '-]*$").expect("first name pattern")
});

/// The platform words that, followed by `:`, `@` or `-` and a handle, count as a social handle.
const SOCIAL_WORDS: &[&str] = &[
    "instagram",
    "insta",
    "ig",
    "snapchat",
    "snap",
    "sc",
    "tiktok",
    "telegram",
    "tele",
    "zalo",
    "facebook",
    "fb",
    "whatsapp",
    "wa",
    "line",
    "kakao",
    "wechat",
];

static SOCIAL_HANDLE: LazyLock<Regex> = LazyLock::new(|| {
    let re = format!(
        r"(^|[^a-z0-9])({}) ?[:@-] ?[a-z0-9._]+",
        SOCIAL_WORDS.join("|")
    );
    #[allow(clippy::expect_used)]
    Regex::new(&re).expect("social handle pattern")
});

static NON_SPACING_MARK: LazyLock<Regex> = LazyLock::new(|| {
    #[allow(clippy::expect_used)]
    Regex::new(r"\p{Mn}").expect("mark pattern")
});

/// 1–30 characters after trimming; letters, spaces, `-`, `'`; then the social-handle check.
pub fn clean_first_name(raw: &str) -> Result<String, AppError> {
    let joined = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let name: String = joined.nfc().collect();
    let n = name.chars().count();
    if !(1..=FIRST_NAME_MAX).contains(&n) || !FIRST_NAME_PATTERN.is_match(&name) {
        return Err(invalid_first_name());
    }
    if has_social_handle(&name) {
        return Err(
            AppError::bad_request(codes::TEXT_CONTACT_INFO, "text carries contact info")
                .with_extra("field", "firstName")
                .with_extra("rule", "SOCIAL_HANDLE"),
        );
    }
    Ok(name)
}

/// The part of the contact-info check a valid first name can break: the pattern above
/// leaves no digit, `@`, `.`, `:` or `/`, so only `<platform>-<handle>` remains.
fn has_social_handle(text: &str) -> bool {
    let lower: String = text.to_lowercase().nfkc().collect();
    let decomposed: String = lower.nfd().collect();
    let stripped = NON_SPACING_MARK.replace_all(&decomposed, "");
    let folded: String = stripped
        .chars()
        .map(|c| if c == 'đ' { 'd' } else { c })
        .collect();
    let spaced = folded.split_whitespace().collect::<Vec<_>>().join(" ");
    SOCIAL_HANDLE.is_match(&spaced)
}

#[cfg(test)]
mod tests {
    use super::clean_first_name;

    #[test]
    fn first_name_rules() {
        // trim and collapse inner whitespace
        assert_eq!(clean_first_name("  Anh   Minh ").unwrap(), "Anh Minh");
        // NFC: a decomposed "e" + acute comes back composed
        assert_eq!(clean_first_name("Re\u{301}my").unwrap(), "R\u{e9}my");
        assert_eq!(clean_first_name("Nguy\u{1ec5}n").unwrap(), "Nguy\u{1ec5}n");
        assert_eq!(
            clean_first_name("Mary-Jane O'Neil").unwrap(),
            "Mary-Jane O'Neil"
        );

        // 30 characters pass, 31 do not; empty and blank do not
        assert!(clean_first_name(&"a".repeat(30)).is_ok());
        assert!(clean_first_name(&"a".repeat(31)).is_err());
        assert!(clean_first_name("").is_err());
        assert!(clean_first_name("   ").is_err());

        // charset: letters first, no digits or symbols
        for bad in [
            "-Ann",
            "'Ann",
            " 1Ann",
            "Ann1",
            "A@nn",
            "Ann.",
            "Ann_x",
            "An/n",
            "\u{1f600}",
        ] {
            let e = clean_first_name(bad).unwrap_err();
            assert_eq!(e.status(), 400, "{bad}");
        }

        // a social handle is contact info
        for bad in [
            "insta - bob",
            "IG-bob",
            "fb @ jane",
            "zalo:bob",
            "Ann snap-ann",
        ] {
            let e = clean_first_name(bad);
            assert!(e.is_err(), "{bad}");
        }
        // a platform word alone, or inside a longer word, is a name
        assert!(clean_first_name("Line").is_ok());
        assert!(clean_first_name("Wanda").is_ok());
    }
}
