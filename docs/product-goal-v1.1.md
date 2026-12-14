# AI Agentic Testing Workbench: Product Goal v1.1 (bản tóm lược trung thành, PM dán ngày 2026-12-14)

Nguồn: văn bản PM dán trong phiên (Product Goal v1.1, Product Architecture v1.1, P0 Foundation Architecture). Đây là TÓM LƯỢC giữ nguyên các quyết định, bảng và con số; không phải bản chép nguyên văn. Bản đầy đủ nằm trong transcript của phiên. Bản nháp `PRODUCT-GOAL-DRAFT.md` của EM bị thay thế và đã xoá.

## 1. Định nghĩa sản phẩm
- Tên: AI Agentic Testing Workbench. Loại: AI-native Quality Engineering Platform.
- Tầm nhìn: nền tảng QE mở rộng, phân tán, AI-native, để agent tự động và kỹ sư người cộng tác suốt SDLC: hiểu, lập kế hoạch, thực thi, điều tra và cải thiện chất lượng bằng bằng chứng.
- Nguyên tắc xuyên suốt: Centralized Intelligence, Distributed Execution, Extensible Agent Runtime, Durable Orchestration.
- Định vị: KHÔNG phải wrapper của Playwright hay UI cho AI agents; là nền tảng orchestration và quality intelligence dùng nhiều agent runtime và testing engine. Test management, test automation, AI assistant, agent framework, CI/CD chỉ là capability hoặc integration bên trong.

## 2. Bảy mục tiêu sản phẩm
PG-01 Intelligent Quality Understanding · PG-02 Autonomous Quality Planning · PG-03 Multi-Agent Collaboration · PG-04 Distributed Test Execution (local, CI/CD, remote) · PG-05 Evidence-driven QA (traceability, evidence) · PG-06 Continuous Quality Intelligence · PG-07 Extensible Agentic Ecosystem (nhiều agent framework, LLM provider, tool, testing engine; không phụ thuộc LangGraph, CrewAI, OpenAI Agents SDK hay runtime riêng nào).

## 3. Phạm vi
- Core: Full SDLC QE (requirements/AC, architecture/design, code và unit, integration và API, UI và E2E, mobile, performance và security, release validation, production monitoring).
- Platform: multi-agent orchestration, runtime adapter đa framework, distributed execution, durable workflow, human-in-the-loop governance, evidence và knowledge, enterprise integrations.
- Ngoài P0: full autonomous testing mọi miền, self-healing nâng cao, tự sửa production, fine-tuning, multi-region, billing SaaS đa tenant.

## 4. Quyết định kiến trúc đã chốt (đều chọn C, Hybrid hoặc Extensible)
- AD-001 Execution: centralized orchestration + distributed runtime.
- AD-002 Orchestration: platform sở hữu workflow; agent cộng tác trong task.
- AD-003 Workflow engine: native orchestration + durable execution backend.
- AD-004 Remote execution: daemon thường trực quản lý vòng đời; worker ephemeral chạy workload.
- AD-005 Agent framework: platform mở rộng, nhiều framework qua adapter.
- Năm ranh giới: platform độc lập nơi agent chạy; workflow engine độc lập framework; framework không sở hữu workflow; daemon không chạy mọi workload; worker ephemeral không giữ state lâu.

## 5. Kiến trúc mức cao
Lớp trải nghiệm (Web, IDE extension, CLI, API) trên Control Plane tập trung (Project và Workspace, Workflow Orchestrator, Task Dispatcher, Agent Registry, Policy và Governance, Context và Knowledge, Execution Registry, Quality Intelligence) trên Durable Workflow Backend + Event Store; kênh an toàn tới các Execution Node (mỗi node: Persistent Daemon + Ephemeral Workers); hệ sinh thái test (browser, API, mobile, database, security, performance). Ban đầu có thể triển khai chung trong một modular backend.
Agent framework KHÔNG được: tạo platform workflow, đổi workflow state, bỏ qua policy, tự dispatch sang node khác, tự kết luận cả workflow thành công. Chỉ thực hiện task contract.

## 6. P0 Foundation
- Mục tiêu P0: nền thực thi agent an toàn, mở rộng, phân tán với orchestration tập trung, trạng thái bền, framework agent cắm được, worker ephemeral cô lập. P0 KHÔNG cần chứng minh AI tự test cả ứng dụng; chứng minh quản lý và chạy MỘT AI task từ đầu đến cuối đáng tin cậy.
- P0 phải chứng minh 10 điều: tạo project; đăng ký và theo dõi node; dispatch task tới node; tạo worker ephemeral; chạy agent qua framework adapter; agent phối hợp subagent trong task; gửi event và kết quả về control plane; khôi phục workflow khi worker hoặc daemon gián đoạn; quản lý permission và policy; thu log, output, evidence.
- 4 boundary, 12 component: Control Plane (API Gateway, Project Service, Workflow Orchestrator, Task Dispatcher, Agent Registry, Policy Engine); Durability và Communication (Workflow Backend, Event Store, Message Transport, Artifact Storage); Execution Node (Node Daemon, Worker); Extensibility (Framework Adapters, LLM Provider Adapters, Tool Adapters, Testing Adapters). P0 gộp thành một modular backend + một executable daemon + một executable worker, không làm 12 microservice.
- Agent runtime: giao diện `AgentFrameworkAdapter` (validate, execute, cancel, healthCheck) với `AgentExecutionInput/Output`; vòng đời chuẩn do platform sở hữu: Created, Queued, Assigned, Running, Waiting, Completed hoặc Failed hoặc Cancelled; trạng thái riêng của framework không lan vào domain core. Subagent: một cấp trong P0, không vượt quyền của parent, parent tổng hợp kết quả.
- Daemon: đăng ký node, heartbeat, báo capability và capacity, nhận task, tạo và giám sát worker, thu event, báo sức khoẻ node; không chứa logic testing. Worker: nạp agent, khởi tạo adapter, chạy, gọi tool được phép, stream event, upload artifact, thoát và dọn.
- Cô lập: process là mức nền; container cho workload không tin cậy; giới hạn CPU, bộ nhớ, thời gian; workspace riêng; network policy; allowlist tool; tiêm secret có kiểm soát. Không chạy với toàn quyền user; chạy local trên máy dev phải xác nhận quyền truy cập repo, filesystem, shell.
- Giao tiếp: control channel Platform và Daemon (gRPC hoặc HTTPS, daemon kết nối RA ngoài, mTLS, reconnect với backoff); daemon và worker qua IPC cục bộ; kênh event worker hoặc daemon tới platform. Event: at-least-once, idempotent, có sequence, dedupe, bền, có replay. WebSocket/SSE chỉ để cập nhật UI; event log bền mới là nguồn sự thật. Có envelope `PlatformEvent`, từ vựng event (Node, Task, Execution, Agent, Evidence, Approval) và tách Command khỏi Event (command có id, idempotency key, deadline, authorization).
- Workflow: lớp Native Orchestration (định nghĩa, task graph, phụ thuộc, rẽ nhánh, human approval, agent orchestration) trên Durable Execution Backend (state bền, timer, retry, recovery). Máy trạng thái: Created, Validating, Ready, Running (Waiting for approval, Waiting for execution, Retrying, Suspended), Completed, Failed, Cancelled. Workflow không được mất khi control plane restart, daemon mất kết nối, worker crash, mạng đứt, timeout, người dùng đóng trình duyệt, framework ném lỗi. Chưa khoá backend: đánh giá native, Temporal, Restate sau một abstraction `WorkflowBackend`.
- Dữ liệu P0: 14 entity (Organization, Workspace, Project, ExecutionNode, NodeCapability, AgentDefinition, AgentFramework, WorkflowDefinition, WorkflowRun, WorkflowTask, AgentExecution, WorkerInstance, PlatformEvent, EvidenceArtifact). Worker không quyết định workflow state cuối cùng.
- Bảo mật: quyền theo 8 tầng (organization, workspace, project, agent, node, worker, tool, resource); mỗi task có snapshot execution policy (filesystem, network, shell cần duyệt, tool allow và deny, secret tham chiếu, giới hạn). Luật: least privilege, không shell tuỳ ý, không đụng production mặc định, không secret trong prompt hay log, không network tuỳ ý, tool call phải được cấp quyền, worker luôn cô lập, hành động đặc quyền phải audit, nội dung repo không tin cậy là dữ liệu chứ không là chỉ thị.
- Lỗi và khôi phục: bảng 10 loại lỗi; không dispatch lại task không idempotent chỉ vì daemon mất kết nối; cần execution lease hoặc fencing token; chính sách retry riêng cho infrastructure, framework, agent reasoning, testing.
- Kịch bản tham chiếu: phân tích một repository, đọc project context, tạo báo cáo, lưu evidence (chưa cần Playwright). Phải chứng minh cả đường thành công và đường worker crash.

## 7. Tám workstream P0
WS-01 Core Domain và API · WS-02 Agent Runtime Abstraction · WS-03 Workflow Orchestration · WS-04 Execution Node và Daemon · WS-05 Ephemeral Worker Runtime · WS-06 Event Protocol và Communication · WS-07 Security và Permission · WS-08 Observability và Evidence.

## 8. Tiêu chí chấp nhận P0 (16)
AC-01 tạo organization, workspace, project · AC-02 đăng ký và quản lý node · AC-03 heartbeat và reconnect · AC-04 dispatch task tới node · AC-05 daemon tạo worker ephemeral · AC-06 worker chạy agent qua adapter · AC-07 ít nhất một framework adapter · AC-08 agent delegate subtask · AC-09 event persist và dedupe · AC-10 workflow sống sót sau restart platform · AC-11 worker crash được phát hiện và xử lý · AC-12 worker không vượt execution policy · AC-13 evidence lưu và truy xuất · AC-14 log có correlation ID · AC-15 huỷ task an toàn · AC-16 một workflow từ submit đến report. Định nghĩa xong P0: user submit AI task từ Workbench, workflow bền, chọn node, daemon nhận, worker cô lập chạy agent qua adapter, event ghi lại, kết quả và evidence lưu, khôi phục được, quyền được thực thi lúc chạy, có test tự động cho đường thành công và thất bại.

## 9. Ràng buộc kiến trúc (AP-01 đến AP-10) và 8 anti-pattern
AP: platform sở hữu workflow state; worker ephemeral; daemon sở hữu vòng đời worker; adapter thay được; event bền và idempotent; mọi thực thi theo policy; workflow resume được; testing engine cắm được; evidence truy vết được; control plane và node ghép lỏng.
Tránh: agent runtime sở hữu workflow engine; daemon chạy thẳng AI task; state workflow trong bộ nhớ backend; WebSocket là transport duy nhất; microservices quá sớm; trừu tượng hoá mọi framework trước khi có cái thật (một adapter đầu và một adapter thứ hai để kiểm chứng); agent tool access không giới hạn; lẫn Agent Execution với Test Execution.

## 10. Roadmap v1.1
P0 Agentic Foundation (trên) · P1 Autonomous Testing Core (Requirement Analyst, Test Planner, Test Generator, Browser và API Testing Agent, Playwright adapter, quản lý test case và test run, báo cáo cơ bản) · P2 Multi-Agent Quality Intelligence (cộng tác nâng cao, exploratory, RCA, regression, flaky, đề xuất self-healing, CI/CD) · P3 Full SDLC QE (mobile, performance, security, accessibility, kiến trúc, release readiness) · P4 Enterprise (distributed nâng cao, governance, đa dự án, private network, production monitoring, analytics).

## 11. Quyết định còn mở (AD-006 đến AD-011)
AD-006 LLM provider: single, multi, BYOM · AD-007 Control plane: SaaS, self-hosted, hybrid · AD-008 Kết nối daemon: gRPC, WebSocket, hybrid · AD-009 Cô lập worker: process, container, hybrid · AD-010 Workflow backend: native, Temporal, Restate, hybrid · AD-011 Ngôn ngữ chính: Rust, TypeScript, Go, hybrid. Khuyến nghị trong tài liệu (ứng viên, chưa chốt): Control Plane = modular backend + PostgreSQL + durable workflow backend; Daemon = Rust hoặc Go; Worker = process hoặc container cô lập với adapter; gRPC cho control; process isolation cho workload tin cậy, container cho không tin cậy.

## 12. Bước tiếp theo theo chính tài liệu
P0 Architecture Deep Dive (10 mục: system context và deployment, component và module boundary, agent runtime contract và adapter spec, daemon và worker process, workflow state machine và durable execution, event protocol, schema và data ownership, security và sandbox, error handling và observability, kế hoạch triển khai P0 và acceptance test). Chưa sang implementation cho đến khi P0 Architecture được review và duyệt. P0 Architecture v1.0 là baseline kỹ thuật; Product Goal v1.1 và Product Architecture v1.1 là baseline định hướng dài hạn; hai cấp quản lý độc lập.

## 13. Quyết định của PM sau khi dán goal
- 2026-12-14: AD-011 (ngôn ngữ chính): BACKEND DÙNG RUST, cho nhẹ (lời PM: "BE dùng rust cho nhẹ"). Phạm vi chính xác (control plane, daemon, worker, hay chỉ một phần) và quan hệ với mã TypeScript hiện có: chờ kiến trúc sư đề xuất, PM duyệt.
- 2026-12-14: phạm vi Rust = TOÀN BỘ backend (lời PM: "toàn bộ BE"): control plane, daemon, worker và mọi phần server. Giao diện web và vỏ desktop không thuộc 'BE'. Cách xử lý adapter của agent framework (nhiều framework là Python hoặc TypeScript) và mã TypeScript hiện có: kiến trúc sư đề xuất.
- 2026-12-14: FRONTEND giữ React và design system hiện tại (lời PM: "FE design system reactjs như hiện tại"): `packages/ui` (React Aria Components, Tailwind v4, Lucide, Inter) và `apps/web` giữ làm nền; chỉ đổi lớp gọi API cho khớp backend Rust.
- 2026-12-14: repo MỚI cho nền tảng; Test Bench ĐÓNG BĂNG (chỉ sửa lỗi nặng: TB-096 icon, lỗi bảo mật). Việc đầu tiên: P0 Architecture Deep Dive (chỉ tài liệu), chưa viết mã trước khi PM duyệt. Shell desktop (Tauri hay Electron): chưa quyết.
- 2026-12-14: AD-006 = BYOM (người dùng tự mang mô hình: local dùng đăng nhập CLI có sẵn, hosted dùng API key mỗi cài đặt). AD-007 = tự cài (self-hosted) trước, SaaS sau. Vỏ desktop = Tauri (không cần trình duyệt nhúng trong phiên bản đầu).
