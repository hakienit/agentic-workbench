//! Test-only switches (docs/specs/WB-008-tasks.md 2.2), compiled only with the feature
//! `failpoints`. Part A reads no `WB_TEST_*` variable; the guard is here first, so that no later
//! read can reach a release build.

#[cfg(all(feature = "failpoints", not(debug_assertions)))]
compile_error!("the failpoints feature is for debug and test builds only");
