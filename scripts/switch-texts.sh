# shellcheck shell=bash
# The texts that only a test build (feature `failpoints`) holds. Sourced by scripts/check.sh (debug builds) and
# scripts/check-extra.sh release (release builds): one list, so the two searches never differ.
#
#   switch_texts <binary>     the texts that the normal build must not hold: the search fails on a hit
#   switch_controls <binary>  the texts that the failpoints build is known to hold: the search must find each one
#                             there, or it proves nothing
#
# A new switch, fault name or WB_TEST_ variable in the source of a binary goes here in the same change. The launcher
# faults of WB-010 part C are the FAULT_FLAGS of crates/wb-daemon/src/sandbox/mod.rs: add each new flag there to
# the list of wb-daemon below, in the same change. wb-server holds no switch of the worker: its own control texts are
# the two names it has, and --failpoint- is searched there without a control.
switch_texts() {
  case "$1" in
    wb-server) printf '%s\n' WB_TEST_ WB_FAILPOINTS --failpoint- ;;
    wb-daemon)
      printf '%s\n' WB_TEST_ WB_FAILPOINTS --failpoint- 'isolation is off (test build)' \
        --failpoint-skip-self-check --failpoint-keep-dumpable --failpoint-no-filter \
        daemon.renew_discard daemon.after_exit_handled daemon.crash_in_workspace_prep \
        --failpoint-no-net-namespace --failpoint-writable-outside --failpoint-keep-capabilities \
        --failpoint-no-launcher-filter --failpoint-drop-deny --failpoint-landlock-abi-2 \
        --failpoint-worker-keep-dumpable --failpoint-worker-no-filter
      ;;
    wb-worker) printf '%s\n' --failpoint-skip-self-check --failpoint-keep-dumpable --failpoint-no-filter --failpoint- ;;
    *) echo "switch-texts: unknown binary $1" >&2; return 1 ;;
  esac
}
switch_controls() {
  case "$1" in
    wb-server) printf '%s\n' WB_TEST_ WB_FAILPOINTS ;;
    *) switch_texts "$1" ;;
  esac
}
