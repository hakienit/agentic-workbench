# Data licences

`cargo deny` checks the licences of Cargo crates only. This file records the licence basis of data
files that ship inside the product and that `cargo deny` cannot see.

## Bundled password list

- File: `crates/wb-server/src/api/auth/common-passwords.txt`.
- Source: SecLists, file `Passwords/Common-Credentials/xato-net-10-million-passwords-1000000.txt`,
  at the pinned commit `c205c36a445bff37f8e58a9ec829105cd4975c58`.
- Author of the data: Mark Burnett (2015).
- Licence of the SecLists collection: MIT.
- Licence of the data: public domain per the author's 2015 statement, quoted second-hand. This
  statement is not verified.
- Decision: PM-10 (a), made by the PM on 2026-12-16 (WB-004). The basis above is accepted for M1.
  Nothing is published or distributed at M1. The question is asked again before the first external
  release.

This file supersedes the header line of `common-passwords.txt` that still points at "WB-004 licence
item PM-7". That file is accepted WB-003 code and is not edited.
