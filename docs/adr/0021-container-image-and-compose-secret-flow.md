# 0021: Image không root chỉ có `wb-server`; mật khẩu DB đi từ file secret của compose qua script entrypoint

Status: accepted (PM, 2026-12-16, WB-004 với mọi mặc định T4-1, T4-2 (a), T4-3, T4-11, T4-12 (a), trong câu trả lời "approve WB-004 và approve WB-005")
Ticket: WB-004

## Context
- `docs/p0/01` §8 muốn mật khẩu Postgres từ file secret của compose; §9.1 cảnh báo biến môi trường lộ qua `docker inspect`. Code đã chấp nhận của WB-003 chỉ đọc `WB_DATABASE_URL` và `WB_MIGRATION_DATABASE_URL` từ môi trường (hợp đồng 2.3 của `docs/specs/WB-003-tasks.md`); `serve` và `admin create` thoát 1 nếu thấy biến migration (3A-01).
- Kiểm `Host` của WB-003 (3A-07) áp cho cả `/readyz`; nó luôn nhận `127.0.0.1:<cổng nghe>` cạnh authority của `WB_PUBLIC_URL` (`EdgeRules::new`).
- Spec WB-004 (T4-1 đến T4-3, T4-11, T4-12) và hợp đồng 2.5 đến 2.8 của `docs/specs/WB-004-tasks.md`.

## Decision
1. Image hai stage, cú pháp Dockerfile thường (không cần BuildKit). Stage build: image `rust` của bản ghim 1.99.0; stage chạy: Debian stable slim; cả hai ghim tag kèm digest `@sha256` của index đa kiến trúc. Image chỉ chứa `wb-server` và script entrypoint, chạy với uid 10001, không có `cargo`, `rustc`, `curl`, OpenSSL.
2. Script `wb-entrypoint` đọc `/run/secrets/wb_app_password` hoặc `/run/secrets/wb_owner_password`, kiểm dạng hex, dựng đúng một URL cho lệnh (`serve` và `admin`: `WB_DATABASE_URL`; `migrate`: `WB_MIGRATION_DATABASE_URL`), bỏ biến kia, rồi `exec wb-server`. Không đổi code Rust nào.
3. Compose: `postgres` (17, ghim digest, không publish cổng, volume `wb-pg-data`), `wb-migrate` một lần (chỉ nhận secret của role chủ sở hữu), `wb-server` (chỉ nhận secret của role ứng dụng, publish `127.0.0.1:<cổng>:8080`). Role `wb_owner`, `wb_app` và database `wb` do script init của image Postgres tạo trên volume trống. Mật khẩu là 48 ký tự hex do `scripts/gen-secrets.sh` sinh, file mode 600, git bỏ qua.
4. Health check của `wb-server` ở compose: `bash` với `/dev/tcp`, gửi `GET /readyz` với `Host: 127.0.0.1:8080`; `healthy` nghĩa là sẵn sàng.
5. Chưa có ở M1 (T4-11): cổng 8443, volume `wb-artifacts`, secret khoá chủ và khoá audit.

## Consequences
- Dễ hơn: không có mật khẩu trong image, file compose, `docker inspect` hay output `config`; không đổi hợp đồng 2.3 hay code đã chấp nhận; compose giữ hai role tách nhau (07 §5).
- Khó hơn: `docker exec` bỏ qua entrypoint, nên lệnh admin phải gọi `wb-entrypoint admin create` (ghi trong `deploy/README.md`). URL nằm trong môi trường của tiến trình 1, uid 10001 đọc được qua `/proc/1/environ` bên trong container; chấp nhận ở M1, security-reviewer xem lại.
- Rủi ro chưa xác minh: compose gắn file secret bằng bind mount giữ chủ và mode của máy host; uid 10001 và uid `postgres` của image có thể không đọc được file mode 600. Task D-09 thử trên Colima ở W0, trước khi viết compose. Thứ tự xử lý nếu thất bại (dễ đảo nhất trước): (a) `uid`, `gid`, `mode` dạng dài của secret nếu compose tôn trọng chúng (đang là thiết kế); (b) file mode 644 bên trong thư mục `secrets/` mode 700: trên máy host chỉ chủ đi vào được thư mục, trong container file đọc được; đổi tiêu chí 4A-27, PM duyệt; (c) nhóm phụ (`group_add`) với file mode 640, cũng đổi 4A-27; (d) biến `WB_DATABASE_URL_FILE` trong `wb-server` (T4-2 (b): đổi code đã chấp nhận, hợp đồng 2.3 và 01 §9.1, cần kiến trúc sư và review). Kết quả trên Colima không chứng minh cho máy chủ Linux thường (đích chính của self-hosted, AD-007); bằng chứng Linux đầu tiên là job `compose` của phần C (4C-07), đang hoãn.
- Digest ghim chặn bản vá bảo mật của image gốc cho tới khi có người cập nhật; cách cập nhật tay ghi trong `deploy/README.md`.
- Postgres migration: không có. Role: không đổi (`wb_owner` sở hữu database, không superuser; `wb_app` chỉ `LOGIN`), chỉ đổi chỗ tạo chúng (script init thay cho `scripts/pg-test-cluster.sh`).
- Local (compose trên máy dev): `WB_PUBLIC_URL=http://127.0.0.1:<cổng>`, cổng chỉ trên loopback. Hosted: cùng file compose, `WB_PUBLIC_URL=https://...` sau edge proxy do operator đặt; probe vẫn gửi `Host` loopback nên không phụ thuộc proxy. Cả hai: không TLS giữa `wb-server` và Postgres trong mạng nội bộ của compose (WB-003 T-11).
- Liên quan: ADR-0007 (khoá chủ bằng file secret, sau M1), ADR-0010 (cookie, Host, Origin), ADR-0022 (CI dựng image này trong job `compose`).

## Alternatives
- T4-2 (b) `WB_DATABASE_URL_FILE` trong `wb-server`: sạch hơn về lâu dài (URL không ở môi trường), nhưng đổi code và hợp đồng đã chấp nhận; giữ làm phương án (c) ở trên.
- T4-2 (c) URL trong `.env`: lộ qua `docker inspect` và `config`, trái 01 §9.1.
- Distroless cho stage chạy: không có shell cho entrypoint và health check. Alpine: musl thêm rủi ro cho `ring` và Argon2.
- Lệnh `wb-server healthcheck` (T4-12 (c)): đổi danh sách lệnh đã chấp nhận của WB-003.
