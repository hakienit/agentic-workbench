# 0034: The credential relay has one TLS setup with roots from fixed system files; tests replace origin and roots, never the check

Status: proposed (2026-12-26). The security-reviewer reads it before the relay of WB-011 part D is built. Details ADR-0016 point 3.
Ticket: WB-011 (11-T-10, 11B-16, 11D-23, 11D-24)

Update 2026-12-28 (WB-011 part D: 11D-T0 and its security read, `docs/specs/WB-011-tasks-d.md`; the decision does not change, nothing is built). This makes point 5 stricter and names what point 2 and point 4 leave to a test:
- The source test forbids the word `ClientConfig` outside `enroll.rs` and `relay_tls.rs`, not only `ClientConfig::builder`.
- It also refuses `#[path`, a `cfg_attr` that holds `path =` (`#[cfg_attr(…, path = "…")]`) and `include!` in every file of `src/`, because each could bring in code that the test does not read. A `cfg_attr` without a path, as in `sandbox/mod.rs`, is allowed. One line is the exception: the one in `egress/hello.rs` that includes the test helper, compared as a whole, directly below `#[cfg(test)]`. That helper builds a real ClientHello with `rustls`; it is in `src/` on main, where the test would fail, and it moves to `crates/wb-daemon/tests/shared/`. The test does not skip `#[cfg(test)]` code.
- The seam replaces the list of point 2, so no test that uses the seam proves the list. A unit test compares the list with the four paths, and shows that the first file that exists decides.
- The expired certificate of point 5 is tested although 11D-23 does not name it.

## Context
- The relay sends the real key to the provider, so its TLS check decides who gets the key. ADR-0016 asks for the CA store of the system and a fixed origin.
- Tests need a fake upstream with a CA of its own.
- A normal daemon already contains a custom certificate verifier: `enroll` records the chain of the control plane before it trusts anything, and `connect` checks against the pinned CA (`enroll.rs`). A search of the binary for such code therefore proves nothing about the relay.
- Common crates for the system store follow `SSL_CERT_FILE` and `SSL_CERT_DIR`. The daemon has no such crate today.

## Decision
1. **One setup.** The new module `relay_tls.rs` of `wb-daemon` is the only place that builds the TLS client of the relay: `rustls` with its standard verifier (chain, expiry, host name, server purpose), no client certificate, no key log. The relay gets a finished connector and cannot change it. An error of the check ends the request; there is no second try with other settings.
2. **Roots.** The module reads the first file that exists of a fixed list: `/etc/ssl/certs/ca-certificates.crt`, `/etc/pki/tls/certs/ca-bundle.crt`, `/etc/ssl/ca-bundle.pem`, `/etc/ssl/cert.pem`. It parses them with what `rustls` brings, without a new dependency. It reads them for each execution, so an update of the system counts. No usable root: the execution is refused with `adapter_unavailable` before `FetchSecret`.
3. **No variable counts.** `SSL_CERT_FILE`, `SSL_CERT_DIR`, `SSLKEYLOGFILE` and the proxy variables have no effect on the relay. No configuration key replaces them. A company CA is added to the store of the system.
4. **The test seam.** `failpoint.rs` gives an optional structure with the host name, the socket address to call and, separately optional, a file with roots. It replaces origin and roots of point 2. It has no field that skips or weakens the check, and the same verifier runs. It exists only with `failpoints`. Its variables are `WB_TEST_RELAY_ORIGIN` and `WB_TEST_RELAY_CA_FILE`; the prefix `WB_TEST_` is already in `scripts/switch-texts.sh`.
5. **Three proofs, none enough alone:**
   - *The seam is absent:* CI-11 finds no `WB_TEST_` text in a release binary, and finds it in the `failpoints` build (control).
   - *The check cannot be skipped:* a source test in `crates/wb-daemon/tests/`, which reads every file of `src/`, fails when `danger`, `ServerCertVerifier`, `custom_certificate_verifier`, `with_verifier` or `KeyLog` stands in any file but `enroll.rs`, when `ClientConfig::builder` stands outside `enroll.rs` and `relay_tls.rs`, or when `relay_tls.rs` or the relay module names `enroll`. Its control: it finds the words in `enroll.rs`.
   - *The check works:* with the seam, an upstream with an unknown CA, a wrong host name or an expired certificate gets no request; with the right ones it gets exactly one. With only the origin replaced and `SSL_CERT_FILE` and `SSL_CERT_DIR` naming the test CA, it gets none.

## Consequences
- The words of the source test are also forbidden in comments of the other files. That is the price of a check without a parser. It stops accidents and careless changes, not an author who also changes the test; the security-reviewer reads every change of that test.
- A system that keeps its roots elsewhere needs one more path in the list, by a change of the code. macOS: `/etc/ssl/cert.pem` is not the Keychain; the relay on macOS is not in P0 and needs its own decision.
- The owner of a node can still change the system store. That owner is trusted for the node (08 §16).
- No revocation check. `rustls` is built here without TLS 1.2, so the provider must offer TLS 1.3: **not verified**, to be measured with the first real run.
- No migration, no contract change. Local and hosted behave the same.
- Reversible: another source of roots changes one function.

## Alternatives
- `rustls-native-certs` or `rustls-platform-verifier`: a new dependency, and the first follows the variables. Removing variables from the running process is unsafe in Rust.
- Roots compiled into the daemon: against ADR-0016, no company CA, and stale without an update.
- Only a search of the binary: cannot tell the verifier of the enrollment from one in the relay.
- A test switch that turns the check off: then no test proves the check.
