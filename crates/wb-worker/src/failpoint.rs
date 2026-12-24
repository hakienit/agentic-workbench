//! Test-only switches (docs/specs/WB-010-tasks-c.md section 12, choice 2): arguments of `run`.
//! Without the feature `failpoints` there are none, so an argument is unknown and the names are not
//! in the binary.

#[cfg(all(feature = "failpoints", not(debug_assertions)))]
compile_error!("the failpoints feature is for debug and test builds only");

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Switches {
    /// Items 2 to 6 of the self-check are left out. Only a daemon that skips the isolation sends
    /// it; the launcher never passes it on.
    pub skip_self_check: bool,
    pub keep_dumpable: bool,
    pub no_own_filter: bool,
}

/// What may follow `run` and its id. `None`: an argument that is unknown, or given twice.
#[cfg(feature = "failpoints")]
pub fn switches(args: &[Option<&str>]) -> Option<Switches> {
    let mut found = Switches::default();
    for arg in args {
        let switch = match (*arg)? {
            "--failpoint-skip-self-check" => &mut found.skip_self_check,
            "--failpoint-keep-dumpable" => &mut found.keep_dumpable,
            "--failpoint-no-filter" => &mut found.no_own_filter,
            _ => return None,
        };
        if std::mem::replace(switch, true) {
            return None;
        }
    }
    Some(found)
}

/// A normal build knows no switch.
#[cfg(not(feature = "failpoints"))]
pub fn switches(args: &[Option<&str>]) -> Option<Switches> {
    args.is_empty().then(Switches::default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_switch_is_known_only_in_the_test_build() {
        assert_eq!(switches(&[]), Some(Switches::default()));
        for switch in [
            "--failpoint-skip-self-check",
            "--failpoint-keep-dumpable",
            "--failpoint-no-filter",
        ] {
            let one = switches(&[Some(switch)]);
            assert_eq!(one.is_some(), cfg!(feature = "failpoints"), "{switch}");
            assert_ne!(one, Some(Switches::default()), "{switch}");
            assert_eq!(switches(&[Some(switch), Some(switch)]), None, "{switch}");
        }
        for other in [Some("--failpoint-other"), Some(""), None] {
            assert_eq!(switches(&[other]), None, "{other:?}");
        }
    }
}
