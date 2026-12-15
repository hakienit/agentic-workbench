//! Failpoints (docs/specs/WB-003-tasks.md 2.5). At M1: `store.audit_fail`, inside `audit::append`
//! before the insert. Without the `failpoints` feature `armed` is a constant `false`, and
//! `WB_FAILPOINTS` is never read.

#[cfg(feature = "failpoints")]
pub fn armed(name: &str) -> bool {
    use std::collections::HashSet;
    use std::sync::OnceLock;
    static ARMED: OnceLock<HashSet<String>> = OnceLock::new();
    ARMED
        .get_or_init(|| parse(&std::env::var("WB_FAILPOINTS").unwrap_or_default()))
        .contains(name)
}

#[cfg(not(feature = "failpoints"))]
pub const fn armed(_: &str) -> bool {
    false
}

/// Comma-separated names; blanks and empty items are dropped.
#[cfg(feature = "failpoints")]
fn parse(list: &str) -> std::collections::HashSet<String> {
    list.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

#[cfg(all(test, feature = "failpoints"))]
mod tests {
    #[test]
    fn parse_splits_trims_and_drops_empty() {
        let set = super::parse(" store.audit_fail, ,other,, ");
        assert_eq!(set.len(), 2);
        assert!(set.contains("store.audit_fail") && set.contains("other"));
    }
}

#[cfg(all(test, not(feature = "failpoints")))]
mod tests {
    #[test]
    fn nothing_is_armed_without_the_feature() {
        assert!(!super::armed("store.audit_fail"));
    }
}
