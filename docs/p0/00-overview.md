# P0 Architecture Deep Dive: tổng quan, glossary, quyết định, bản đồ tài liệu

Trạng thái: P0 Architecture Deep Dive v1.0: baseline đã duyệt 2026-12-14; hợp đồng C1 đến C6 và khung workspace đã viết (WB-001 phần A, PM chấp nhận 2026-12-15, G1 đã tuyên bố); M1 phần A (WB-003: server, tài khoản, session, chống dò, lõi audit) PM chấp nhận 2026-12-15; WB-003 được chấp nhận đủ ngày 2026-12-16 (phần C, các guard CI và một lệnh `scripts/check.sh`, tại `e5c68b7`); M1 còn mở dưới WB-004 (container, compose, CI hosted) và WB-005 (web), cả hai chưa có spec; spike của M0 (WB-002) vẫn chờ tài nguyên PM cấp.

Phạm vi của lần duyệt: PM duyệt mặc định Q-05 đến Q-24, D-01 đến D-17 và toàn bộ nhóm (i) của ĐX (2026-12-14); EM chấp nhận nhóm (ii). Ngày 2026-12-15 PM duyệt các điểm còn proposed của ADR-0001 đến ADR-0007 (AD-008, AD-009, AD-010 phần lõi, outbox, lease, bố cục repo) bằng ĐX-67 (`00-gaps.md`, mục "Chưa có câu trả lời duyệt"), giữ điều kiện spike của từng điểm. Nhóm (iii) chưa xác minh, chờ spike. Các quyết định có điều kiện spike ghi ở §3 và §6.

Mốc (2026-12-15): PM chấp nhận phần A của WB-001, nên G1 đã tuyên bố (C1 đến C6 `frozen`, mục 10 §3); M0 còn mở tới khi WB-002 (SP-01 phần còn lại, SP-02, SP-03 chạy lại trên Linux, SP-08) đóng; phần quyết định của SP-01 đã xong ngày 2026-12-15. Cùng câu trả lời, P-1 (b), P-2 (a), P-3 (b) của WB-001 được duyệt (`00-gaps.md`, duyệt lần 4). Cũng ngày 2026-12-15 (`00-gaps.md`, duyệt lần 6): PM chấp nhận kết cục 3 của SP-01 cho `cli-login` trên macOS (macOS không có `process` cho `cli-login`) và duyệt R2, hai trường tuỳ chọn `subagentName`, `delegationRef` của `AGENT_DELEGATED` (thay đổi cộng thêm của C1, C3). Cũng ngày 2026-12-15 (`00-gaps.md`, duyệt lần 7): PM chấp nhận phần A của WB-003 (M1). Phép kiểm M1 (mục 10 §5) đã chứng minh trên server native: `migrate`, `admin create`, đăng nhập, `/healthz` và `/readyz`; còn chờ: project và AC-01 (phần B), `/healthz` dưới compose (WB-004). M1 còn mở. Cũng ngày 2026-12-15 (`00-gaps.md`, duyệt lần 8): PM chấp nhận phần B của WB-003 tại `a727b43` (organization, workspace, project, vai trò, AT-01 ở cấu hình local và hosted) và duyệt hai sửa đổi làm sau lần chấp nhận đó: D-1 (không vô hiệu admin active cuối của organization) và D-2 (ghi audit 403 theo cửa sổ). Còn chờ: phần C, compose (WB-004), web (WB-005). M1 còn mở. Ngày 2026-12-16 (`00-gaps.md`, duyệt lần 9): PM chấp nhận phần C của WB-003 tại `e5c68b7`, nên WB-003 được chấp nhận đủ; WB-006 (CI guard hardening) chưa mở. Còn chờ: compose và CI hosted (WB-004), web (WB-005). M1 còn mở (mục 10 §5). **Cập nhật 2026-12-22:** PM đã đóng M1 tại `98c95aa` (`00-gaps.md`, duyệt lần 26); M0 còn mở; M2 đang xây (WB-008). **Cập nhật 2026-12-24:** PM đã đóng M0 (`00-gaps.md`, duyệt lần 42; bốn điểm chấp nhận ở cuối `docs/specs/WB-002.md`); M3 đang xây (WB-010). Cùng ngày PM đã đóng M2 (duyệt lần 44; đối chiếu ở cuối `docs/specs/WB-008.md`).

Phiên bản: v1.0, 2026-12-14 (trước đó: bản nháp phase 1). Nguồn: `docs/product-goal-v1.1.md` (gọi tắt "goal"), `docs/p0/source-details.md` (chi tiết từ văn bản gốc, gọi tắt "source"; khi digest và source khác nhau, source thắng), `docs/p0/research-notes.md`. Khoảng trống, câu hỏi PM và khác biệt có chủ đích so với source: `00-gaps.md` (mã G-xx, Q-xx, D-xx; đề xuất đã gộp ĐX-xx). PM duyệt mặc định Q-05 đến Q-24 và D-01 đến D-08 ngày 2026-12-14; cùng ngày, khi duyệt nhóm (i) của ĐX, PM duyệt thêm D-09 đến D-17. Truy vết: `00-traceability.md`. Quyết định: `docs/adr/`.

## 1. Phạm vi P0 (đã quyết thêm so với goal)

P0 giao: ba binary Rust (control plane, daemon, worker); web UI tối thiểu và API (Q-14); một adapter thật `claude-code` và một spike adapter `acp` (ADR-0001); hồ sơ cô lập `process` trên Linux (macOS: không có cho `cli-login`, vì PM chấp nhận kết cục 3 của SP-01 ngày 2026-12-15; cho `api-key` chưa kiểm, chưa quyết, 08 §7), `container` khi node có Docker hoặc Podman (ADR-0003); PostgreSQL là kho duy nhất (ADR-0004, ADR-0005). Kịch bản tham chiếu: phân tích một repository, đọc project context, tạo báo cáo, lưu evidence; chạy cả đường thành công và đường worker crash.

Ngoài P0: testing adapter (Playwright là P1), CLI và IDE extension, control plane nhúng trên desktop (Q-12), Windows chạy agent không qua container (Q-10), triển khai Temporal (chỉ spike), subagent nhiều cấp, multi-tenant SaaS.

## 2. Glossary (một thuật ngữ, một nghĩa; mọi tài liệu P0 dùng đúng các từ này)

Cấu trúc
- **Boundary**: một trong 4 nhóm của goal §6 (Control Plane; Durability và Communication; Execution Node; Extensibility). Không dùng cho 5 câu ở goal §4; 5 câu đó gọi là **ranh giới trách nhiệm**.
- **Component**: một trong 12 hàng của bảng trách nhiệm trong source §1: API Gateway, Project Service, Workflow Orchestrator, Task Dispatcher, Agent Registry, Policy Engine, Workflow Backend, Event Store, Message Transport, Node Daemon, Worker Runtime, Framework Adapter (G-01). Artifact Storage và các nhóm adapter LLM Provider, Tool, Testing thuộc boundary nhưng không đếm là component; ba nhóm adapter đó là **extension point**.
- **Control plane**: binary `wb-server`, chứa mọi component của Boundary Control Plane và Durability và Communication trong một modular backend.
- **Execution node** (node): một máy chạy đúng một daemon. **Node cá nhân** (`personal`): một chủ, chỉ chạy task của chủ. **Node dùng chung** (`shared`): mọi node khác.
- **Trạng thái node** (cột `execution_node.status`, mục 07 §3.2): `pending` (node dùng chung đã enroll, chờ admin kích hoạt; không nhận dispatch; ADR-0017), `online`, **Unreachable** (`unreachable`: lỡ 3 heartbeat), `disabled` (admin vô hiệu; UI gọi là "vô hiệu", không dùng từ "revoked"). Event ghi việc node vào Unreachable giữ tên của source là `NODE_UNAVAILABLE`; event khi quay lại là `NODE_AVAILABLE`.
- **Daemon**: binary `wb-daemon`, thường trực trên node; sở hữu vòng đời worker; không chạy AI task.
- **Worker**: binary `wb-worker`, ephemeral; một `WorkerInstance` chạy đúng một attempt của một `AgentExecution` (cùng các subagent execution con của nó) rồi thoát.

Thực thi
- **WorkflowDefinition**, **WorkflowRun**, **WorkflowTask**: định nghĩa, một lần chạy, một nút của task graph trong lần chạy. Ba máy trạng thái riêng cho `WorkflowRun`, `WorkflowTask`, `AgentExecution`; luôn ghi kèm tên entity khi nói một trạng thái (ví dụ "`AgentExecution` Running") (G-16).
- **AgentExecution**: một lần agent chạy cho một `WorkflowTask`. **Attempt**: một lần giao `AgentExecution` cho node, ứng với một giá trị `fence` và một `WorkerInstance`.
- **Subagent execution**: `AgentExecution` con có `parent_execution_id`, chạy trong cùng worker, cùng policy với parent (G-13).
- **Agent Execution** khác **Test Execution**: Test Execution là chạy một testing engine (P1 trở đi); P0 không có.
- **AgentDefinition**: cấu hình agent có phiên bản (framework, prompt, tool, schema output). **AgentFramework**: loại runtime, định danh bằng `AgentFrameworkId` = `native | langgraph | crewai | openai-agents | custom` (source §2) cộng `claude-code | codex` (D-05); P0 chỉ chạy `claude-code`, spike `codex` và `custom`. **Triển khai adapter**: mã Rust nói một giao thức adapter (`claude_code`, `acp`); một triển khai có thể phục vụ nhiều `frameworkId`, mỗi `frameworkId` đăng ký thành một adapter.
- **`AgentFrameworkAdapter`**: trait Rust trong worker (validate, execute, cancel, healthCheck). **Giao thức adapter**: giao thức stdio giữa worker và tiến trình agent (stream-json của Claude Code, ACP). Hai từ này không thay nhau.
- **Idempotent task**: `WorkflowTask` khai báo chạy lại an toàn; mặc định không (ADR-0005).

Giao tiếp và độ bền
- **Command**: yêu cầu từ control plane xuống node; có `command_id`, `idempotency_key`, `deadline`, authorization, `fence`.
- **Event** (`PlatformEvent`): sự việc đã xảy ra, bất biến, thuộc một **stream** có một bên ghi duy nhất (bốn loại: `worker` một attempt, `daemon` một boot, `run`, `node`; ADR-0005, ADR-0008); **seq** (trường `sequence` của envelope) liên tục trong stream; stream của execution là một attempt, nên trong một attempt quy tắc "tăng trong phạm vi một execution" của source vẫn đúng (D-01); **ack** là seq liên tục cao nhất đã lưu. Event là domain event; log telemetry và message nội bộ của transport không phải event (source §3).
- **Lease**: quyền chạy một `AgentExecution` của một node tới `lease_expires_at`. **Fence** (fencing token): số tăng mỗi lần giao; event hay command mang fence cũ không bao giờ gây chuyển trạng thái, cách lưu tuỳ loại stream (ADR-0008).
- **Outbox**: bảng `command`, ghi cùng transaction với chuyển trạng thái.
- **Spool**: bộ đệm bền trên đĩa của daemon cho event chưa ack. Artifact không nằm trong spool; nằm trong thư mục `artifacts/` của daemon tới khi control plane xác nhận đã lưu.
- **IPC daemon và worker**: frame protobuf `WorkerIpc` có tiền tố độ dài 4 byte trên stdin và stdout của worker; không có socket IPC giữa daemon và worker (ADR-0009). Socket MCP cục bộ giữa tiến trình agent và `wb-worker mcp` (cổng duyệt lệnh shell, mục 03 §6) nằm trong sandbox và không phải IPC daemon và worker.
- **Correlation ID**: một giá trị cho cả `WorkflowRun`. **Causation ID**: id của command hoặc event gây ra event này (G-18).

Bảo mật
- **Execution policy**: luật filesystem, network, shell, tool, secret, giới hạn. **Policy snapshot**: bản đóng băng gắn vào một `AgentExecution` lúc tạo `AgentExecution` (chuyển E2 của mục 05), cùng transaction; dispatcher chỉ đọc và chép snapshot vào `DISPATCH_TASK`; worker chỉ thấy snapshot.
- **Egress proxy**: proxy allowlist trong tiến trình daemon, một listener mỗi execution (ADR-0011). **Proxy công ty**: proxy HTTP CONNECT của mạng doanh nghiệp. **Edge proxy**: reverse proxy hoặc load balancer do operator đặt trước control plane. Ba từ này không thay nhau (mục 01 §1).
- **Listener UI**: HTTP JSON, SSE, file tĩnh của web UI và `/metrics`. **Listener node**: gRPC có mTLS cho daemon (mục 01 §5.3).
- **Hồ sơ cô lập**: `process` hoặc `container` (ADR-0003). **Workload tin cậy**: repo của chính người dùng trên node cá nhân của họ, sau khi họ xác nhận quyền; mọi thứ khác là không tin cậy.
- **Chế độ credential**: `cli-login` hoặc `api-key` (ADR-0007).
- **Evidence** (`EvidenceArtifact`): file hoặc bản ghi do worker tạo, có hash, gắn với execution, truy xuất được.

Triển khai (các trục độc lập, G-15)
- **Kiểu triển khai control plane**: `self-hosted` (P0) hoặc `SaaS` (sau).
- **Vị trí control plane**: **local** (control plane và Postgres chạy trên máy dev) hoặc **hosted** (control plane chạy trên server). Chỉ nói về control plane.
- **Loại node**: `personal` hoặc `shared` (xem Execution node). Luật cô lập và credential gắn với loại node, không với vị trí control plane (ADR-0003, ADR-0007).
- **Vỏ desktop**: ứng dụng Tauri mở web UI từ control plane (ADR-0012, accepted, điều kiện spike SP-07); là client, không chứa control plane trong P0.
- **Spike**: thử nghiệm có thời hạn để trả lời một câu hỏi; kết quả là ghi chú, không phải mã giao. Mã SP-01 đến SP-08 ở mục 10 §4; S-01 đến S-11 là các câu của SP-01 (mục 08 §7), S-03a là SP-02 (mục 03 §11.5).

## 3. Bảng quyết định

Trạng thái theo từng điểm của ADR ghi ở dòng Status của chính ADR; bảng này tóm tắt. "accepted (Q-xx)" = PM duyệt ngày 2026-12-14 theo câu trả lời mặc định Q-xx. "accepted (PM, ĐX-nn)" = PM duyệt ngày 2026-12-14 khi duyệt cả nhóm (i) của ĐX. "accepted (EM, ĐX-nn)" = EM chấp nhận kỹ thuật, nhóm (ii). "accepted (PM, ĐX-67)" = PM duyệt ngày 2026-12-15 các điểm còn proposed của ADR-0001 đến ADR-0007. "proposed" = chưa có câu trả lời duyệt. Bảng chỉ có các quyết định có ADR và ba mục ĐX có điều kiện; các mục nhóm (i) khác không có ADR (ĐX-01, 11, 13 đến 16, 46, 61, 64, ...) ở `00-gaps.md`.

| ID | Nội dung | Trạng thái | ADR | Ai quyết |
|---|---|---|---|---|
| AD-001 đến AD-005 | Hybrid và extensible theo goal §4 | accepted (goal) | không | PM |
| AD-006 | BYOM | accepted | 0007 | PM |
| AD-007 | Self-hosted trước, SaaS sau | accepted | không | PM |
| AD-008 | gRPC + mTLS, daemon quay ra (đường lùi unary bỏ khỏi P0 theo ADR-0019) | điểm 2 (enroll bằng token + CSR, CA nội bộ) accepted (Q-11); điểm 6 bị ADR-0019 thay; điểm 1, 3, 4, 5, 7 accepted (PM, ĐX-67); connector proxy công ty chờ SP-04 | [0002](../adr/0002-daemon-connectivity-grpc-mtls-outbound.md) | kiến trúc sư đề xuất, PM duyệt |
| AD-009 | Cô lập lai theo OS, mạng qua proxy allowlist | điểm 3 (OS mục tiêu) accepted có điều kiện spike (Q-10; macOS `process` chỉ khi SP-01 đạt); node dùng chung chỉ Linux accepted (PM, ĐX-07); điểm 1, 2, 4 đến 7 accepted (PM, ĐX-67), giữ điều kiện spike: điểm 6 là SP-01, đã có kết quả: PM chấp nhận kết cục 3 cho `cli-login` trên macOS (2026-12-15, "SP-01: (a)"), nên macOS không có `process` cho `cli-login`; `process` macOS cho `api-key` chưa kiểm, chưa quyết; `container` trên macOS và Windows chờ S-09, Linux chờ SP-08 | [0003](../adr/0003-worker-isolation-per-os-sandbox.md) | kiến trúc sư đề xuất, PM duyệt |
| AD-010 | `WorkflowBackend`, native trên Postgres | điểm 5 (Postgres qua compose, không store nhúng) accepted (Q-12); rẽ nhánh sang P1 accepted (PM, ĐX-60); điểm 1 đến 4 accepted (PM, ĐX-67); trait đóng băng sau SP-06 | [0004](../adr/0004-workflow-backend-abstraction-native-postgres.md) | kiến trúc sư đề xuất, PM duyệt |
| AD-011 | Rust toàn bộ backend | phần 1 accepted (AD-011); phần 2, 3 accepted (Q-24); phần 4, 5 accepted (PM, ĐX-67), giữ điều kiện SP-02 cho sự kiện về CLI và SP-05 (G2) cho hợp đồng adapter | [0001](../adr/0001-rust-backend-out-of-process-agent-adapters.md) | PM; adapter: kiến trúc sư đề xuất, PM duyệt |
| AD-006 cơ chế | `cli-login` trên node cá nhân, `api-key` mã hoá trên hosted | điểm 1, 2, 4 và ý đầu điểm 3 accepted có điều kiện spike (Q-15, Q-19; macOS `cli-login` sau SP-01: kết cục 3, PM chấp nhận 2026-12-15, `cli-login` không chạy trên macOS); gạch đầu dòng 4 của điểm 3 bị ADR-0016 thay (PM, ĐX-59); gạch đầu dòng 2, 3, 5 của điểm 3 accepted (PM, ĐX-67), theo dạng ADR-0011 làm rõ (ĐX-12) | [0007](../adr/0007-byom-credential-handling.md) | kiến trúc sư đề xuất, PM duyệt; pháp lý: PM (Q-19) |
| Event | Stream, seq, outbox, lease, fence | điểm 1, 2 và việc bỏ `START_WORKER` ở điểm 4 accepted (Q-24); điểm 1 và 6 bị ADR-0008 thu hẹp (PM, ĐX-18); điểm 3, phần còn lại của điểm 4, điểm 5 đến 8 accepted (PM, ĐX-67) theo dạng ADR-0008, 0015, 0018 sửa | [0005](../adr/0005-event-store-sequencing-lease-fencing.md) | kiến trúc sư đề xuất, PM duyệt |
| Frontend | React + design system cũ | accepted | không | PM |
| Repo | Monorepo, sao chép design system một lần | điểm 2 accepted (Q-05); dòng `apps/desktop` bị ADR-0012 thu hẹp (PM, ĐX-05); điểm 1, 3, 4, 5 accepted (PM, ĐX-67) | [0006](../adr/0006-repo-layout-and-design-system-carryover.md) | kiến trúc sư đề xuất, PM duyệt |
| Shell | Tauri | accepted | không | PM |
| Stream `node`, fence theo loại stream | Thêm stream do control plane ghi; event fence cũ xử lý theo loại stream (D-12) | accepted (PM, ĐX-18) | [0008](../adr/0008-node-stream-and-fencing-by-stream-type.md) | kiến trúc sư đề xuất, PM duyệt |
| IPC worker | stdio có frame; worker chết theo daemon, không nhận nuôi lại | accepted (PM, ĐX-02; hệ quả đã chấp nhận); EOF stdin trong `container`: có khi `StdinOnce = true` (SP-08, 2026-12-24) | [0009](../adr/0009-worker-ipc-stdio-workers-die-with-daemon.md) | kiến trúc sư đề xuất, PM xác nhận hệ quả |
| Xác thực, audit | Tài khoản cục bộ, session cookie, chuỗi hash audit | accepted (PM, ĐX-41); cookie `Secure` trên loopback đã kiểm một phần ở M1 (ĐX-58 còn mở: WKWebView); chuỗi audit sau DoD (ĐX-62) | [0010](../adr/0010-local-accounts-sessions-audit-hash-chain.md) | kiến trúc sư đề xuất, PM duyệt |
| Đường secret | `FetchSecret` gắn execution và fence; `WB_MASTER_KEY_FILE`; egress proxy mỗi execution | accepted (PM, ĐX-12) | [0011](../adr/0011-secret-path-fetchsecret-daemon-held-egress-proxy.md) | kiến trúc sư đề xuất, PM duyệt |
| Vỏ Tauri | Tải UI từ control plane | accepted, điều kiện spike: SP-07 (PM, ĐX-05); làm sau DoD (ĐX-62) | [0012](../adr/0012-tauri-loads-ui-from-control-plane.md) | kiến trúc sư đề xuất, PM duyệt |
| Command và event thêm | `RESOLVE_APPROVAL`, vai mới của `UPLOAD_ARTIFACT`, 7 event mới, mở rộng D-02 (D-10, D-11, D-13) | accepted (PM, ĐX-57) | [0013](../adr/0013-command-catalogue-and-event-additions.md) | kiến trúc sư đề xuất, PM duyệt |
| Enroll | `Enroll` chạy khi chưa có chứng chỉ client; mTLS bắt buộc ở tầng ứng dụng | accepted, điều kiện spike: SP-03 (PM, ĐX-03); SP-03 đạt trên macOS arm64, còn chạy lại trên Linux; Linux khác kết quả thì thêm listener chỉ cho `Enroll` | [0014](../adr/0014-enroll-without-client-certificate.md) | kiến trúc sư đề xuất, PM duyệt; security-reviewer xem |
| Artifact storage | Thư mục trên máy control plane, địa chỉ theo hash nội dung; kho object để sau | accepted (EM, ĐX-34) | không (mục 07 §8) | kiến trúc sư |
| Gắn message vào node và fence | Mọi message nêu execution phải đến từ node đang giữ nó, với cặp đã gửi, và mọi id trong payload cũng thuộc node đó; subagent dùng fence gốc; hàng giữ chỗ `fenced`, `quarantined` có trần; quota theo node là điều khiển luồng; `Rejected` trên stream worker kết thúc execution | accepted (PM, ĐX-18) | [0015](../adr/0015-execution-messages-bound-to-node-and-fence.md) | kiến trúc sư đề xuất, PM duyệt; security-reviewer xem |
| Relay credential `api-key` | Key không vào sandbox; daemon gắn key trong relay của egress proxy theo tám luật; giai đoạn tạm chỉ cho người có `secret.write`, thực thi bằng `WB_API_KEY_RELAY_VERIFIED` | accepted, điều kiện spike: SP-02 câu 10 (PM, ĐX-59); tới khi đạt và bật `WB_API_KEY_RELAY_VERIFIED`, giữ giai đoạn tạm | [0016](../adr/0016-api-key-credential-relay.md) | kiến trúc sư đề xuất, PM duyệt; security-reviewer xem |
| Luật PKI | Token đăng ký lại, EKU, hostname, phát hiện dùng lại serial, kích hoạt node dùng chung có đối chiếu khoá, chuyển trạng thái khi enroll lại và bật lại, token qua stdin | accepted (PM, ĐX-03) | [0017](../adr/0017-pki-enrollment-and-certificate-rules.md) | kiến trúc sư đề xuất, PM duyệt; security-reviewer xem |
| Nối lại, ân hạn, gửi lại outbox | Chờ replay hai lease kể từ lần tiến gần nhất, neo theo execution, có trần; ân hạn = trần backoff + lease, cả sau khi mất Postgres; luôn gửi lại `DISPATCH_TASK` chưa có biên nhận, làm mới hạn khi gửi lần đầu; node vừa từ chối chỉ bị loại khi còn node khác; giờ server trong `Welcome` | accepted (EM, kỹ thuật, ĐX-65); có hiệu lực cùng ADR-0005 điểm 3 đến 7 và ADR-0002 điểm 5 (accepted, PM, ĐX-67) | [0018](../adr/0018-reconnect-grace-and-outbox-resend.md) | kiến trúc sư |
| Bỏ `Poll`/`Report` | P0 chỉ có gRPC stream; thay ADR-0002 điểm 6 | accepted (PM, ĐX-63) | [0019](../adr/0019-drop-poll-report-fallback-from-p0.md) | kiến trúc sư đề xuất, PM duyệt |
| Duyệt trước dispatch cho AC-17 | Bước duyệt ở mức `WorkflowTask` trước dispatch vào P0 | accepted có điều kiện (PM, ĐX-09): chỉ áp dụng khi SP-02 câu 7 và đường lùi A trượt | không (mục 05 §7) | PM |
| Subagent ở `api-key` | Nếu `--bare` bỏ subagent, AC-08 chỉ chứng minh với `cli-login` | accepted có điều kiện (PM, ĐX-10): chỉ áp dụng khi SP-02 câu 4 trượt. SP-02 (2026-12-15, `claude` 2.1.346): `--bare` không gửi tool delegate, nên hệ quả xảy ra cho `cli-login`; với `api-key` chưa thấy phản hồi của mô hình (cần API key thử), chưa chốt | không (mục 03 §11.2) | PM |
| Chuỗi audit tạm | Từ M1: `hash` = SHA-256 không khoá của `prev_hash` và JSON chuẩn hoá; chuỗi HMAC sau DoD bắt đầu đoạn mới | accepted (PM, 2026-12-15, WB-003 PM-3 (b)) | [0020](../adr/0020-interim-unkeyed-audit-chain.md) | kiến trúc sư đề xuất, PM duyệt |
| Phạm vi DoD | DoD trên Linux `process` và `container`; macOS `process`, chuỗi audit, vỏ Tauri sau DoD | accepted (PM, ĐX-62); macOS `process` cho `cli-login` bỏ (SP-01 kết cục 3, 2026-12-15); cho `api-key` chưa kiểm, chưa quyết | không (mục 10 §10) | PM |

## 4. Cargo workspace (chỉ tên)

Luật: chỉ tách crate khi từ hai binary trở lên dùng, hoặc khi cần biên dịch riêng. Còn lại là module trong binary.
- `wb-domain` (lib): entity, ba máy trạng thái, lớp lỗi, kiểu policy snapshot; không IO.
- `wb-proto` (lib): mã sinh từ `proto/`, envelope Command và `PlatformEvent`.
- `wb-store` (lib): truy cập Postgres và migration đánh số.
- `wb-workflow` (lib): Native Orchestration, trait `WorkflowBackend`, triển khai native (spike Temporal sau cờ biên dịch).
- `wb-server` (bin): module `api` (HTTP JSON + SSE), `node_gateway` (gRPC), `dispatcher`, `projects`, `agent_registry`, `policy`, `artifacts`.
- `wb-daemon` (bin): module `enroll`, `session`, `spool`, `supervisor`, `sandbox` (linux, macos, container), `egress_proxy`.
- `wb-worker` (bin): module `adapter` (trait, `claude_code`, `acp`), `events`, `artifacts`.
- Crate chỉ dùng cho test, không phát hành: `wb-fake-agent` (agent giả, mục 03 §13), `wb-acceptance` (harness acceptance và tiêm lỗi, mục 10 §7).
- Ngoài backend: crate Tauri trong `apps/desktop/` (ADR-0006, thu hẹp bởi ADR-0012).

## 5. Bản đồ tài liệu (10 mục của goal §12)

Luật chung cho người viết: dùng glossary trên; trích ADR thay vì chép lại; chỗ tự điền ghi "đề xuất của kiến trúc sư" và thêm vào `00-gaps.md`; cập nhật hàng tương ứng trong `00-traceability.md`. Dòng "Sở hữu" là thứ chỉ mục đó định nghĩa; mục khác chỉ tham chiếu. Dòng "Chứng minh" chỉ nêu mục chính; danh sách đầy đủ ở `00-traceability.md`. Đường upload artifact: mục 04 và 06 (G-21). Xác thực người dùng: mục 08 (G-22).

**01-system-context-deployment.md**
- Nội dung: sơ đồ ngữ cảnh (người dùng, web UI, Tauri, control plane, Postgres, node, nhà cung cấp mô hình); topology local và hosted; node cá nhân và dùng chung.
- Quyết định nền: ADR-0002, 0004, 0006, 0007; AD-007.
- Sở hữu: danh sách listener và cổng, vùng tin cậy, cấu hình triển khai tối thiểu (compose).
- Không làm: chi tiết giao thức (06), sandbox (08).
- Chứng minh: AC-02 (phần triển khai), AP-10.

**02-component-module-boundary.md**
- Nội dung: ánh xạ 12 component của source §1 và Artifact Storage vào binary, crate, module (mục 4 ở trên); luật phụ thuộc giữa crate; extension point.
- Quyết định nền: ADR-0001, 0004, 0006; G-01.
- Sở hữu: danh sách route API cho UI (HTTP JSON + SSE) và công cụ sinh kiểu TypeScript.
- Không làm: trường dữ liệu (07), message gRPC (06).
- Chứng minh: AC-01, AC-16 (đường API), AP-01, AP-04, AP-08, anti-pattern microservices.

**03-agent-runtime-adapter-spec.md**
- Nội dung: trait `AgentFrameworkAdapter`; ánh xạ vòng đời `AgentExecution`; adapter `claude-code` (NDJSON sang event, cancel, healthCheck); kế hoạch spike `acp`; subagent (G-13).
- Quyết định nền: ADR-0001, 0007; G-04, G-13.
- Sở hữu: trường `AgentExecutionInput/Output`, giao thức adapter, contract test trên bản ghi NDJSON.
- Không làm: sandbox (08), spawn worker (04).
- Chứng minh: AC-06, AC-07, AC-08, AP-04, anti-pattern trừu tượng hoá sớm.

**04-daemon-worker-process.md**
- Nội dung: vòng đời daemon (enroll, session, heartbeat, capability và capacity); spawn, giám sát, dọn worker; chuẩn bị workspace; luồng xác nhận quyền local.
- Quyết định nền: ADR-0002, 0003, 0005, 0009, 0015, 0016, 0017, 0018.
- Sở hữu: IPC daemon và worker, spool, mã thoát của worker, vị trí tiến trình egress proxy.
- Không làm: nội dung profile sandbox (08), envelope event (06).
- Chứng minh: AC-02, AC-03, AC-05, AC-11, AP-02, AP-03, anti-pattern daemon chạy AI task.

**05-workflow-state-machine-durable-execution.md**
- Nội dung: bảng chuyển trạng thái của `WorkflowRun`, `WorkflowTask`, `AgentExecution`; approval; huỷ; xử lý lease hết hạn; danh sách điểm crash phải test.
- Quyết định nền: ADR-0004, 0005, 0015, 0018; G-16.
- Sở hữu: ba bảng trạng thái, các thao tác của trait `WorkflowBackend`, trường retry của task và tác dụng của 4 lớp retry (source §17.3).
- Không làm: lớp lỗi (09), bảng dữ liệu (07).
- Chứng minh: AC-04, AC-10, AC-15, AC-16, AP-01, AP-07, anti-pattern state trong bộ nhớ.

**06-event-protocol.md**
- Nội dung: envelope `PlatformEvent` và 21 event type theo source §3, cộng D-01, D-02, D-03, D-10 đến D-13; danh mục Command (source §3, D-08, D-11); service gRPC gồm `UploadArtifact`, `FetchSecret`; handshake, ack, replay; quản lý phiên bản schema.
- Quyết định nền: ADR-0002, 0005, 0008, 0011, 0013, 0015, 0018, 0019.
- Sở hữu: envelope, từ vựng, file `.proto`.
- Không làm: bảng lưu event (07), retry (09).
- Chứng minh: AC-03, AC-09, AP-05, anti-pattern WebSocket là transport duy nhất.

**07-schema-data-ownership.md**
- Nội dung: 14 entity và bảng hỗ trợ (G-08); bên ghi duy nhất của từng bảng; khoá tenancy (organization, workspace, project); luật migration; lưu giữ; artifact storage.
- Quyết định nền: ADR-0004, 0005, 0007.
- Sở hữu: bảng và cột.
- Không làm: máy trạng thái (05), envelope (06).
- Chứng minh: AC-01, AC-13, AP-09.

**08-security-sandbox.md**
- Nội dung: mô hình quyền 8 tầng; trường policy snapshot; chi tiết hồ sơ `process` theo OS và `container`; proxy allowlist; secret và BYOM; PKI mTLS (G-11); audit; threat model, gồm chuỗi hook của repo và kế hoạch spike Seatbelt.
- Quyết định nền: ADR-0002, 0003, 0007, 0010, 0014, 0016, 0017.
- Sở hữu: schema policy snapshot, threat model.
- Không làm: vòng đời worker (04).
- Chứng minh: AC-12, AP-06, anti-pattern tool access không giới hạn.

**09-error-handling-observability.md**
- Nội dung: bảng 10 loại lỗi của source §4 với lớp retry, cộng hai hàng bổ sung (G-23); ánh xạ mã lỗi sang lớp retry (trường retry của task và tác dụng của từng lớp thuộc mục 05 §6); log có cấu trúc; metric; redaction; thu evidence.
- Quyết định nền: ADR-0005; G-02, G-18.
- Sở hữu: bảng lỗi, quy ước correlation và causation.
- Không làm: chuyển trạng thái (05).
- Chứng minh: AC-11, AC-13, AC-14.

**10-implementation-plan-acceptance-tests.md**
- Nội dung: spike SP-01 đến SP-08 (Seatbelt và S-03a đầu tiên), cổng đóng băng hợp đồng, mốc M0 đến M6, check CI, ánh xạ WS-01 đến WS-08 vào crate; bộ test chấp nhận AT-01 đến AT-17; Definition of Done.
- Quyết định nền: mọi ADR.
- Sở hữu: một test tự động cho mỗi AC đúng loại xác minh của source §6 (cột "Xác minh" trong `00-traceability.md`), gồm đường thất bại (worker crash, mất kết nối, restart control plane); cơ chế tiêm lỗi; kiểm danh sách kết quả mong đợi của kịch bản tham chiếu (source §5).
- Không làm: thiết kế lại quyết định của mục khác.
- Chứng minh: AC-16 và định nghĩa xong P0.

## 6. Việc kế tiếp: spike (thứ tự theo mục 10 §4, §5)

Chưa viết mã sản phẩm. Kết quả spike là ghi chú trong `docs/p0/spikes/`, không phải mã giao. Vai trò chủ là đề xuất của kiến trúc sư (mục 10 không gán chủ); EM gán khi mở ticket. `tech-researcher` không chạy lệnh nên không làm chủ spike.

1. **SP-01 Seatbelt lồng nhau** (macOS, 3 ngày công, M0). Chủ: `backend-engineer` (WS-05); `security-reviewer` duyệt profile SBPL. Chặn: đóng M0 (phép kiểm M0 đòi ghi chú spike đã merge). Quyết hồ sơ `process` và `cli-login` trên macOS; theo ĐX-62 hai thứ này làm sau DoD, nên kết quả không chặn DoD. **Trạng thái 2026-12-15: phần quyết định xong; PM chấp nhận kết cục 3 cho `cli-login` trên macOS `process`** ("SP-01: (a)"; `00-gaps.md` duyệt lần 6, ĐX-47, ĐX-48): credential nằm trong login Keychain, profile phải mở cả `login.keychain-db`; macOS không có `process` cho `cli-login`, node cá nhân macOS chỉ còn `container` với `api-key` khi bật `allow_personal_nodes` (chờ S-09). Còn lại: S-10 mục mồi trên tài khoản macOS thử, S-06 phần có API key, S-09; việc mở chưa quyết: `process` macOS cho `api-key` (cần API key thử). Trạng thái cũ, **2026-12-14: một phần.** Phần không cần CLI thật đạt (S-04, S-05, S-08, S-11; S-02 lồng nhau không được, đã xác nhận); phần quyết định (S-01, S-03, S-10 đúng nghĩa, phản ứng của CLI khi sandbox riêng tắt) chờ CLI thật + tài khoản thử hoặc một user macOS dùng riêng cho thử; S-06 cần `codex` + API key thử; S-09 cần máy có Docker Desktop hoặc Podman. Ghi chú `docs/p0/spikes/sp-01-seatbelt.md`.
2. **SP-02 sự kiện về Claude Code** (cùng phiên với SP-01, 2 ngày công, M0). Chủ: `backend-engineer` (WS-02). Chặn: đóng M0; bộ dịch NDJSON và bản ghi cho M3 (AC-06, AC-07, AC-08); câu 7 quyết đường của AC-17 ở M5 (ĐX-09); câu 4 quyết ĐX-10; câu 10 quyết relay của ADR-0016; câu 11 và 13 quyết `cli-login` trên Linux.
3. **SP-03 TLS của `tonic`** (Linux, 2 ngày công, M0). Chủ: `backend-engineer` (WS-06, WS-07). Chặn: đóng M0 và enroll ở M2 (AC-02); trượt thì thêm listener chỉ cho `Enroll` (ADR-0014). **Trạng thái 2026-12-14: đạt trên macOS arm64** (cả năm câu, `docs/p0/spikes/sp-03-tonic-tls.md`); còn chạy lại trên Linux trước khi đóng M0. Listener riêng cho `Enroll` không cần trừ khi Linux khác kết quả.
4. **SP-08 nền sandbox Linux** (3 ngày công, M0). Chủ: `backend-engineer` (WS-05), `devops-engineer` cho runner CI. Chặn: đóng M0, hồ sơ `process` Linux ở M3, AC-12 ở M6 (điều kiện DoD); trả lời EOF stdin của `container` cho ADR-0009.
5. **SP-04 connector HTTP CONNECT** (2 ngày công, sau M2). Chủ: `backend-engineer` (WS-04). Không chặn đường chính; trượt thì P0 chỉ hỗ trợ đường ra trực tiếp.

Sau đó: SP-05 `acp` (cuối M3, chặn G2 và M6), SP-06 Temporal (sau M5, chặn G3 và M6), SP-07 Tauri (trước task vỏ desktop, sau DoD, không chặn DoD).
