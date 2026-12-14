# SP-03: tonic 0.14 TLS spike (throwaway)

Throwaway spike code, not product code, not a workspace member (own `[workspace]` in `Cargo.toml`).
Result note: `docs/p0/spikes/sp-03-tonic-tls.md`.

Needs only cargo/rustc (tested 1.99.0) and crates.io. No protoc: `build.rs` compiles `proto/spike.proto`
with `protox` and also embeds the descriptor used to generate the RPC allowlist.

```sh
cd spikes/sp-03-tonic-tls
cargo run --release            # all questions, about 40 s (Q3 idles 35 s)
cargo run --release -- q1 q5   # a subset: q1 q2 q3 q4 q5
```

Exit code is non-zero when any check fails. Each line is `[PASS]`, `[FAIL]` or `[NOTE]` (observation only).

| File | What |
|---|---|
| `src/pki.rs` | rcgen test CA, server cert (serverAuth, SAN), node cert (SAN `urn:wb:node:<id>`, clientAuth) |
| `src/policy.rs` | method table built from the descriptor, fail-closed tower layer, SAN parsing |
| `src/harness.rs` | tonic server/client, freezable TCP forwarder, result recording |
| `src/main.rs` | experiments Q1 to Q5 |

Log of the last full run: `last-run.txt` (50 PASS, 0 FAIL, macOS arm64, rustc 1.99.0).
