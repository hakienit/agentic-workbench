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

## Consequences
- Dễ hơn: một check mới vào `scripts/check.sh` thì tự chạy ở Linux và macOS; job không chép bước nên không trôi khỏi bằng chứng cục bộ (4A-13, 4A-32). Pull request từ fork không có secret nào để lộ.
- Khó hơn: không có cache của action, nên job chậm hơn (cài `cargo-deny` mỗi lần chạy); digest và SHA phải cập nhật bằng tay; một advisory mới làm đỏ build không do đổi code (lịch hằng tuần báo sớm).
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
