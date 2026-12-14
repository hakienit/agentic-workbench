# P0: ghi chú nghiên cứu bên ngoài (2026-12-14)

Nguồn: tech-researcher, tra cứu ngày 2026-12-14. Mục "Chưa xác minh" là chưa có nguồn chính; kiến trúc sư không được dùng làm căn cứ quyết định mà không gắn nhãn rủi ro. Mục "Khuyến nghị của researcher" là ý kiến, không phải sự kiện.

## 1. Backend workflow (AD-010)

- Temporal: Rust SDK GA (blog 2026-09-23, https://temporal.io/blog/build-durable-applications-rust-temporal-rust-sdk-now-generally-available). Crate `temporalio-sdk` 1.4.0 (2026-12-07), MSRV 1.92. Cờ `experimental` vẫn che một số API. Bộ dò nondeterminism bỏ sót `SystemTime::now()` và `rand::random()`. Server MIT. Tự cài tối thiểu: Compose + Postgres, không cần Elasticsearch; tự chạy migration schema. Chưa xác minh: ngày 1.0.0 và chữ "stable" ở nguồn phụ.
- Restate: server một binary, lưu trữ nhúng, một node không HA. Giấy phép BSL 1.1 (use grant loại trừ việc cung cấp như dịch vụ Restate công khai; chưa đọc toàn văn). Rust SDK `restate-sdk` 0.13.0 (2026-10-28), README: "might break across releases". Bảng tương thích dừng ở SDK 0.12 và server 1.7; 0.13 với server 1.8 chưa xác nhận.
- Postgres thuần: `dbos` 0.6.0 (MIT), docs.rs ghi "Pre-production release"; workflow phải deterministic. `underway` 0.2.0 lần cuối 2025-07-16, có vẻ bỏ dở.
- Khuyến nghị của researcher: giữ `WorkflowBackend`; P0 dùng native trên Postgres; spike Temporal Rust làm triển khai thứ hai để kiểm chứng abstraction; hoãn Restate và DBOS.

## 2. Kết nối daemon (AD-008)

- `tonic` 0.14.10 (2026-12-10), MSRV 1.88; master "preparing breaking changes", ghim dòng 0.14.x. mTLS: `ServerTlsConfig::identity(..).client_ca_root(ca)`, chứng chỉ client bắt buộc theo mặc định.
- Keepalive: server `http2_keepalive_interval` tắt mặc định, timeout 20 s; client có `http2_keep_alive_interval`, `keep_alive_timeout`, `keep_alive_while_idle`. Hướng dẫn gRPC cảnh báo không đặt chu kỳ ping dưới ~1 phút (nguy cơ `too_many_pings` GOAWAY).
- Proxy: tonic không có HTTP/SOCKS proxy tích hợp (nguồn phụ: maintainer, discussion 1206, 2022); cách làm là `Endpoint::connect_with_connector` với connector HTTP CONNECT; không thấy ví dụ chuẩn.
- Cạnh: Cloudflare cần cổng 443, HTTP/2 qua ALPN, bật gRPC; Cloudflare Access bỏ qua gRPC. nginx `grpc_read_timeout`/`grpc_send_timeout` mặc định 60 s giữa hai thao tác (stream im lặng bị cắt). gRPC-Web không hỗ trợ bidi streaming (chỉ ảnh hưởng trình duyệt gọi thẳng control plane).
- Chưa xác minh: hành vi ALB và Azure AGC với gRPC (chỉ nguồn phụ). Chưa nghiên cứu: so sánh WebSocket và HTTPS long-poll.
- Khuyến nghị của researcher: tonic + mTLS, daemon quay ra ngoài, heartbeat ở tầng ứng dụng, reconnect backoff và resume từ sequence đã ack; thêm RPC unary `Poll`/`Report` trong cùng proto làm đường lùi HTTPS.

## 3. Cô lập worker (AD-009)

- Linux: crate `landlock` 0.4.8; Landlock từ kernel 5.13, ABI v4 thêm TCP bind/connect, cần `no_new_privs`, phải kiểm ABI lúc chạy và hạ cấp. Codex dùng `bwrap` + seccomp-bpf + `no_new_privs` + `--unshare-net` + proxy cho network được phép (OpenAI, 2026-11-18). cgroups v2: người dùng thường cần subtree được ủy quyền.
- macOS: Codex chạy qua `/usr/bin/sandbox-exec` với profile SBPL sinh ra; OpenAI thừa nhận công cụ đã deprecated nhưng vẫn dùng. Anthropic `sandbox-runtime` (Apache-2.0, "Beta Research Preview") làm tương tự. Chưa xác minh (chỉ trích đoạn blog): profile Seatbelt không lồng nhau, nên CLI agent tự sandbox (Codex, Claude Code bật sandbox) có thể hỏng bên trong profile của ta. Phải thử đầu tiên.
- Windows: Job Object cho giới hạn tài nguyên và kill-on-close, KHÔNG phải ranh giới filesystem hay mạng. `sandbox-runtime` bản Windows là alpha (user local riêng, WFP, restricted token, cần nâng quyền một lần).
- Container: `bollard` 0.22.0; Podman có API tương thích Docker ở socket rootless; Docker Desktop cần gói trả phí trên 250 nhân sự hoặc 10 triệu USD doanh thu. Firecracker cần Linux có KVM; gVisor cần Linux 5.9+; cả hai không có trên Mac hoặc Windows.
- Chưa nghiên cứu: rlimit, crate seccomp, giới hạn tài nguyên macOS.
- Khuyến nghị của researcher: nền là sandbox tiến trình theo từng OS + mạng ép qua proxy allowlist cục bộ (Linux Landlock+seccomp+cgroup; macOS Seatbelt+timeout; Windows Job Object+restricted token, ghi rõ yếu hơn); container qua bollard khi có Docker/Podman cho workload không tin cậy; gVisor/Firecracker để sau, chỉ Linux hosted.

## 4. Adapter agent

- Điều khoản Anthropic (https://code.claude.com/docs/en/legal-and-compliance): không cho bên thứ ba cung cấp đăng nhập Claude.ai trong ứng dụng của họ, không định tuyến request qua credential gói Free/Pro/Max/Ultra thay người dùng, không thu thập hay lưu hay trung gian credential/session token Claude.ai. Không cấm người dùng cuối tự đăng nhập vào binary Claude Code nguyên bản bằng gói của họ. Chạy Claude Code trong sản phẩm đòi binary không bị sửa và mỗi người dùng cuối dùng credential của chính họ. Đây là cách đọc của researcher, không phải ý kiến pháp lý; PM nên xác nhận với Anthropic trước khi xây trên đó.
- Claude Code headless (https://code.claude.com/docs/en/headless): `claude -p --output-format stream-json --verbose --include-partial-messages` ra NDJSON; có `--input-format stream-json`, `--resume`, `--json-schema`; sự kiện `system/init` có mảng `capabilities`; SIGINT kết thúc lượt sạch. `--bare` KHÔNG dùng đăng nhập gói, chỉ API key. Không có `--bare`, `claude -p` chạy hook `.claude/settings.json` và server `.mcp.json` của project mà không hỏi tin cậy: mâu thuẫn với luật "nội dung repo là dữ liệu"; AD-009 phải cô lập tiến trình này.
- Codex: `codex exec --json` ra JSONL (`thread.started`, `turn.*`, `item.*`, `error`), có `resume`, `--output-schema`, mặc định sandbox read-only, dùng lại đăng nhập CLI. `codex app-server` là JSON-RPC qua stdio; WebSocket "experimental and unsupported". Chưa đọc điều khoản OpenAI về dùng đăng nhập ChatGPT từ công cụ bên thứ ba.
- ACP (Agent Client Protocol): JSON-RPC qua stdio, hướng editor. Crate Rust `agent-client-protocol` 5.9.0 (2026-12-11); 1.0.0 ra 2026-06-25; chưa rõ vì sao major nhảy 1 lên 5; giao thức v2 ở Preview từ 2026-11-20, "not frozen". Có SDK Python và TypeScript. Claude và Codex chỉ vào ACP qua `claude-agent-acp` và `codex-acp` (Apache-2.0, cần Node).
- MCP: spec 2026-07-28; phù hợp để mở tool của platform cho agent.
- Chưa nghiên cứu: runtime framework Python/TypeScript cụ thể ngoài SDK ACP.
- Khuyến nghị của researcher: adapter đầu = spawn `claude -p` stream-json trực tiếp; adapter hai = dựa trên ACP (tới Codex qua `codex-acp`, và tới agent Python/TypeScript qua SDK), vì khác hình dạng nên kiểm chứng abstraction tốt hơn `codex exec --json`; ghim ACP v1.

## 5. Event, lease, fencing

- Sequence Postgres có khoảng trống và cấp giá trị trước commit; outbox là at-least-once, consumer phải idempotent; `FOR UPDATE SKIP LOCKED` dùng cho hàng đợi nhiều consumer; NOTIFY payload dưới 8000 byte, chỉ báo thức, không phải nguồn sự thật; fencing token là số tăng nghiêm ngặt mỗi lần cấp và storage phải từ chối ghi mang token thấp hơn (Kleppmann).
- Thứ tự hiển thị không theo commit của giá trị sequence: chỉ ngụ ý trong docs; cách `xid8` + watermark `pg_snapshot_xmin` có ở nguồn phụ.
- Đề xuất tổng hợp của researcher (không phải chuẩn có nguồn): `seq` liên tục theo từng stream do daemon/worker gán, khoá chính `(stream_id, seq)` + `ON CONFLICT DO NOTHING`, ack là seq liên tục cao nhất; tránh yêu cầu thứ tự toàn cục; dispatch bằng `SKIP LOCKED` + lease có hạn heartbeat; cột `fence` tăng mỗi lần (re)assign, mọi event và command mang `fence`, insert từ chối fence thấp hơn. Fencing không che side effect ngoài (ví dụ `git push` do agent): giữ luật không dispatch lại task không idempotent.

## Câu hỏi mở cho PM rút ra từ nghiên cứu

1. Chế độ local/desktop có chạy control plane ngay trên máy dev không? Quyết định độ nặng của AD-010 (Postgres bắt buộc hay SQLite).
2. Điều khoản Anthropic về đăng nhập gói thuê bao (mục 4): PM xác nhận cách hiểu.
