# 0016: Chế độ `api-key`: key không vào sandbox; egress proxy của daemon gắn credential cho đường inference

Status: accepted, điều kiện spike: SP-02 câu 10 (PM, 2026-12-14, ĐX-59). Relay chỉ thực thi khi SP-02 câu 10 cho thấy CLI tôn trọng `ANTHROPIC_BASE_URL` và operator bật `WB_API_KEY_RELAY_VERIFIED` (mặc định tắt). Tới lúc đó, hoặc nếu spike trượt, giữ giai đoạn tạm của điểm 6: `api-key` chỉ chạy cho người submit có `secret.write`, key nằm trong môi trường worker; spike trượt thì báo PM. Thay ADR-0007 điểm 3 gạch đầu dòng 4 ("tiêm vào worker dưới dạng biến môi trường lúc spawn") và câu "key vẫn nằm trong môi trường worker" của ADR-0011 Consequences; sửa ADR-0011 điểm 3 và 4. Gạch đầu dòng đầu của ADR-0007 điểm 3 (một key mỗi nhà cung cấp mỗi cài đặt, accepted theo Q-15) không đổi. Review lần 2 (2026-12-14), trước khi PM duyệt: điểm 2 đổi giá trị giữ chỗ thành ngẫu nhiên 256 bit mỗi execution; điểm 3 thêm tám luật của relay (N-4); điểm 4 áp cả khi `network.allow` của snapshot chứa host nhà cung cấp; điểm 6 thêm cờ cài đặt `WB_API_KEY_RELAY_VERIFIED` làm cổng thực thi của giai đoạn tạm (N-7). Vẫn duyệt bằng cùng câu trả lời ĐX-59
Ticket: P0 Architecture Deep Dive, review lần 1 (SR-02), review lần 2 (N-4, N-7)

Update 2026-12-25 (WB-010 phần D; không đổi quyết định): giai đoạn tạm của điểm 6 (key trong môi trường worker) không bao giờ được dùng với hồ sơ `container`, vì `inspect` của runtime hiện mọi biến môi trường cho ai dùng được socket đó. Daemon phải từ chối `credentialInjection = env` cho hồ sơ này trước khi key đầu tiên tới được một node; việc này chưa dựng, và trước M4 chưa có key nào. Hệ quả: node dùng chung chỉ chạy `container`, nên cần relay mới chạy được `api-key`.

Update 2026-12-28 (WB-011 phần D, kết quả 11D-T0 và `docs/specs/WB-011-tasks-d.md` 3.1; không đổi quyết định, chưa dựng). Các điểm sau chặt hơn hoặc cụ thể hơn điểm 3. Riêng ba gạch đầu dòng về bảng, query và `HEAD /api/hello` là **đề xuất**, chờ EM và advisor quyết (C6):
- Bảng (origin, danh sách header, method và path) nằm cố định trong daemon, một mục cho mỗi framework, không do adapter khai báo: mã của adapter chạy trong sandbox, nên không được nói cho daemon biết key đi đâu. Host của bảng phải bằng host mà `wb-server` ghi vào `network.allow`; một test so hai nơi.
- Query cũng nằm trong bảng: `POST /v1/messages` chỉ nhận không có query hoặc đúng `beta=true`.
- `HEAD /api/hello` (CLI gọi trước mọi request, SP-02 câu 10) có trong bảng nhưng không bao giờ được gắn key thật; chỉ request này được đến mà không có header xác thực.
- Luật 5: mọi header lặp đều bị từ chối, không chỉ lặp "bất thường" (11D-15 đã duyệt chặt hơn và được áp dụng); mọi `Transfer-Encoding` trong request cũng vậy.
- Luật 3: mọi `%` trong request-target bị từ chối, không chỉ `%2e` và `%2f`.

## Context
- ADR-0007 và ADR-0011 đặt API key của cả cài đặt vào môi trường worker. Agent bị prompt injection đọc biến môi trường rồi ghi key dưới dạng mã hoá lạ vào báo cáo; redaction chỉ khớp nguyên văn, base64, URL-encoded; event bất biến nên key ở lại vĩnh viễn. Allowlist mạng không chặn được việc gửi dữ liệu lên tài khoản của kẻ tấn công qua chính host của nhà cung cấp.
- ADR-0007 Consequences đã ghi hướng tăng cường "proxy tự gắn key để key không vào worker"; khả năng ghi đè base URL của CLI là **Chưa xác minh** (không có trong research).
- Egress proxy đã nằm trong tiến trình daemon, một listener mỗi execution (ADR-0011 điểm 4), và daemon đã giữ giá trị key trong bộ nhớ để redact.

## Decision
1. Ở chế độ `api-key`, giá trị key không bao giờ nằm trong sandbox: không trong môi trường, file, argv của worker hay tiến trình agent.
2. Worker đặt biến base URL của nhà cung cấp (Claude Code: `ANTHROPIC_BASE_URL`, **Chưa xác minh** với `--bare`) trỏ tới relay loopback trong sandbox, và một giá trị giữ chỗ cho biến key mà CLI đòi: 256 bit ngẫu nhiên, sinh riêng cho mỗi execution.
3. Daemon mở thêm một listener "relay credential" cho execution, cạnh listener egress proxy. Listener này nhận HTTP thường từ sandbox, gỡ giá trị giữ chỗ, gắn header xác thực thật, mở TLS tới host của nhà cung cấp (kiểm chứng chỉ bằng kho CA của hệ thống) và chuyển response về. Luật bắt buộc, mỗi luật một ca test SEC-34:
   1. Upstream cố định: origin của nhà cung cấp mà adapter khai báo, cổng 443. Header `Host` và request-target dạng absolute-form của request bị bỏ qua, nên relay không bao giờ thành proxy mở mang key.
   2. Allowlist header: chỉ chuyển tiếp header có trong danh sách của adapter. Header xác thực (`authorization`, `x-api-key` và mọi tên trong danh sách xác thực của adapter) chỉ được có mặt với đúng giá trị giữ chỗ; request mang bất kỳ header xác thực nào khác, kể cả khi đi kèm một header giữ chỗ đúng, bị từ chối.
   3. Method và path so khớp chính xác với danh sách của adapter sau khi chuẩn hoá (từ chối `..`, `%2e`, `%2f`, `//`); Claude Code: `POST /v1/messages` và các đường SP-02 ghi lại. `/v1/messages/batches`, `/v1/files` và mọi đường khác bị từ chối.
   4. Không theo redirect của upstream.
   5. Parse request rồi serialise lại; không bao giờ chuyển byte thô. Request có cả `Content-Length` và `Transfer-Encoding`, hay header lặp bất thường, bị từ chối.
   6. Giá trị giữ chỗ theo điểm 2; so sánh trong thời gian không đổi.
   7. Không bao giờ log header hay body; log chỉ ghi method, path đã chuẩn hoá, mã trạng thái, số byte.
   8. Điểm 4 dưới đây.
4. Ở chế độ `api-key` có relay, daemon bỏ host của nhà cung cấp mô hình khỏi allowlist `CONNECT` của egress proxy, kể cả khi `network.allow` của snapshot chứa nó (mặc định có chứa): đường tới nhà cung cấp chỉ đi qua relay credential. Chế độ `cli-login` không đổi.
5. Redaction (daemon và control plane) chỉ là lưới an toàn cho tai nạn, không phải kiểm soát chống agent thù địch.
6. Spike SP-02 câu 10 xác nhận `ANTHROPIC_BASE_URL` hoạt động với `--bare` trên phiên bản ghim. Tới khi xác nhận, và nếu spike trượt: chế độ `api-key` chỉ chạy cho người submit có `secret.write` (người đã có key), và key nằm trong môi trường worker như ADR-0007 cũ. Cổng này được thực thi, không chỉ ghi: công tắc cài đặt `WB_API_KEY_RELAY_VERIFIED` (tên ngắn `relay_verified`, mặc định `false`; operator bật khi SP-02 câu 10 đạt trên phiên bản ghim). Khi `false`, luật chọn credential lúc đóng băng chỉ chọn `api-key` cho người submit có `secret.write`, và bước kiểm lại thu hẹp ở E3 và T9(b) kiểm lại điều đó; `DISPATCH_TASK` mang chế độ tiêm (`relay` hoặc `env`) theo cờ, và daemon tiêm đúng theo chế độ đó, không tự chọn. Khi `true`, control plane luôn gửi `relay`, nên key không bao giờ vào môi trường worker.

## Consequences
- Dễ hơn: agent không đọc được key nên không tuồn được key; request mang key của kẻ tấn công bị từ chối nên kênh "gửi lên tài khoản khác qua host nhà cung cấp" bị đóng.
- Khó hơn: proxy phải mở TLS upstream và hiểu HTTP ở đường inference (vẫn không giải mã TLS của agent: agent nói HTTP thường tới relay). Thêm một listener mỗi execution. Mỗi adapter khai báo biến base URL và danh sách đường inference.
- Giới hạn còn lại: agent vẫn gửi được nội dung tuỳ ý trong prompt tới nhà cung cấp dưới key của cài đặt (rò dữ liệu qua host được phép, `docs/p0/08-security-sandbox.md` §16).
- Dữ liệu: không đổi schema. Rollback: tắt relay là quay về tiêm biến môi trường của ADR-0007 cũ; không mất dữ liệu.
- Local và hosted như nhau; node cá nhân vẫn chỉ nhận `api-key` khi bật `WB_API_KEY_TO_PERSONAL_NODES`.
- Test: SEC-34 (một ca cho mỗi luật của điểm 3), SEC-48 (cổng `relay_verified`).

## Alternatives
- Giữ key trong môi trường worker và dựa vào redaction: không chống được agent thù địch (SR-02).
- MITM TLS của agent để gắn key: phải cài CA giả vào sandbox; rộng hơn cần thiết.
- Key ngắn hạn do nhà cung cấp cấp mỗi execution: chưa có trong research, phụ thuộc nhà cung cấp.
