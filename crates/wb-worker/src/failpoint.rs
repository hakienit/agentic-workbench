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
    // The names stay in an optimized build as texts: the search of a release build for them
    // (scripts/switch-texts.sh) proves their absence only if it finds them where they are. Without
    // `black_box` they are compared as numbers.
    const NAMES: [&str; 3] = [
        "--failpoint-skip-self-check",
        "--failpoint-keep-dumpable",
        "--failpoint-no-filter",
    ];
    let names = std::hint::black_box(&NAMES);
    let mut given = [false; 3];
    for arg in args {
        let at = names.iter().position(|name| Some(*name) == *arg)?;
        if std::mem::replace(&mut given[at], true) {
            return None;
        }
    }
    let [skip_self_check, keep_dumpable, no_own_filter] = given;
    Some(Switches {
        skip_self_check,
        keep_dumpable,
        no_own_filter,
    })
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
