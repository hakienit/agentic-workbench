# 0011: Secret đi theo `FetchSecret` gắn execution và fence, daemon giữ trong bộ nhớ, egress proxy một listener mỗi execution

Status: accepted (PM, 2026-12-14, ĐX-12). Làm rõ ADR-0007 điểm 3 và ADR-0003 điểm 5. Điểm 3, 4 và câu "key vẫn nằm trong môi trường worker" ở Consequences bị ADR-0016 sửa (relay credential; accepted, ĐX-59); relay chỉ thực thi khi spike SP-02 câu 10 đạt và operator bật `WB_API_KEY_RELAY_VERIFIED`, trước đó giữ giai đoạn tạm của ADR-0016 điểm 6 (key trong môi trường worker, chỉ cho người submit có `secret.write`); điều kiện của `FetchSecret` thêm node, một lần mỗi fence và `secrets` rỗng trong P0 (`docs/p0/08-security-sandbox.md` §9)
Ticket: P0 Architecture Deep Dive

## Context
- ADR-0007 điểm 3: API key mã hoá envelope, khoá chủ "từ biến môi trường hoặc KMS", tiêm vào worker dưới dạng biến môi trường lúc spawn. ADR-0003 điểm 5: mạng ra qua proxy cục bộ do daemon chạy.
- Bảng `command` (outbox), event và spool đều bền và được sao lưu; ghi giá trị secret vào đó là lưu secret dạng rõ (`docs/p0/01-system-context-deployment.md` §5.2).
- Biến môi trường của container lộ qua `docker inspect`.
- Redaction chính xác theo giá trị cần chính giá trị đó ở tầng redact đầu tiên (daemon, `docs/p0/06-event-protocol.md` §11).

## Decision
1. Khoá chủ đọc từ file mà `WB_MASTER_KEY_FILE` trỏ tới (secret của compose), không phải giá trị trong biến môi trường. KMS để sau.
2. `DISPATCH_TASK` chỉ mang id `SecretRef`. Daemon gọi RPC `FetchSecret(executionId, fence, secretRefId)` trên kênh mTLS ngay trước spawn. Control plane chỉ trả khi node của chứng chỉ giữ lease với đúng fence, ref nằm trong snapshot của execution (hoặc là token git của project khi chuẩn bị workspace trên node dùng chung), và luật loại node của ADR-0007 thoả. Mỗi lần trả: `AuditRecord` `secret.used`; từ chối: `secret.denied`.
3. Daemon giữ giá trị trong bộ nhớ (kiểu không in được) tới khi worker thoát, để redact theo giá trị; không ghi ra đĩa, spool, log, workspace; ghi đè khi worker thoát. Token git chỉ vào tiến trình git của daemon, không vào worker.
4. Egress proxy là module trong tiến trình daemon, ngoài sandbox, một listener riêng mỗi execution, mở trước spawn và đóng khi worker thoát; allowlist lấy từ snapshot. Hồ sơ không có route mạng (Linux netns, container `--network none`) dùng relay trong worker tới Unix socket của listener.

## Consequences
- Dễ hơn: outbox, event và bản sao lưu không bao giờ chứa secret; một execution chỉ lấy được secret của chính nó; proxy biết execution của mọi kết nối mà không cần xác thực thêm.
- Khó hơn: spawn phụ thuộc control plane còn kết nối (lấy secret thất bại thì `worker.spawn_failed`, `reason = secret`); daemon phải giữ secret an toàn trong bộ nhớ.
- Bảo mật: với `api-key`, key vẫn nằm trong môi trường worker suốt execution nên shell của agent đọc được (ADR-0007 Consequences); allowlist chỉ giới hạn nơi gửi đi. security-reviewer phải xem điều kiện của `FetchSecret`, redaction ở daemon, và proxy (SNI, DNS, dải private).
- Dữ liệu: không thêm bảng (dùng `secret_ref`, `audit_record`). Rollback: proxy tự gắn key để key không vào worker là bước tăng cường về sau, thêm vào điểm 4, không đổi giao thức.
- Local và hosted như nhau. Node cá nhân mặc định không nhận API key (ADR-0007), nên `FetchSecret` từ node cá nhân bị từ chối trừ khi bật `WB_API_KEY_TO_PERSONAL_NODES`.

## Alternatives
- Gửi giá trị secret trong `DISPATCH_TASK`: secret nằm trong outbox, spool và bản sao lưu.
- Worker tự gọi control plane lấy secret: worker cần client mạng và danh tính riêng, trái luật phụ thuộc của mục 02 và AN-02.
- Egress proxy là tiến trình riêng: thêm việc giám sát mà không thêm ranh giới (cùng user với daemon).
