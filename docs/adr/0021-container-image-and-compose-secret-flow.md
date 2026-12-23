# 0021: Image không root chỉ có `wb-server`; mật khẩu DB đi từ file secret của compose qua script entrypoint

Status: accepted (PM, 2026-12-16, WB-004 với mọi mặc định T4-1, T4-2 (a), T4-3, T4-11, T4-12 (a), trong câu trả lời "approve WB-004 và approve WB-005")
Ticket: WB-004
Ghi chú 2026-12-16 (sau R-01, tech-researcher): điểm 3 của Decision về mode file secret (600) không làm được. Đã quyết cùng ngày: phương án (b) của mục "Update 2026-12-16"; PM trả lời "ok theo đề xuất của em và advisor đi" cho đề xuất của EM "4A-27: file secret 644 trong thư mục 700" (bản ghi ở "Approval record" của `docs/specs/WB-004.md`). Các điểm khác của Decision giữ nguyên.

## Context
- `docs/p0/01` §8 muốn mật khẩu Postgres từ file secret của compose; §9.1 cảnh báo biến môi trường lộ qua `docker inspect`. Code đã chấp nhận của WB-003 chỉ đọc `WB_DATABASE_URL` và `WB_MIGRATION_DATABASE_URL` từ môi trường (hợp đồng 2.3 của `docs/specs/WB-003-tasks.md`); `serve` và `admin create` thoát 1 nếu thấy biến migration (3A-01).
- Kiểm `Host` của WB-003 (3A-07) áp cho cả `/readyz`; nó luôn nhận `127.0.0.1:<cổng nghe>` cạnh authority của `WB_PUBLIC_URL` (`EdgeRules::new`).
- Spec WB-004 (T4-1 đến T4-3, T4-11, T4-12) và hợp đồng 2.5 đến 2.8 của `docs/specs/WB-004-tasks.md`.

## Decision
1. Image hai stage, cú pháp Dockerfile thường (không cần BuildKit). Stage build: image `rust:1.99.0-slim-trixie` (tag đã đóng băng, không còn được build lại; chỉ dùng để build, không đi vào image chạy); stage chạy: `debian:trixie-slim`; Postgres `postgres:17.12-trixie`; cả ba ghim tag kèm digest `@sha256` của index đa kiến trúc. Image chỉ chứa `wb-server` và script entrypoint, chạy với uid 10001, không có `cargo`, `rustc`, `curl`, OpenSSL.
2. Script `wb-entrypoint` đọc `/run/secrets/wb_app_password` hoặc `/run/secrets/wb_owner_password`, kiểm dạng hex, dựng đúng một URL cho lệnh (`serve` và `admin`: `WB_DATABASE_URL`; `migrate`: `WB_MIGRATION_DATABASE_URL`), bỏ biến kia, rồi `exec wb-server`. Không đổi code Rust nào.
3. Compose: `postgres` (17, ghim digest, không publish cổng, volume `wb-pg-data`), `wb-migrate` một lần (chỉ nhận secret của role chủ sở hữu), `wb-server` (chỉ nhận secret của role ứng dụng, publish `127.0.0.1:<cổng>:8080`). Role `wb_owner`, `wb_app` và database `wb` do script init của image Postgres tạo trên volume trống. Mật khẩu là 48 ký tự hex do `scripts/gen-secrets.sh` sinh, git và build context bỏ qua (`secrets/` trong `.gitignore` và `.dockerignore`). Đã quyết (b), 2026-12-16: file mode 644 trong thư mục `secrets/` mode 700 do người chạy generator sở hữu; generator từ chối chạy khi thư mục rộng hơn 700 hoặc khi đường dẫn `secrets/` được git theo dõi; secret khai dạng ngắn trong compose (Compose bỏ qua `uid`, `gid`, `mode` với file secret). Hệ quả bảo mật đã nói với PM:
   - Trên máy chủ, file secret chỉ được bảo vệ bằng quyền của thư mục `secrets/` (700), không còn bằng quyền từng file; chép file ra chỗ khác là lộ cho người dùng khác trên máy.
   - Trong container gắn secret, mọi tiến trình đọc được file đó; mỗi container chỉ gắn secret nó cần, nên phạm vi lộ không rộng hơn thiết kế cũ.
4. Health check của `wb-server` ở compose: `bash` với `/dev/tcp`, gửi `GET /readyz` với `Host: 127.0.0.1:8080`; `healthy` nghĩa là sẵn sàng.
5. Chưa có ở M1 (T4-11): cổng 8443, volume `wb-artifacts`, secret khoá chủ và khoá audit.

## Consequences
- Dễ hơn: không có mật khẩu trong image, file compose, `docker inspect` hay output `config`; không đổi hợp đồng 2.3 hay code đã chấp nhận; compose giữ hai role tách nhau (07 §5).
- Khó hơn: `docker exec` bỏ qua entrypoint, nên lệnh admin phải gọi `wb-entrypoint admin create` (ghi trong `deploy/README.md`). URL nằm trong môi trường của tiến trình 1, uid 10001 đọc được qua `/proc/1/environ` bên trong container; chấp nhận ở M1, security-reviewer xem lại.
- Rủi ro mode file secret: đã xác nhận ngày 2026-12-16, xem "Update 2026-12-16".
- Digest ghim chặn bản vá bảo mật của image gốc cho tới khi có người cập nhật; cách cập nhật tay ghi trong `deploy/README.md`.
- Postgres migration: không có. Role: không đổi (`wb_owner` sở hữu database, không superuser; `wb_app` chỉ `LOGIN`), chỉ đổi chỗ tạo chúng (script init thay cho `scripts/pg-test-cluster.sh`).
- Local (compose trên máy dev): `WB_PUBLIC_URL=http://127.0.0.1:<cổng>`, cổng chỉ trên loopback. Hosted: cùng file compose, `WB_PUBLIC_URL=https://...` sau edge proxy do operator đặt; probe vẫn gửi `Host` loopback nên không phụ thuộc proxy. Cả hai: không TLS giữa `wb-server` và Postgres trong mạng nội bộ của compose (WB-003 T-11).
- Liên quan: ADR-0007 (khoá chủ bằng file secret, sau M1), ADR-0010 (cookie, Host, Origin), ADR-0022 (CI dựng image này trong job `compose`).

## Alternatives
- T4-2 (b) `WB_DATABASE_URL_FILE` trong `wb-server`: sạch hơn về lâu dài (URL không ở môi trường), nhưng đổi code và hợp đồng đã chấp nhận; và nó không giải quyết việc đọc file secret (phương án (d) của "Update 2026-12-16").
- T4-2 (c) URL trong `.env`: lộ qua `docker inspect` và `config`, trái 01 §9.1.
- Distroless cho stage chạy: không có shell cho entrypoint và health check. Alpine: musl thêm rủi ro cho `ring` và Argon2.
- Lệnh `wb-server healthcheck` (T4-12 (c)): đổi danh sách lệnh đã chấp nhận của WB-003.

## Update 2026-12-16: mode file secret (đã quyết (b); PM duyệt đổi 4A-27 cùng ngày)

Sự thật mới (R-01, `docs/specs/WB-004-tasks.md` 2.1):
- Compose 5.8.1 bind-mount file secret chỉ đọc, giữ chủ và mode của file trên máy host; `uid`, `gid`, `mode` dạng dài bị bỏ qua không báo lỗi với nguồn `file` (tài liệu container-spec và `pkg/compose/create.go` ở v5.8.1). Chỉ nguồn `environment` tôn trọng ba trường này.
- Image `postgres` đọc `POSTGRES_PASSWORD_FILE` bằng root, trước khi hạ quyền bằng `gosu`; script init chạy bằng uid 999.
- Trên Colima, virtiofs có thể báo chủ file là uid đang hỏi, nên một phép thử trên thư mục `$HOME` có thể in "đọc được" cho file mode 600 dù trên Linux thường thì không.

Vậy thiết kế cũ (file mode 600, compose đặt chủ) không chạy trên máy chủ Linux thường, đích chính của self-hosted (AD-007): uid 10001 và uid 999 không đọc được file mode 600 của người dùng trên máy host.

So sánh, theo một câu hỏi: phương án có phụ thuộc ánh xạ uid hay gid giữa máy host, VM và container không (Linux thường, Colima và runner hosted khác nhau ở đây).
- (a) `uid`, `gid`, `mode` dạng dài với nguồn `file`: không có tác dụng. Loại.
- (b) File mode 644 trong thư mục `secrets/` mode 700, chủ là người chạy generator. Không phụ thuộc ánh xạ nào: trên máy host chỉ chủ đi vào được thư mục; daemon (root) gắn file; trong container mọi uid đọc được. Không đổi code, không đổi compose ngoài việc bỏ các trường bị bỏ qua. Đổi chữ "mode 600" của 4A-27. Đảo lại dễ: đổi mode file và một dòng generator.
- (c) Nhóm phụ (`group_add`) với file mode 640: compose phải biết gid của người dùng trên máy host (khác nhau mỗi máy, một biến mới trong `.env`); script init chạy sau `gosu`, mà `gosu` đặt lại nhóm phụ theo `/etc/group` của user `postgres` (theo hiểu biết của kiến trúc sư, chưa xác minh), nên uid 999 có thể vẫn không đọc được. Phức tạp hơn, dễ vỡ hơn (b), cũng đổi 4A-27.
- (d) `WB_DATABASE_URL_FILE` trong `wb-server`: không giải quyết việc đọc file. Biến `_FILE` vẫn phải mở cùng file không đọc được, và script init của Postgres vẫn cần đọc. Chỉ bỏ URL khỏi môi trường tiến trình 1 (một lợi ích riêng, xem Consequences cũ). Không phải phương án cho vấn đề này.
- (e) Nguồn `environment` cho secret (compose tạo file trong container với `uid`, `gid`, `mode`): giữ được chữ của 4A-27 cho file trên máy host, nhưng giá trị phải có trong môi trường của shell chạy mỗi lần `up` (hoặc trong `.env`, tức là mật khẩu nằm trong file cấu hình), phá mục tiêu "một lệnh `compose up`"; output `config` có in giá trị không (4A-29) chưa xác minh. tech-researcher không khuyên.
- (f) Entrypoint chạy root, chép secret rồi hạ quyền (như `gosu`): `USER` cuối của image là 0, trái 4A-20 và hướng không root; mở rộng hơn, không chọn.
- (g) Generator `chown` file cho uid 10001 và 999: cần `sudo` trên máy host. Loại.

Đã chọn: (b) (đề xuất của kiến trúc sư, EM quyết, PM duyệt đổi 4A-27). Hợp đồng đã đổi trong `docs/specs/WB-004-tasks.md` 2.4 (generator kiểm và giữ thư mục 700, file 644), 2.7, 2.8 (secret dạng ngắn), 2.16 (ghi chú cho operator), D-09 (phép thử trên đĩa riêng của VM). Hệ quả bảo mật, cho PM:
- Trên máy chủ, file secret chỉ được bảo vệ bằng quyền của thư mục `secrets/` (700), không còn bằng quyền từng file; chép file ra chỗ khác là lộ cho người dùng khác trên máy.
- Trong container gắn secret, mọi tiến trình đọc được file đó; mỗi container chỉ gắn secret nó cần (`wb-server` chỉ mật khẩu role ứng dụng), nên phạm vi lộ không rộng hơn thiết kế cũ.

Bằng chứng: D-09 thử đúng bố cục đã duyệt (file 644 trong thư mục cha 700) trên hệ file riêng của VM Colima (kernel và hệ file Linux, không qua virtiofs) và dưới `$HOME/.wb-check` (chỗ stack thật chạy): mong đợi 644 đọc được, 600 không đọc được, cho uid 10001 và 999. Kết quả dưới `$HOME` (virtiofs) xác nhận bố cục chạy trên Colima, không chứng minh cho Linux. Chỉ 4C-07 (job `compose` trên runner Linux, phần C hoãn) chứng minh trên máy chủ Linux thường. Engine rootless không được thử và không được nhận.

Kết quả D-09 (2026-12-16, EM báo):
- D-09 đạt. Trên ext4 của VM, file 644 đọc được và file 600 không đọc được, cho cả uid 10001 và uid 999.
- Secret dạng ngắn chạy được. `up --build` với `pull_policy: never` chạy được.
- VM chỉ có `docker-compose` bản độc lập, không có plugin `docker compose`.

## Update 2026-12-16: gia cố container sau review phần A (đợt sửa)

Review bảo mật phần A không có lỗi critical hay high. Mục M-1 (gia cố container) được sửa như sau. Hợp đồng nằm ở `docs/specs/WB-004-tasks.md` 2.5, 2.7, 2.8; tiêu chí là 4A-33 và 4B-25.
- `wb-server` và `wb-migrate` có `no-new-privileges:true`, `cap_drop: [ALL]` và `read_only: true`. Không service nào có `cap_add` hay `privileged`. `postgres` giữ mặc định, vì image cần root để `chown` thư mục dữ liệu rồi hạ quyền bằng `gosu`. Nếu gặp `EROFS`, sửa bằng `tmpfs: ["/tmp"]`, không bỏ `read_only`.
- Stage runtime của image gỡ bit setuid và setgid khỏi mọi file thường (`find / -xdev -type f -perm /6000 -exec chmod a-s {} +`).
- Script init viết lại `pg_hba.conf` còn ba dòng: `local all all trust`, `host wb wb_app,wb_owner all scram-sha-256`, `host all all all reject`. Superuser không đăng nhập qua mạng được nữa. Health check của `postgres` vì vậy dùng `-U wb_app -d wb`. `pg_isready` không xác thực, nên probe không giữ secret nào.
- Digest `postgres` mới: `postgres:17.12-trixie@sha256:2c8b5bd9fc09bfde001dd6a6f7cd19294a20be098d555b64c945a1de8a233a49`. Tag được dựng lại ngày 2026-12-16. D-09 đã thử digest cũ `97fb5337…`; Q-02 kiểm digest mới trước `stack`.
- Đảo lại dễ: mỗi điểm là một khóa compose, một dòng Dockerfile hoặc một đoạn script init. Không đổi code, không đổi migration.

R-3 (URL trong `/proc/1/environ` của tiến trình 1): security-reviewer chấp nhận cho M1, kèm điều kiện. Chuyển sang `WB_DATABASE_URL_FILE` (T4-2 (b)) ngay khi có một trong ba việc sau:
- `wb-server` sinh tiến trình con;
- một tiến trình thứ hai chạy trong container;
- master key hoặc audit key xuất hiện (hai key này phải là file).

Mục này thay câu "security-reviewer xem lại" ở Consequences.

## Update 2026-12-22: URL của role ứng dụng nằm trong file (WB-008, PM duyệt)

Điều kiện thứ ba của R-3 đã xảy ra: khoá chủ `wb_master_key` có trong `wb-server` từ WB-008 phần A. Tiêu chí 8A-37; task A-08 (server) và A-09 (compose, script). Phần `serve | admin` của điểm 2 và phần secret của `wb-server` ở điểm 3 được thay như sau:
- `scripts/gen-secrets.sh` ghi thêm file `secrets/wb_database_url` (mode 644 trong thư mục 700, như các file khác), dựng từ `wb_app_password`. Compose gắn file này vào `wb-server` thay cho `wb_app_password`, và đặt `WB_DATABASE_URL_FILE=/run/secrets/wb_database_url`. Entrypoint không đọc mật khẩu và không dựng URL cho `serve` và `admin` nữa.
- Khởi động lại container và `exec ... wb-entrypoint admin create` (tiến trình thứ hai) đọc cùng một file chỉ đọc, nên không có thứ tự ghi hay tranh chấp.
- Cái giá: mật khẩu của `wb_app` nằm ở hai file có cùng mức bảo vệ. Đổi mật khẩu phải đổi cả hai; generator dừng khi hai file không khớp.
- Giới hạn còn lại: `wb-migrate` vẫn nhận `WB_MIGRATION_DATABASE_URL` qua môi trường. Container đó chạy một lần rồi thoát, và không có khoá chủ.

Không chọn:
- Entrypoint ghi URL vào `tmpfs` `/run/wb`: cần `tmpfs` với uid và gid 10001, mode 0700, khoảng 64 KiB; `tmpfs` trống lại sau mỗi lần khởi động lại, và tiến trình `admin create` ghi lại file mà tiến trình 1 có thể đang đọc. Nhiều phần động hơn, không lợi hơn về bảo mật.
- Server tự dựng URL từ các phần cộng file mật khẩu: thêm nhiều biến cấu hình và một cách thứ hai để mô tả kết nối.

Đảo lại dễ: `WB_DATABASE_URL` vẫn được nhận.
