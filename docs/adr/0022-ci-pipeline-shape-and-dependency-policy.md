# 0022: Pipeline CI gọi đúng hai script của repo, không action bên thứ ba, không secret; chính sách phụ thuộc bằng `cargo deny`

Status: accepted (PM, 2026-12-16, WB-004 với mọi mặc định PM-6 (b), PM-7 (a), PM-9 (a), T4-5 đến T4-9, T4-13, trong câu trả lời "approve WB-004 và approve WB-005")
Ticket: WB-004

## Context
- `docs/p0/10` §6 đặt các check CI; WB-003 đã gom check của M0 và M1 vào một lệnh `scripts/check.sh` (3C-09). Câu chuyện 3 của spec WB-004: "xanh trên Mac" và "xanh ở CI" phải là một.
- Chưa có remote (`.git/config`), và chỉ PM được tạo remote (`CLAUDE.md`); PM-6 (b) hoãn phần chạy thật (phần C).
- Chính sách giấy phép (WB-001 OQ-9) và bằng chứng Rust 1.88 (PM, 2026-12-16) chưa có nơi chạy. Hợp đồng 2.10 đến 2.13 của `docs/specs/WB-004-tasks.md`.

## Decision
1. Một file `.github/workflows/ci.yml` (GitHub Actions), trigger `pull_request`, push vào `main`, lịch hằng tuần; `permissions: contents: read` ở đầu file, không job nào nâng; không `pull_request_target`, không dùng `secrets.`; action duy nhất là `actions/checkout` ghim bằng SHA 40 hex, `persist-credentials: false`; runner ghim nhãn có phiên bản.
2. Job `linux` và `macos` chạy đúng `scripts/check.sh`. Job `msrv`, `deny`, `release`, `workflow-lint` chạy đúng một script thứ hai, `scripts/check-extra.sh` (một lệnh con mỗi job). `scripts/check.sh` không gọi script thứ hai (T4-13 (a)). Job `compose` chạy `scripts/stack-check.sh`.
3. Postgres trong CI là `scripts/pg-test-cluster.sh` trên cả hai hệ (T4-6). Job `linux` chạy trong container của image `rust` cùng digest với stage build của Dockerfile, qua `scripts/ci-linux-setup.sh`; phép kiểm cục bộ 4B-20 chạy đúng các lệnh đó.
4. `deny.toml`: giấy phép chỉ MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, Unicode-3.0, CC0-1.0; ngoại lệ từng crate, mỗi ngoại lệ ghi câu trả lời của PM; crate `publish = false` của workspace được bỏ qua như crate riêng. Advisory chặn, mỗi `ignore` có mã và lý do; cấm `openssl`, `openssl-sys`, `native-tls`; registry và git lạ bị cấm. Luôn chạy với `--locked`.
5. MSRV: `cargo +1.88.0 build --workspace --all-targets --locked`. Repo vẫn ghim 1.99.0.
6. Công cụ trên máy dev (PM-9 (a)): `cargo-deny`, `actionlint`, `shellcheck`, `buf`, `docker-buildx`, Rust 1.88.0, cài ở cấp người dùng, không `sudo`. `buf` chỉ được đánh giá (4A-18), chưa vào CI (T4-9).

Bổ sung 2026-12-16 (R-01 và D-00; chi tiết ở `docs/specs/WB-004-tasks.md` 2.1, 2.10 đến 2.13; không đổi quyết định nào ở trên):
- Runner: `ubuntu-24.04` (x86_64) cho mọi job Linux, `macos-26` (arm64) cho `macos`, `macos-15` là dự phòng. Không dùng `ubuntu-26.04`: actionlint 1.7.12 không biết nhãn đó. Action: `actions/checkout` v7.0.1, SHA `3d3c42e5aac5ba805825da76410c181273ba90b1`.
- Image `rust:1.99.0-slim-trixie` không có `rustfmt`, `clippy`, `git`. Job `linux` đặt `defaults.run.shell: bash` (bước trong job có `container:` mặc định chạy `sh`); `scripts/ci-linux-setup.sh` thêm `rustfmt` và `clippy` bằng `rustup component add` dưới user `wb`; job `macos`, `release`, `deny` cài toolchain 1.99.0 cùng hai component một cách tường minh, vì rustup 1.29 bỏ dần việc tự cài component.
- `cargo-deny` 0.22.3: trên Mac từ bottle Homebrew, trên runner bằng `cargo install --locked cargo-deny@0.22.3`. Tuỳ chọn đứng trước lệnh con: `cargo deny --locked check <check>`. "Advisory chặn" (T4-8) đọc là: mọi lỗ hổng và mọi advisory `unsound` trong cả cây làm đỏ; `unmaintained` chỉ làm đỏ với crate của workspace.
- `actionlint` 1.7.12 và `shellcheck` 0.12.0 cùng phiên bản trên Mac và trên runner: job `workflow-lint` tải bản phát hành ghim SHA-256 (không dùng `shellcheck` 0.9.0 có sẵn của Ubuntu, không cần `go`), và `scripts/check-extra.sh` từ chối phiên bản khác.
- Bản tải công cụ lint ghim SHA-256: actionlint 1.7.12 `8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8` (đối chiếu với file checksums chính thức của bản phát hành); shellcheck 0.12.0 `28827970d4166f58329182a0593f506ea54b40e34f18414ff43392baff9dc754`. Giới hạn tin cậy: shellcheck không công bố file checksum; mã này lấy từ trường `digest` của asset trên GitHub, nên chỉ chứng minh file không đổi kể từ khi ghim, không chứng minh do tác giả ký. Devops chạy lại lệnh `curl | sha256sum` và `tar -t` trước khi ghim.
- Lần chạy giấy phép đầu tiên (D-00): không crate nào cần ngoại lệ với danh sách PM-7 (a).
- Build gọn (PM duyệt 2026-12-16): `CARGO_PROFILE_DEV_DEBUG=0`, `CARGO_PROFILE_TEST_DEBUG=0` trong `env:` đầu workflow và khi chạy cục bộ, chỉ là biến môi trường. Runner hosted công bố 14 GB SSD; mỗi job ghi `df -h` ở bước đầu, job Linux có thể đặt `CARGO_TARGET_DIR` trên `/mnt`. Chưa chứng minh tới phần C.

## Consequences
- Dễ hơn: một check mới vào `scripts/check.sh` thì tự chạy ở Linux và macOS; job không chép bước nên không trôi khỏi bằng chứng cục bộ (4A-13, 4A-32). Pull request từ fork không có secret nào để lộ.
- Khó hơn: không có cache của action, nên job chậm hơn (cài `cargo-deny` mỗi lần chạy); digest, SHA, hai mã SHA-256 của bản tải công cụ lint và các phiên bản ghim trong `scripts/check-extra.sh` phải cập nhật bằng tay, và một lần nâng phiên bản Homebrew trên Mac làm đỏ `workflow-lint` cục bộ tới khi ghim được nâng theo; một advisory mới làm đỏ build không do đổi code (lịch hằng tuần báo sớm).
- Phần C (chạy thật trên remote) là bước chấp nhận hoãn; tới khi đó dòng "pipeline hosted xanh" của M1 còn mở, trừ khi PM miễn.
- WB-005 thêm Node và trình duyệt vào `scripts/ci-linux-setup.sh` và bước cài của job `macos`, không thêm job JS riêng (`docs/specs/WB-004-tasks.md` mục 7).
- Postgres migration: không có. Role: không đổi.
- Local: lập trình viên chạy `scripts/check.sh` như trước; `scripts/check-extra.sh` cần công cụ của PM-9 và báo thiếu công cụ bằng tên, không bỏ qua. Hosted: không ảnh hưởng tới cài đặt của khách (CI không triển khai gì, không đẩy image).
- Liên quan: ADR-0021 (image mà job `compose` dựng), ADR-0006 (bố cục repo), WB-001 OQ-8 (`buf`), OQ-9 (giấy phép).

## Alternatives
- T4-13 (b) gộp deny, MSRV, release, workflow lint vào `scripts/check.sh`: đổi bản tóm tắt 3C-09 đã chấp nhận và bắt mọi máy phải có công cụ của PM-9.
- Action bên thứ ba (`dtolnay/rust-toolchain`, `Swatinem/rust-cache`, `EmbarkStudios/cargo-deny-action`): nhanh hơn, nhưng thêm chuỗi cung ứng; `rustup` và `rust-toolchain.toml` đã đủ.
- Service container Postgres trên Linux: hai đường chạy khác nhau giữa Linux và macOS; FJ-4 vẫn cần cụm thứ hai của script.
- Chạy workflow cục bộ bằng `act` (T4-5): image lớn, không chạy được job macOS, chứng minh ít hơn 4B-20.
- PM-7 (b) cho phép MPL-2.0: PM chọn (a); MPL vào được từng crate qua ngoại lệ.

## Update 2026-12-16: sau review phần A (đợt sửa)

- `scripts/check-extra.sh deny` ghim cargo-deny 0.22.3: script so `cargo deny --version`, giống cách ghim actionlint và shellcheck.
- `msrv` dựng vào `${CARGO_TARGET_DIR:-target}/msrv`, nên đường `/mnt` trên runner hosted và mặc định cục bộ đều chạy.
- `workflow-lint` chạy actionlint trên cả `.github/workflows/*.yml` và `*.yaml`.
- 4A-13 và 4A-32 gắn mỗi lệnh script với đúng job và đúng subcommand.
- Giới hạn còn lại, đã biết:
  - 4A-13 vẫn đạt khi `scripts/check.sh` chỉ nằm trong một chuỗi `echo`. Code-reviewer đọc `ci.yml`.
  - Đường dự phòng `CARGO_TARGET_DIR=/mnt/wb-target` chưa có trong `ci.yml`. Đây là phát hiện đã biết của phần C; sửa khi có remote.
- Số đo cục bộ với build gọn: `scripts/check.sh` đỉnh 3,86 GB `target/`; MSRV 0,84 GB; release 587 MiB. Đĩa 14 GB của runner hosted vẫn chưa được chứng minh tới phần C.
