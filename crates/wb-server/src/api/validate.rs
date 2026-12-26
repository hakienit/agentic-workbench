//! Input validation of request fields (docs/specs/WB-003-tasks.md 2.12). Pure, no IO. Every
//! refusal is a 400 `input.invalid` with the field named and a fixed message.

use std::str::FromStr;

use wb_domain::entity::MemberRole;

use crate::api::error::ApiError;

const NAME_MAX_CHARS: usize = 200;
const DESCRIPTION_MAX_CHARS: usize = 2000;
const SLUG_MAX_BYTES: usize = 63; // 1 first letter + up to 62 more
const EMAIL_MIN_BYTES: usize = 3;
const EMAIL_MAX_BYTES: usize = 254;
const URL_MAX_BYTES: usize = 2048;
const PROMPT_MAX_BYTES: usize = 32 * 1024;

/// Directional and bidi marks of `docs/p0/08` section 3 (`abs-path`): U+200E, U+200F,
/// U+202A to U+202E, U+2066 to U+2069.
fn is_bidi(c: char) -> bool {
    matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

fn is_plain_text(s: &str) -> bool {
    !s.chars().any(|c| c.is_control() || is_bidi(c))
}

/// `^[a-z][a-z0-9-]{0,62}$`.
pub fn slug(field: &'static str, s: &str) -> Result<(), ApiError> {
    let b = s.as_bytes();
    let ok = !b.is_empty()
        && b.len() <= SLUG_MAX_BYTES
        && b[0].is_ascii_lowercase()
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-');
    if ok {
        Ok(())
    } else {
        Err(ApiError::invalid(
            Some(field),
            "must start with a letter and hold at most 63 of a-z, 0-9 and -",
        ))
    }
}

/// 1 to 200 characters after trimming, no control and no bidi character. Returns the trimmed value.
pub fn name(field: &'static str, s: &str) -> Result<String, ApiError> {
    let t = s.trim();
    let n = t.chars().count();
    if (1..=NAME_MAX_CHARS).contains(&n) && is_plain_text(t) {
        Ok(t.to_owned())
    } else {
        Err(ApiError::invalid(
            Some(field),
            "must hold 1 to 200 characters, without control or direction characters",
        ))
    }
}

/// At most 2000 characters after trimming, same character rule as `name`; empty means none.
pub fn description(field: &'static str, s: &str) -> Result<Option<String>, ApiError> {
    let t = s.trim();
    if t.chars().count() <= DESCRIPTION_MAX_CHARS && is_plain_text(t) {
        Ok((!t.is_empty()).then(|| t.to_owned()))
    } else {
        Err(ApiError::invalid(
            Some(field),
            "must hold at most 2000 characters, without control or direction characters",
        ))
    }
}

/// 3 to 254 bytes, exactly one `@` with something on both sides, no whitespace, no control
/// character. The value is stored as given (the column is `citext`).
pub fn email(field: &'static str, s: &str) -> Result<(), ApiError> {
    let ok = (EMAIL_MIN_BYTES..=EMAIL_MAX_BYTES).contains(&s.len())
        && !s.chars().any(|c| c.is_whitespace() || c.is_control())
        && matches!(s.split_once('@'), Some((l, d)) if !l.is_empty() && !d.is_empty() && !d.contains('@'));
    if ok {
        Ok(())
    } else {
        Err(ApiError::invalid(Some(field), "must be an email address"))
    }
}

/// D29 (`wb_domain::command`, private there): absolute `https://`, host present (a bracketed host
/// needs its `]`), no user info, no query string and no fragment (a token must never travel in the
/// URL: docs/p0/08 section 8), no whitespace, control or bidi character, at most 2048 bytes.
pub fn repo_url(field: &'static str, s: &str) -> Result<(), ApiError> {
    let ok = s.len() <= URL_MAX_BYTES
        && is_plain_text(s)
        && !s.contains(char::is_whitespace)
        && !s.contains(['#', '?'])
        && s.strip_prefix("https://").is_some_and(|rest| {
            let authority = rest.split('/').next().unwrap_or("");
            let host = match authority.strip_prefix('[') {
                Some(v6) => v6.split_once(']').and_then(|(host, after)| {
                    (after.is_empty() || after.starts_with(':')).then_some(host)
                }),
                None => authority.split(':').next(),
            };
            host.is_some_and(|h| !h.is_empty()) && !authority.contains('@')
        });
    if ok {
        Ok(())
    } else {
        Err(ApiError::invalid(
            Some(field),
            "must be an https URL with a host, without user info, query or fragment",
        ))
    }
}

/// At most 32 KiB; the text is stored as given. A prompt template is multi-line, so line feed,
/// carriage return and tab pass; every other control character, a NUL (a column of type `text`
/// cannot hold it) and the bidi marks of `docs/p0/08` section 3 are refused.
pub fn prompt_template(field: &'static str, s: &str) -> Result<(), ApiError> {
    let ok = !s.trim().is_empty()
        && s.len() <= PROMPT_MAX_BYTES
        && !s
            .chars()
            .any(|c| (c.is_control() && !matches!(c, '\n' | '\r' | '\t')) || is_bidi(c));
    if ok {
        Ok(())
    } else {
        Err(ApiError::invalid(
            Some(field),
            "must hold 1 to 32768 bytes of text, without control or direction characters",
        ))
    }
}

/// One of the four role names, else 400 with `field` `role`.
pub fn role(s: &str) -> Result<MemberRole, ApiError> {
    MemberRole::from_str(s).map_err(|_| {
        ApiError::invalid(
            Some("role"),
            "must be admin, maintainer, operator or viewer",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field_of(e: ApiError) -> Option<String> {
        assert_eq!(e.status.as_u16(), 400);
        assert_eq!(e.code, "input.invalid");
        e.field
    }

    #[test]
    fn slug_accepts_the_pattern_and_refuses_the_rest() {
        let max = format!("a{}", "b".repeat(62));
        for ok in ["a", "acme", "a-b-1", "a--", max.as_str()] {
            assert!(slug("slug", ok).is_ok(), "{ok}");
        }
        let too_long = format!("a{}", "b".repeat(63));
        for bad in [
            "",
            "A",
            "1a",
            "-a",
            "a b",
            "a_b",
            "ab.c",
            "é",
            "a\n",
            too_long.as_str(),
        ] {
            assert_eq!(
                field_of(slug("slug", bad).unwrap_err()).as_deref(),
                Some("slug"),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn name_is_trimmed_and_bounded_in_characters() {
        assert_eq!(name("name", "  Acme é  ").unwrap(), "Acme é");
        assert!(name("name", &"é".repeat(200)).is_ok());
        for bad in [
            String::new(),
            "   ".into(),
            "é".repeat(201),
            "a\nb".into(),
            "a\u{0}b".into(),
            "a\u{7f}b".into(),
            "a\u{85}b".into(),
        ] {
            assert_eq!(
                field_of(name("name", &bad).unwrap_err()).as_deref(),
                Some("name"),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn name_refuses_every_bidi_character() {
        let bidi = [
            '\u{200E}', '\u{200F}', '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}', '\u{202E}',
            '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
        ];
        for c in bidi {
            assert!(name("name", &format!("a{c}b")).is_err(), "{:04x}", c as u32);
        }
        assert!(name("name", "a\u{200D}b").is_ok());
    }

    #[test]
    fn description_empty_is_none_and_bounded() {
        assert_eq!(description("description", " \t ").unwrap(), None);
        assert_eq!(
            description("description", " hi ").unwrap().as_deref(),
            Some("hi")
        );
        assert!(description("description", &"x".repeat(2000)).is_ok());
        assert!(description("description", &"x".repeat(2001)).is_err());
        assert!(description("description", "a\u{202E}b").is_err());
        assert!(description("description", "a\u{1}b").is_err());
    }

    #[test]
    fn email_rules() {
        let long_ok = format!("{}@b.c", "a".repeat(250));
        assert_eq!(long_ok.len(), 254);
        for ok in ["a@b", "ann@example.org", "a+b@x.io", long_ok.as_str()] {
            assert!(email("email", ok).is_ok(), "{ok}");
        }
        let too_long = format!("{}@b.cd", "a".repeat(251));
        for bad in [
            "",
            "ab",
            "a@",
            "@b",
            "a@@b",
            "a@b@c",
            "a b@c",
            "a@b\n",
            "a\u{0}@b",
            too_long.as_str(),
        ] {
            assert_eq!(
                field_of(email("email", bad).unwrap_err()).as_deref(),
                Some("email"),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn repo_url_follows_d29() {
        for ok in [
            "https://github.com/a/b.git",
            "https://h:8443/x",
            "https://[::1]/r",
            "https://[::1]:8443/r",
        ] {
            assert!(repo_url("repoUrl", ok).is_ok(), "{ok}");
        }
        let long = format!("https://h/{}", "a".repeat(2048));
        for bad in [
            "",
            "http://h/x",
            "ftp://h",
            "git@github.com:a/b",
            "https://",
            "https:///x",
            "https://u@h/x",
            "https://u:p@h/x",
            "https://h/x#f",
            "https://h/x?token=abc",
            "https://h?x",
            "https://h/ x",
            "https://h/\u{7}",
            "https://h/\u{202E}x",
            "https://h/\u{200F}",
            "https://[::1/r",
            "https://[/r",
            "https://[]/r",
            "https://[::1]x/r",
            "https://:8443/x",
            "https://[::1]@h/x",
            "//h/x",
            long.as_str(),
        ] {
            assert_eq!(
                field_of(repo_url("repoUrl", bad).unwrap_err()).as_deref(),
                Some("repoUrl"),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn repo_url_user_info_after_the_path_is_not_user_info() {
        assert!(repo_url("repoUrl", "https://h/a@b").is_ok());
    }

    #[test]
    fn prompt_template_takes_lines_and_refuses_control_nul_bidi_empty_and_long() {
        let max = "a".repeat(PROMPT_MAX_BYTES);
        for ok in ["Review {{repo}}.\n\tStep 1\r\n", "x", max.as_str()] {
            assert!(prompt_template("promptTemplate", ok).is_ok(), "{ok:?}");
        }
        let long = "a".repeat(PROMPT_MAX_BYTES + 1);
        for bad in [
            "",
            " \n\t ",
            "a\0b",
            "a\u{1b}[31m",
            "a\u{202E}b",
            "a\u{2066}b",
            long.as_str(),
        ] {
            assert_eq!(
                field_of(prompt_template("promptTemplate", bad).unwrap_err()).as_deref(),
                Some("promptTemplate"),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn role_is_one_of_the_four_names() {
        assert_eq!(role("admin").unwrap(), MemberRole::Admin);
        assert_eq!(role("viewer").unwrap(), MemberRole::Viewer);
        for bad in ["", "Admin", "owner", "admin "] {
            assert_eq!(
                field_of(role(bad).unwrap_err()).as_deref(),
                Some("role"),
                "{bad:?}"
            );
        }
    }
}
