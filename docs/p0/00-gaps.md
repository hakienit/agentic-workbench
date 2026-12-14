# P0: khoảng trống và mâu thuẫn trong goal digest

Nguồn soát: `docs/product-goal-v1.1.md` (digest), `docs/p0/source-details.md` (chi tiết từ văn bản gốc của PM, gọi tắt "source"), `docs/p0/research-notes.md`. Mục đích: nêu ra, không lấp liếm. Mọi chỗ kiến trúc sư tự điền đều gắn nhãn **đề xuất của kiến trúc sư** và có câu hỏi cho PM kèm mặc định khuyến nghị (mục cuối). Chỗ tài liệu P0 cố ý khác source được liệt kê ở mục "Khác biệt có chủ đích" (mã D-xx).

Các file khác trong `docs/p0/` dùng mã G-xx, Q-xx, D-xx và ĐX-xx của file này.

**Trạng thái duyệt.** Ngày 2026-12-14 PM duyệt toàn bộ câu trả lời mặc định của Q-05 đến Q-24 và các khác biệt D-01 đến D-08. Những gì mới sau lần duyệt đó, gồm khác biệt D-09 đến D-17, ADR-0008 đến ADR-0019 và danh sách ĐX ở cuối file, đã chờ PM hoặc EM theo nhóm ghi ở từng mục, cho tới lần duyệt 2 bên dưới. Sau review (`review-findings.md`, 2026-12-14) thêm D-14 đến D-17, ADR-0015 đến ADR-0019, ĐX-59 đến ĐX-66, và viết lại ĐX-03, ĐX-08, ĐX-11, ĐX-12, ĐX-18, ĐX-19, ĐX-32, ĐX-34, ĐX-41, ĐX-57. Mỗi quyết định của PM có đúng một câu trả lời duyệt, nằm ở nhóm (i) của danh sách ĐX; Q-25 chỉ là mục lục. Review lần 2 (`review-findings.md` §D, §E) không thêm quyết định mới cho PM và không đổi câu trả lời duyệt nào; mô tả của ĐX-03, ĐX-18, ĐX-59 (nhóm i) và ĐX-34, ĐX-35, ĐX-47, ĐX-49, ĐX-65, ĐX-66 (nhóm ii, iii) được cập nhật theo nội dung mới của ADR-0015 đến ADR-0018.

**Duyệt lần 2 (2026-12-14).** PM trả lời "duyet" cho câu "Duyệt mặc định toàn bộ nhóm (i) của ĐX". Đã duyệt theo mặc định: mọi mục nhóm (i) (ĐX-01, 02, 03, 05, 07, 09, 10, 11, 12, 13, 14, 15, 16, 18, 41, 46, 57, 59, 60, 61, 62, 63, 64), khác biệt D-09 đến D-17, và ADR-0008 đến ADR-0017, ADR-0019 theo bảng Q-25. Điều kiện spike mà ADR hay mục ĐX gắn kèm vẫn giữ nguyên (xem mục "Đã duyệt" bên dưới). EM chấp nhận nhóm (ii), gồm ADR-0018 (ĐX-65). Nhóm (iii) vẫn chưa xác minh, chờ spike. **Chưa duyệt**: các điểm còn "proposed" của ADR-0001 đến ADR-0007 không nằm trong mục ĐX nào, nên lần duyệt này không phủ chúng (mục "Chưa có câu trả lời duyệt" ở cuối file).

## Khoảng trống

**G-01. "12 component" nhưng digest liệt kê 16.** Đã giải quyết bằng văn bản gốc (source-details.md §1): 12 là bảng trách nhiệm (API Gateway, Project Service, Workflow Orchestrator, Task Dispatcher, Agent Registry, Policy Engine, Workflow Backend, Event Store, Message Transport, Node Daemon, Worker Runtime, Framework Adapter). Artifact Storage và 3 nhóm adapter còn lại (LLM Provider, Tool, Testing) không được đếm. Cách đọc trước đây của kiến trúc sư (4 nhóm Extensibility là extension point) bị thay. P0 vẫn cần Artifact Storage cho AC-13: là module `artifacts` của `wb-server`, không phải component thứ 13.

**G-02. "Bảng 10 loại lỗi".** Đã giải quyết bằng văn bản gốc (source-details.md §4): Platform unavailable, Daemon disconnected, Worker crash, Framework exception, LLM provider unavailable, Tool timeout, Event delivery failure, Artifact upload failure, Duplicate event, Worker orphaned. Mục 09 dùng đúng bảng này. Phần còn mở chuyển sang G-23.

**G-03. Trường của `PlatformEvent`.** Đã giải quyết bằng văn bản gốc (source-details.md §3): envelope, 21 event type, quy tắc thứ tự, command ví dụ. Mục 06 dùng đúng tên trường của source. Phần thêm và phần đổi: D-01, D-02, D-03.

**G-04. Trường của `AgentExecutionInput/Output`.** Đã giải quyết bằng văn bản gốc (source-details.md §2), trừ các kiểu con `AgentError`, `ToolDefinition`, `Permission`, `ResourceUsage`, `AgentExecutionContext`, `AdapterHealth`: source không định nghĩa. Mục 03 định nghĩa chúng (đề xuất của kiến trúc sư). Output giữ đúng source; evidence và subagent đi qua event `EVIDENCE_CREATED`, `AGENT_DELEGATED`. Phần thêm vào input: D-06.

**G-05. Bố cục repo: goal dòng 67 và 68 mâu thuẫn.** Dòng 67 giữ `packages/ui` và `apps/web` "làm nền"; dòng 68 nói repo MỚI và Test Bench đóng băng. Cách đọc áp dụng: "làm nền" là sao chép một lần vào repo mới có ghi nguồn gốc, không phải phụ thuộc sống vào Test Bench. Xem ADR-0006. Câu hỏi: Q-05.

**G-06. §11 và §13 lệch nhau; dòng 68 và 69 lệch nhau.** §11 vẫn ghi AD-006, AD-007, AD-011 là mở; §13 đã chốt. Dòng 68 nói shell desktop chưa quyết, dòng 69 chốt Tauri. Cách đọc áp dụng: quyết định mới nhất trong §13 thắng (Tauri). Kiến trúc sư không sửa digest; EM nên ghi chú vào digest.

**G-07. AP-01 đến AP-10 không đánh số trong digest §9.** Đã giải quyết bằng văn bản gốc (source-details.md §5): thứ tự trùng với giả định; `00-traceability.md` dùng đúng tên tiếng Anh của source.

**G-08. 14 entity thiếu các đối tượng mà hành vi P0 đòi.** Không có: người dùng và membership/role (cần cho quyền 8 tầng và AC-01), snapshot execution policy, approval (máy trạng thái có Waiting for approval, từ vựng event có Approval), audit record (hành động đặc quyền phải audit), tham chiếu secret và credential BYOM, command (có id, idempotency key, deadline, authorization), lease và fence. Đề xuất của kiến trúc sư: giữ 14 entity là domain lõi; thêm bảng hỗ trợ `User`, `Membership`, `ExecutionPolicySnapshot`, `Approval`, `AuditRecord`, `SecretRef`, `Command`; lease và fence là cột của `AgentExecution` (ADR-0005). Mục 07 sở hữu. Câu hỏi: Q-08.

**G-09. Không có AC cho human approval** dù máy trạng thái và governance cần nó; source (§3) có event `APPROVAL_REQUIRED`, `APPROVAL_GRANTED`, `APPROVAL_REJECTED` và command `REQUEST_APPROVAL`, nhưng bảng xác minh (§6) cũng không có AC tương ứng. Câu hỏi: Q-09.

**G-10. Không nêu hệ điều hành mục tiêu của P0.** Quyết định độ khả thi của AC-12 (ADR-0003). Câu hỏi: Q-10.

**G-11. mTLS: cấp phát và đăng ký chứng chỉ node không được nêu.** Đề xuất của kiến trúc sư: control plane giữ CA nội bộ; admin tạo enrollment token dùng một lần, hạn ngắn; daemon tự sinh khoá, gửi CSR; chứng chỉ client hạn ngắn, gia hạn qua kênh đang mở; vô hiệu node bằng cờ trong DB kiểm ở mỗi lần kết nối. Mục 04 và 08 chốt. Xem ADR-0002.

**G-12. Chế độ local/desktop có chạy control plane trên máy dev không** (câu hỏi mở 1 của research). Ảnh hưởng ADR-0004 (Postgres hay store nhúng) và vai trò của vỏ Tauri. Câu hỏi: Q-12.

**G-13. Subagent mơ hồ.** "Agent delegate subtask" (AC-08) có thể là subagent nội bộ của framework hoặc platform dispatch task mới. §5 cấm agent tự dispatch sang node khác. Đề xuất của kiến trúc sư: P0 = subagent nội bộ framework, chạy trong cùng worker, cùng snapshot policy (không vượt quyền parent), mỗi subagent được ghi thành `AgentExecution` con có `parent_execution_id` qua event. Source (§2, §3) ủng hộ hướng này một phần: adapter chịu trách nhiệm "tích hợp subagent", có event `AGENT_DELEGATED`; nhưng không nói subagent có bản ghi riêng hay không (D-07). Mục 03 chốt. Câu hỏi: Q-13.

**G-14. Phạm vi lớp trải nghiệm trong P0 không rõ.** AC-16 nói "submit từ Workbench". Đề xuất của kiến trúc sư: P0 có API + web UI tối thiểu (project, node, submit task, xem run và event, xem evidence); CLI và IDE extension ngoài P0. Câu hỏi: Q-14.

**G-15. Từ "local", "hosted", "self-hosted", "SaaS", "desktop" chồng nghĩa.** AD-006 dùng local và hosted; AD-007 dùng self-hosted và SaaS. Đề xuất của kiến trúc sư: tách các trục độc lập trong glossary (`00-overview.md`): kiểu triển khai (self-hosted, SaaS), vị trí control plane (local, hosted), loại node (`personal`, `shared`), chế độ credential (`cli-login`, `api-key`). Luật cô lập và credential gắn với loại node. "API key mỗi cài đặt" hiểu là mỗi cài đặt control plane (không phải mỗi node). Câu hỏi: Q-15.

**G-16. Vòng đời trùng tên.** Vòng đời agent (Created, Queued, Assigned, Running, Waiting, Completed, Failed, Cancelled) và máy trạng thái workflow (Created, Validating, Ready, Running, ..., Completed) dùng chung chữ Running, Completed nhưng là hai máy khác nhau; `WorkflowTask` không có máy trạng thái riêng. Đề xuất của kiến trúc sư: ba máy trạng thái tách biệt cho `WorkflowRun`, `WorkflowTask`, `AgentExecution`, luôn ghi kèm tên entity. Mục 05 sở hữu bảng ánh xạ.

**G-17. AP-08 "testing engine cắm được" không chứng minh được trong P0** vì P0 không có testing adapter và không có entity Test Execution. Đề xuất của kiến trúc sư: P0 chỉ định nghĩa extension point và giữ tách Agent Execution với Test Execution trong glossary; chứng minh thật ở P1 (Playwright).

**G-18. Correlation ID (AC-14).** Đã giải quyết bằng văn bản gốc (source-details.md §3): `correlationId` nối workflow, task, execution; `causationId` trỏ event hoặc command gây ra nó. Cách hiện thực (đề xuất của kiến trúc sư): sinh lúc submit, một giá trị cho cả `WorkflowRun`, đi qua command, event, log. Mục 09 chốt.

**G-19. Điều khoản nhà cung cấp mô hình.** Cách đọc điều khoản Anthropic là của researcher, không phải ý kiến pháp lý; điều khoản OpenAI về dùng đăng nhập ChatGPT từ công cụ bên thứ ba chưa đọc. ADR-0007 phụ thuộc. Câu hỏi: Q-19.

**G-20. Sự kiện "Chưa xác minh" mà kiến trúc dựa vào** (mang nhãn rủi ro ở mọi nơi dùng): Seatbelt không lồng nhau (ADR-0003, phải thử đầu tiên); hành vi ALB và Azure AGC với gRPC (ADR-0002); ngày 1.0.0 và chữ "stable" của Temporal Rust SDK (ADR-0004); Restate SDK 0.13 với server 1.8 (ADR-0004); thứ tự hiển thị sequence Postgres và cách `xid8` (ADR-0005). Phương án seq/fence của research §5 là đề xuất tổng hợp, không phải chuẩn có nguồn.

**G-21. Đường upload artifact từ worker lên control plane không có chủ.** Mục 01, 04, 06, 07 đều chạm tới. Source chỉ có command `UPLOAD_ARTIFACT` và hàng lỗi "Artifact upload failure: giữ artifact tạm và retry"; không nói transport. Đề xuất của kiến trúc sư: worker ghi file evidence vào thư mục output trong workspace và báo daemon qua IPC; daemon upload bằng RPC client-streaming theo chunk trên cùng kết nối mTLS (ADR-0002), có giới hạn kích thước; control plane kiểm hash nội dung trước khi ghi `EvidenceArtifact`. Không mở listener riêng. Mục 04 sở hữu đường đi, mục 06 sở hữu RPC. Câu hỏi: Q-21.

**G-22. Xác thực người dùng vào API và UI không được nêu**, dù AC-01 và quyền 8 tầng cần nó. Đề xuất của kiến trúc sư: P0 dùng tài khoản cục bộ của control plane (mật khẩu băm, session cookie), một admin tạo lúc cài đặt; OIDC để sau. Local dùng cùng cơ chế với một tài khoản. Mục 08 sở hữu, mục 07 thêm bảng. Câu hỏi: Q-22.

**G-23. Bảng 10 loại lỗi của source thiếu hai loại mà P0 gặp.** Không có "vi phạm policy" (tool, mạng, filesystem bị chặn) dù AC-12 đòi; không có "agent không đạt kết quả" (output sai, bỏ cuộc) dù §17.3 nêu lớp retry agent reasoning. Đề xuất của kiến trúc sư: mục 09 thêm hai hàng sau 10 hàng gốc, ghi rõ là bổ sung: vi phạm policy = dừng, không retry, báo người duyệt; agent không đạt kết quả = retry theo policy của task. Mỗi hàng gốc gắn một trong 4 lớp retry. Câu hỏi: Q-23.

**G-24. Envelope của source bắt buộc `taskId` và `executionId`, nhưng từ vựng có event Node** (`NODE_REGISTERED`, `NODE_HEARTBEAT`, `NODE_UNAVAILABLE`) không thuộc task hay execution nào. Đề xuất của kiến trúc sư: hai trường này tuỳ chọn với event của node (D-02).

**G-25. Danh sách Definition of Done của văn bản gốc.** Đã giải quyết bằng review F-10: văn bản gốc có 13 mục (không phải 12 như giả định trước), chép vào `source-details.md` §7; mục 10 §10 và `00-traceability.md` §8 ánh xạ đủ 13 mục. Phạm vi nền tảng của DoD: ĐX-62.

**G-26. AC-17 có thể không có đường thiết kế trên `claude-code`.** Nếu spike S-03a (SP-02 trong mục 10) cho thấy `claude -p` không giữ được lời gọi MCP chờ duyệt, cả duyệt trong luồng lẫn đường lùi A đều không dùng được. Đường lùi B cần bước duyệt ở mức `WorkflowTask` trước dispatch, mà mục 05 §7 đang để ngoài P0. Câu hỏi: ĐX-09.

**G-27. Loại xác minh của AC-17 không có trong source §6** vì AC-17 do PM thêm theo Q-09. Mục 10 dùng "recovery test" (đề xuất). Câu hỏi: ĐX-46.

## Khác biệt có chủ đích so với văn bản gốc (source-details.md)

Source tự ghi contract TypeScript là "định hướng, chưa phải schema cuối cùng". Mỗi khác biệt dưới đây là đề xuất của kiến trúc sư. D-01 đến D-08: PM đã duyệt ngày 2026-12-14 (Q-24). D-09 đến D-17: PM đã duyệt ngày 2026-12-14 qua mục ĐX tương ứng (Q-25, duyệt cả nhóm (i)).

- **D-01** (ADR-0005; source §3): `sequence` liên tục trong một stream, không phải trong một execution. Stream của execution là một attempt (một `WorkerInstance`); daemon và `WorkflowRun` có stream riêng. Lý do: một execution có nhiều attempt do nhiều worker ghi; sequence không khoảng trống cần một bên ghi duy nhất; event của node và của run không có execution. Trong một attempt, quy tắc của source vẫn đúng.
- **D-02** (ADR-0005; source §3): envelope thêm `streamId`, `fence`, `workspaceId`, `recordedAt`; `taskId`, `executionId` tuỳ chọn với event của node. Lý do: dedupe theo `(streamId, sequence)`, fencing, khoá tenancy, đo trễ ingest; G-24.
- **D-03** (source §3): `NODE_HEARTBEAT` giữ trong từ vựng nhưng không ghi mỗi heartbeat vào event log; heartbeat mới nhất lưu trên hàng `ExecutionNode`, chỉ thay đổi trạng thái (`NODE_UNAVAILABLE`, ...) vào log. Lý do: source đòi tách domain event khỏi telemetry và message transport; heartbeat 15 s mỗi node sẽ lấn át log.
- **D-04** (ADR-0001; source §2): `AgentFrameworkAdapter` giữ đúng hình dạng source (`frameworkId`, `validate`, `execute(input, context)`, `cancel`, `healthCheck`) dưới dạng trait Rust trong worker; mỗi triển khai nói chuyện với tiến trình agent con qua stdio. Lý do: backend Rust (AD-011), framework là Python, TypeScript hoặc CLI, crash của agent không kéo worker theo.
- **D-05** (ADR-0001; source §2): `AgentFrameworkId` thêm `claude-code` và `codex`; `native` giữ chỗ, không làm trong P0. `acp` là một triển khai adapter (giao thức), không phải giá trị `AgentFrameworkId`; mỗi `frameworkId` mà nó phục vụ (`codex`, `custom`; về sau `langgraph`, `crewai`, `openai-agents` qua ACP server) được đăng ký thành một adapter riêng. Lý do: BYOM local dùng đăng nhập CLI nên runtime đầu là Claude Code, không có trong danh sách source; ADR-0001 không tự viết vòng lặp agent.
- **D-06** (ADR-0003, 0005, 0007; source §2): `AgentExecutionInput` thêm `attempt`, `fence`, `policySnapshotId`, `workspacePath`, `credentialMode`; `permissions` và `tools` được suy ra từ policy snapshot. Lý do: fencing, sandbox theo snapshot, BYOM.
- **D-07** (G-13; source §2, §3): subagent ngoài event `AGENT_DELEGATED` còn có bản ghi `AgentExecution` con chỉ để ghi nhận (không lease, không dispatch). Lý do: AC-08 cần truy vết và usage theo từng subagent.
- **D-08** (ADR-0005; source §3): `START_WORKER` không phải command từ platform; platform gửi `DISPATCH_TASK`, daemon tự quyết spawn worker. `STOP_WORKER` giữ cho dọn worker bị fencing hoặc mồ côi. Lý do: AP-03 Daemon owns worker lifecycle.
- **D-09** (mục 03 §3.1; source §2): `AgentExecutionInput` thêm `agent_definition` (bản `AgentDefinitionSpec` đóng băng lúc tạo `AgentExecution`, E2). Lý do: source chỉ có `agentDefinitionId`, mà adapter cần nội dung định nghĩa (model, subagent, schema output) và worker không truy cập control plane; đóng băng giữ attempt sau chạy đúng định nghĩa lúc tạo. PM duyệt 2026-12-14 (ĐX-01).
- **D-10** (ADR-0013; source §3): thêm 7 event type: `WORKFLOW_RUN_STATE_CHANGED`, `WORKFLOW_TASK_STATE_CHANGED`, `EXECUTION_LEASE_EXPIRED`, `WORKER_STARTED`, `WORKER_EXITED`, `NODE_AVAILABLE`, `EVENTS_DISCARDED`; 21 event của source giữ nguyên. Lý do: kịch bản tham chiếu đòi lịch sử và trạng thái cuối dựng lại được từ log. PM duyệt 2026-12-14 (ĐX-57).
- **D-11** (ADR-0013; source §3): `UPLOAD_ARTIFACT` giữ tên nhưng chỉ dùng để yêu cầu upload lại; upload thường do daemon tự khởi động sau `EVIDENCE_CREATED`. `REQUEST_APPROVAL` không phải command xuống node; quyết định duyệt đi xuống bằng command mới `RESOLVE_APPROVAL`. Lý do: Q-21 (artifact qua daemon), hướng của luồng duyệt. PM duyệt 2026-12-14 (ĐX-57).
- **D-12** (ADR-0008; mở rộng D-01): thêm loại stream thứ tư `node`, do control plane ghi, chứa `NODE_REGISTERED`, `NODE_UNAVAILABLE`, `NODE_AVAILABLE`; event mang fence cũ xử lý theo loại stream. Lý do: giữ luật một bên ghi và seq liên tục cho mọi stream. PM duyệt 2026-12-14 (ĐX-18).
- **D-13** (ADR-0013; mở rộng D-02): ngoài `taskId`, `executionId`, các trường `workspaceId`, `projectId`, `workflowRunId` cũng tuỳ chọn với event chỉ của node; `correlationId` của event chỉ của node bằng `nodeId` (mục 06 §2.1). Lý do: node thuộc organization, không thuộc workspace hay run. PM duyệt 2026-12-14 (ĐX-57).
- **D-14** (mục 05 §2.1; goal §6, ADR-0004 điểm 1): P0 chỉ có phụ thuộc `depends_on`; rẽ nhánh có điều kiện chuyển sang P1. Lý do: kịch bản tham chiếu và mọi AC không cần rẽ nhánh; thêm về sau không đổi máy trạng thái (task không được chọn đi vào Skipped). PM duyệt 2026-12-14 (ĐX-60).
- **D-15** (mục 08 §5, mục 09 §2 hàng 6; source §4 "Tool timeout: timeout, huỷ và báo cáo"): tool call quá `limits.toolCallTimeoutSeconds` dừng cả agent (SIGINT, rồi kill) và kết thúc attempt bằng `EXECUTION_FAILED tool.timeout`, không huỷ riêng tool call đó. Lý do: CLI headless không có cách huỷ riêng một tool call. PM duyệt 2026-12-14 (ĐX-61).
- **D-16** (mục 08 §12a; source §3 "event là bất biến"): lệnh break-glass của operator thay payload event, blob evidence hay trường audit chứa secret đã lọt bằng tombstone có hash và audit; seq, id và hàng giữ nguyên. Lý do: secret lọt vào dữ liệu bất biến hiện không có cách xoá. PM duyệt 2026-12-14 (ĐX-64).
- **D-17** (mục 06 §7.1; source §3 command ví dụ): envelope command thêm `nodeId`, `executionId`, `fence`. Lý do: daemon từ chối command không phải của mình, và mọi command nêu execution phải mang fence (ADR-0005, ADR-0015). PM duyệt 2026-12-14 (ĐX-57).

## Câu hỏi cho PM (mỗi câu có mặc định khuyến nghị)

Q-05 đến Q-24: PM duyệt mặc định ngày 2026-12-14. Q-25: mọi mục ĐX mà Q-25 liệt kê đã được PM duyệt ngày 2026-12-14 (duyệt cả nhóm (i)).

- **Q-11** (G-11): node đăng ký bằng enrollment token dùng một lần + CSR, CA nội bộ, chứng chỉ hạn ngắn? Mặc định: có.
- **Q-05** (G-05): design system sao chép một lần vào repo mới? Mặc định: có (ADR-0006).
- **Q-08** (G-08): giữ 14 entity lõi và thêm bảng hỗ trợ? Mặc định: có.
- **Q-09** (G-09): thêm AC-17 "bước cần duyệt dừng workflow ở Waiting for approval, sống sót qua restart, chạy tiếp sau khi duyệt"? Mặc định: thêm, với đúng một loại cổng duyệt (lệnh shell cần duyệt).
- **Q-10** (G-10): OS mục tiêu P0? Mặc định: control plane chạy Linux (container); daemon và worker hỗ trợ macOS và Linux; Windows không chạy agent trong P0 trừ khi qua container.
- **Q-12** (G-12): P0 có cần control plane nhúng trên máy dev? Mặc định: không; P0 chạy control plane + Postgres bằng compose (cả trên máy dev), vỏ Tauri chỉ là client; store nhúng xét lại sau P0 (ADR-0004).
- **Q-13** (G-13): subagent P0 là subagent nội bộ framework trong cùng worker? Mặc định: có.
- **Q-14** (G-14): P0 cần API + web UI tối thiểu, chưa cần CLI và IDE? Mặc định: có.
- **Q-15** (G-15): "API key mỗi cài đặt" là mỗi cài đặt control plane? Mặc định: có.
- **Q-16** (G-16): ba máy trạng thái tách biệt cho `WorkflowRun`, `WorkflowTask`, `AgentExecution`? Mặc định: có.
- **Q-17** (G-17): AP-08 trong P0 chỉ là extension point, chứng minh thật ở P1? Mặc định: có.
- **Q-19** (G-19): PM xác nhận với Anthropic (và đọc điều khoản OpenAI) trước khi P0 dựa vào đăng nhập CLI gói thuê bao? Mặc định: P0 xây cả hai đường (CLI login và API key), đường CLI login chỉ bật cho node cá nhân và có thể tắt bằng cấu hình (ADR-0007).
- **Q-21** (G-21): artifact đi qua daemon, upload theo chunk trên kết nối mTLS sẵn có? Mặc định: có.
- **Q-22** (G-22): P0 dùng tài khoản cục bộ, OIDC để sau? Mặc định: có.
- **Q-23** (G-23): thêm hai hàng lỗi (vi phạm policy, agent không đạt kết quả) sau bảng 10 loại gốc? Mặc định: thêm, ghi rõ là bổ sung.
- **Q-24** (D-01 đến D-08): chấp nhận các khác biệt có chủ đích so với văn bản gốc? Mặc định: chấp nhận cả tám.
- **Q-25** (mục lục, không có câu trả lời riêng): khác biệt mới và ADR mới được duyệt qua đúng một mục ĐX mỗi thứ: D-09 = ĐX-01; D-10, D-11, D-13, D-17 và ADR-0013 = ĐX-57; D-12, ADR-0008 và ADR-0015 = ĐX-18; D-14 = ĐX-60; D-15 = ĐX-61; D-16 = ĐX-64; ADR-0009 = ĐX-02; ADR-0010 = ĐX-41; ADR-0011 = ĐX-12; ADR-0012 = ĐX-05; ADR-0014 và ADR-0017 = ĐX-03; ADR-0016 = ĐX-59; ADR-0019 = ĐX-63. ADR-0018 là kỹ thuật, EM chấp nhận qua ĐX-65 (nhóm ii). Duyệt một mục ĐX thì ADR tương ứng chuyển sang accepted; ngày 2026-12-14 mọi ADR trong danh sách này đã chuyển, giữ điều kiện spike của từng ADR. Bảng này không liệt kê các điểm còn proposed của ADR-0001 đến ADR-0007; chúng chưa được duyệt (mục "Chưa có câu trả lời duyệt").

## Đề xuất của kiến trúc sư đã gộp (ĐX)

Mọi "đề xuất của kiến trúc sư" trong mục 01 đến 10 được gộp, bỏ trùng và đánh số một lần ở đây. Nhãn cục bộ (ĐX-05-n, ĐX-06-n, ĐX-07-n) giữ nguyên trong mục gốc; cột "Nguồn" trỏ về chúng. Số không liên tục theo nhóm vì các mục đã trích dẫn số trước khi gộp.

Ba nhóm:
- **(i) Cần PM quyết; đã duyệt.** Mỗi mục có mặc định khuyến nghị và câu trả lời duyệt nguyên văn. PM duyệt cả nhóm ngày 2026-12-14.
- **(ii) Kỹ thuật, EM chấp nhận.** Không đổi phạm vi, trải nghiệm hay rủi ro mà PM đã duyệt. EM chấp nhận ngày 2026-12-14; EM ghi việc chấp nhận vào ticket triển khai.
- **(iii) Chưa xác minh, chứng minh bằng spike.** Mã spike theo mục 10 §4. Kết quả trượt thì đường đi đã ghi ở mục 10. Chưa đạt, chưa trượt.

### (i) Đã duyệt (PM, 2026-12-14, 'duyet' cho 'Duyệt mặc định toàn bộ nhóm (i) của ĐX')

Mọi mục dưới đây được duyệt theo mặc định khuyến nghị; câu trả lời nguyên văn của từng mục giữ nguyên để truy vết. Duyệt không xoá điều kiện mà mục tự gắn. Các mục còn điều kiện:
- ĐX-03: phương án `Enroll` không cần chứng chỉ client phụ thuộc SP-03; SP-03 trượt thì thêm listener chỉ cho `Enroll`.
- ĐX-05: hai điểm chưa xác minh của ADR-0012 chờ SP-07; vỏ Tauri làm sau DoD (ĐX-62).
- ĐX-09: chỉ áp dụng khi S-03a (SP-02 câu 7) trượt cả đường lùi A; khi đó mới đưa bước duyệt trước dispatch vào P0.
- ĐX-10: chỉ áp dụng khi SP-02 câu 4 cho thấy `--bare` bỏ subagent.
- ĐX-41: cờ `Secure` của cookie trên loopback chờ kiểm ở M1 (ĐX-58, nhóm iii); chuỗi hash audit làm sau DoD (ĐX-62).
- ĐX-59: relay chỉ thực thi khi SP-02 câu 10 đạt và operator bật `WB_API_KEY_RELAY_VERIFIED`; tới lúc đó, hoặc nếu spike trượt, giữ giai đoạn tạm (key trong môi trường worker, chỉ cho người submit có `secret.write`).
- ĐX-62: hồ sơ `process` macOS sau DoD vẫn phụ thuộc SP-01.
- ĐX-63: mạng chặn stream lâu dài không được hỗ trợ trong P0, trừ khi SP-04 hoặc một bản sau thêm lại đường lùi.

- **ĐX-01** (mục 03 §3.1; D-09): thêm `agent_definition` vào `AgentExecutionInput`. Mặc định: chấp nhận. Câu trả lời: "ĐX-01: đồng ý."
- **ĐX-02** (mục 04 §14.4; ADR-0009): worker chết theo daemon, không nhận nuôi lại. Hệ quả: daemon crash làm task không idempotent đang chạy sang Suspended, chờ người quyết. Mặc định: chấp nhận hệ quả. Câu trả lời: "ĐX-02: chấp nhận, daemon crash thì task không idempotent chờ người quyết."
- **ĐX-03** (mục 01 §7, mục 08 §10, mục 04 §6; ADR-0014, ADR-0017): `Enroll` là RPC duy nhất chạy được khi chưa có chứng chỉ client; mTLS bắt buộc chuyển từ tầng TLS sang tầng ứng dụng cho listener node. Nới ADR-0002 điểm 2 (đã duyệt theo Q-11). Nếu spike SP-03 trượt: thêm listener chỉ cho `Enroll`. Kèm luật PKI của ADR-0017 (sau review SR-07): token đăng ký lại chỉ chủ node hoặc admin tạo; CA chỉ lấy public key của CSR, chứng chỉ client chỉ `clientAuth`, chứng chỉ server `serverAuth` và hostname được kiểm; dùng lại serial trước thì vô hiệu node; node dùng chung ở `pending` tới khi admin kích hoạt; token nhập qua stdin hoặc file, không qua argv. Sau review lần 2 (N-6): enroll lại node dùng chung đưa nó về `pending` để admin kích hoạt lại, kích hoạt phải đối chiếu dấu vân tay khoá mà `wb-daemon status` in ra, enroll lại không gỡ được việc vô hiệu, và chủ node cá nhân không gỡ được việc vô hiệu của admin. Thêm một bước cho admin khi thêm node dùng chung và sau mỗi lần enroll lại node dùng chung. security-reviewer phải xem. Mặc định: chấp nhận. Câu trả lời: "ĐX-03: đồng ý, kèm phương án lùi nếu SP-03 trượt."
- **ĐX-05** (mục 01 §6.2; ADR-0012): vỏ Tauri tải UI từ control plane, không đóng gói bản build; vỏ không chạy khi mất kết nối. Mặc định: chấp nhận. Câu trả lời: "ĐX-05: đồng ý."
- **ĐX-07** (mục 01 §4.3): node dùng chung chỉ chạy Linux trong P0. Lý do: hồ sơ `container` trên macOS và Windows phụ thuộc S-09; Docker Desktop cần gói trả phí ở công ty lớn. Mặc định: chấp nhận. Câu trả lời: "ĐX-07: đồng ý, node dùng chung chỉ Linux trong P0."
- **ĐX-09** (mục 03 §6, mục 05 §7, mục 08 Quyết định mở 1; G-26): nếu S-03a cho thấy không có cổng duyệt trong luồng cho `claude-code`, đưa bước duyệt ở mức `WorkflowTask` trước dispatch vào P0 để AC-17 vẫn có đường làm. Mặc định: đồng ý đưa vào, chỉ khi S-03a trượt. Câu trả lời: "ĐX-09: đồng ý, chỉ khi S-03a trượt."
- **ĐX-10** (mục 03 §11.2, mục 10 SP-02 câu 4): nếu `--bare` bỏ subagent, AC-08 chỉ được chứng minh với `cli-login` trên node cá nhân; đường `api-key` không có subagent trong P0. Mặc định: chấp nhận. Câu trả lời: "ĐX-10: chấp nhận."
- **ĐX-11** (mục 08 §2, mục 05 §7; review SR-10): ai được duyệt lệnh shell của một run. Khi scope của project có từ hai người giữ `approval.decide`, người duyệt phải khác người submit; khi chỉ có một người (ví dụ cài đặt local một người dùng), người submit được tự duyệt. Mọi quyết định mang hash của đúng lệnh được duyệt và được audit kèm người submit, người duyệt. Phương án khác: luôn cho tự duyệt (bản trước của ĐX này; một tài khoản bị chiếm tự duyệt được lệnh của chính nó), hoặc luôn cấm tự duyệt (cài đặt một người không dùng được AC-17). Mặc định: người duyệt khác người submit khi có từ hai người duyệt. Câu trả lời: "ĐX-11: đồng ý, người duyệt khác người submit khi có từ hai người duyệt."
- **ĐX-12** (mục 01 §5.2, mục 06 §13, mục 08 §9; ADR-0011): secret đi bằng `FetchSecret` gắn execution, node và fence, một lần mỗi fence; daemon giữ trong bộ nhớ; khoá chủ đọc từ file `WB_MASTER_KEY_FILE`; egress proxy một listener mỗi execution. Làm rõ ADR-0007 điểm 3. ĐX-59 đã duyệt cùng ngày: key `api-key` không còn nằm trong môi trường worker khi relay credential được bật; giới hạn cũ chỉ còn trong giai đoạn tạm của ĐX-59. Mặc định: chấp nhận. Câu trả lời: "ĐX-12: đồng ý."
- **ĐX-13** (mục 05 §2, ĐX-05-3): fail-fast: một task Failed thì huỷ các task còn sống và run Failed; P0 không có cấu hình "tiếp tục khi task lỗi". Mặc định: chấp nhận. Câu trả lời: "ĐX-13: đồng ý."
- **ĐX-14** (mục 07 Quyết định mở): schema hỗ trợ nhiều organization; UI P0 chỉ hiện một. Mặc định: chấp nhận. Câu trả lời: "ĐX-14: đồng ý."
- **ĐX-15** (mục 05 Quyết định mở): run không có node phù hợp chờ ở WaitingForExecution vô hạn, người dùng huỷ được; không có `queue_timeout_ms` trong P0. Mặc định: chấp nhận. Câu trả lời: "ĐX-15: đồng ý."
- **ĐX-16** (mục 05 §7): thời gian chờ duyệt không dừng đồng hồ `timeout_ms` của task. Mặc định: chấp nhận. Câu trả lời: "ĐX-16: đồng ý."
- **ĐX-18** (mục 06 §3, §5; ADR-0008, ADR-0015; D-12): stream `node` và xử lý fence theo loại stream. Kèm ADR-0015 (sau review SR-01, F-02, F-13): mọi message nêu một execution phải đến từ đúng node đang giữ execution đó, với cặp (execution, fence) đã từng được gửi cho node; fence cao hơn hiện tại là vi phạm giao thức; subagent dùng fence của execution gốc; control plane tự suy id tenancy; event bị từ chối trên stream daemon để lại một hàng giữ chỗ (`fenced` hoặc `quarantined`) thay vì làm kẹt stream. Sau review lần 2 (N-2, N-3, H4, M1, M2): mọi id mà message nêu (worker, command, stream, execution con) cũng phải thuộc đúng node đó; vượt tốc độ của node chỉ làm control plane chậm lại, không bao giờ xoá event của daemon trung thực, còn rác có trần mỗi giờ; event bị từ chối trên stream worker kết thúc execution với lỗi không retry. Mặc định: chấp nhận. Câu trả lời: "ĐX-18: đồng ý."
- **ĐX-41** (mục 08 §11, §12; ADR-0010): cơ chế tài khoản cục bộ (Argon2id, session cookie `wb_session` 12 giờ tuyệt đối và 30 phút nhàn rỗi) và audit có chuỗi hash. Sau review SR-09: chuỗi dùng HMAC với khoá ở file `WB_AUDIT_KEY_FILE` ngoài DB, đầu chuỗi xuất ra log mỗi giờ; theo ĐX-62 (duyệt cùng nhóm) chuỗi này làm sau DoD. Hướng chung đã duyệt theo Q-22. Mặc định: chấp nhận. Câu trả lời: "ĐX-41: đồng ý."
- **ĐX-46** (mục 10 AT-17; G-27): loại xác minh của AC-17 là "recovery test". Mặc định: chấp nhận. Câu trả lời: "ĐX-46: đồng ý."
- **ĐX-57** (mục 06 §2.1, §4, §7.1, §7.2; ADR-0013; D-10, D-11, D-13, D-17): 7 event type mới; `UPLOAD_ARTIFACT` giữ tên, chỉ để yêu cầu upload lại và không cài trong P0; `RESOLVE_APPROVAL` thay `REQUEST_APPROVAL` trên dây; trường tuỳ chọn mở rộng cho event chỉ của node; envelope command thêm `nodeId`, `executionId`, `fence`. Mặc định: chấp nhận. Câu trả lời: "ĐX-57: đồng ý."
- **ĐX-59** (ADR-0016; mục 08 §8, §9, mục 04 §9.5; review SR-02): ở chế độ `api-key`, key của cài đặt không vào sandbox. Daemon giữ key trong một relay của egress proxy; agent chỉ thấy một giá trị giữ chỗ và địa chỉ relay; relay chỉ cho đường inference và gắn key thật. Hệ quả: agent bị prompt injection không đọc hay gửi key đi được. Phụ thuộc SP-02 câu 10 (CLI tôn trọng biến base URL). Giai đoạn tạm, tới khi spike đạt hoặc nếu spike trượt: `api-key` chỉ chạy cho người submit có `secret.write`, key nằm trong môi trường worker như trước. Sau review lần 2 (N-4, N-7): relay theo tám luật cụ thể (đích cố định, chỉ đúng đường inference, không theo redirect, không log header hay body, ...), và giai đoạn tạm được thực thi bằng công tắc của operator `WB_API_KEY_RELAY_VERIFIED` (mặc định tắt, bật khi spike đạt). Phương án khác: giữ key trong môi trường worker cho mọi người (rủi ro lộ key cấp cài đặt qua mọi run). Mặc định: chấp nhận relay và giai đoạn tạm. Câu trả lời: "ĐX-59: đồng ý."
- **ĐX-60** (mục 05 §2.1; D-14; review F-22): rẽ nhánh có điều kiện chuyển sang P1; P0 chỉ có phụ thuộc `depends_on`. Phương án khác: làm rẽ nhánh trong P0 (thêm cú pháp điều kiện, test và công sức, không AC nào cần). Mặc định: chuyển sang P1. Câu trả lời: "ĐX-60: đồng ý, rẽ nhánh sang P1."
- **ĐX-61** (mục 08 §5, mục 09 §2 hàng 6; D-15; review F-23): tool call quá hạn dừng cả agent và kết thúc attempt bằng `tool.timeout` (retry theo lớp của mục 09), thay vì chỉ huỷ riêng tool call như source. Phương án khác: chỉ ghi cảnh báo và để agent chạy tiếp tới giới hạn thời gian của execution. Mặc định: dừng cả attempt. Câu trả lời: "ĐX-61: đồng ý."
- **ĐX-62** (mục 10 §10, §11.1; review F-21): phạm vi nền tảng của DoD. DoD được tuyên bố khi 13 mục đạt trên Linux với hồ sơ `process` và `container`. Hồ sơ `process` trên macOS, vỏ Tauri, chuỗi hash audit (SEC-45) và spike S-10, S-11 làm sau DoD, không chặn DoD. Hệ quả: trải nghiệm local trên Mac ở thời điểm DoD chỉ qua `container` hoặc chưa có; đường găng ngắn khoảng 3 đến 5 tuần công. Phương án khác: DoD gồm cả macOS `process` và chuỗi audit (dài hơn, phụ thuộc SP-01). Mặc định: DoD chỉ Linux. Câu trả lời: "ĐX-62: đồng ý, DoD tính trên Linux process và container."
- **ĐX-63** (ADR-0019; mục 06 §13; review F-19): bỏ đường lùi `Poll`/`Report` khỏi P0 (thay ADR-0002 điểm 6). P0 chỉ có gRPC stream hai chiều; mạng chặn stream lâu dài chỉ được hỗ trợ khi SP-04 hoặc một bản sau thêm lại đường lùi (thay đổi cộng thêm). Phương án khác: giữ `Poll`/`Report` trong P0 (thêm một đường giao thức phải test và bảo vệ, không AC nào cần). Mặc định: bỏ khỏi P0. Câu trả lời: "ĐX-63: đồng ý, bỏ Poll/Report khỏi P0."
- **ĐX-64** (mục 08 §12a; D-16; review SR-12): thêm lệnh break-glass của operator để thay secret đã lọt vào event, evidence hay audit bằng tombstone, có audit và chạy bằng role chủ sở hữu. Trái luật "event bất biến" của source. Phương án khác: không có cách xoá; muốn xoá phải khôi phục bản sao lưu cũ hơn hoặc sửa DB bằng tay ngoài quy trình. Mặc định: thêm lệnh. Câu trả lời: "ĐX-64: đồng ý, thêm lệnh break-glass."

### (ii) Kỹ thuật, EM chấp nhận (2026-12-14)

EM chấp nhận cả nhóm, gồm ADR-0018 (ĐX-65) và thứ tự khoá (ĐX-66). Đây là chấp nhận kỹ thuật của EM, không phải duyệt của PM. Mục nào dựa trên điểm còn proposed của ADR-0001 đến ADR-0007 thì có hiệu lực cùng điểm đó (ví dụ ADR-0018 với ADR-0005 điểm 3 đến 7 và ADR-0002 điểm 5).

- **ĐX-04** (mục 01 §4.2, §11): listener node chỉ hỗ trợ TLS passthrough; edge L7 kết thúc TLS không được hỗ trợ cho daemon. Thu hẹp ghi chú Cloudflare của ADR-0002.
- **ĐX-06** (mục 01 §3, §4.3): Windows chạy daemon Linux trong WSL2, chỉ hồ sơ `container`; daemon trong container không được hỗ trợ. Nằm trong mặc định Q-10.
- **ĐX-08** (mục 01 §5.4, mục 04 §9.1, mục 08 §9a, §6.4): node dùng chung clone repo bằng daemon; token git không vào worker. Clone chạy trong hồ sơ hạn chế theo luật của mục 08 §9a (chỉ `https`, kiểm dải riêng, cấu hình git cố định, không redirect, không hook, submodule hay LFS, credential theo host); node dùng chung bắt buộc runtime container rootless (sau review SR-06).
- **ĐX-17** (mục 07 §6): số lưu giữ (event và audit vĩnh viễn; command 30 ngày; timer đã nổ 7 ngày; session hết hạn 7 ngày; token 30 ngày).
- **ĐX-19** (mục 02 §2, §11): thêm module `secrets`, `node_gateway::pki`, `api::auth`, bốn module của `wb-workflow` (gồm `executions`, ĐX-66), module nhóm bảng của `wb-store`; IPC worker nằm trong `wb-proto`.
- **ĐX-20** (mục 02 §3, §4): ma trận phụ thuộc, cạnh cấm (gồm thư viện bên thứ ba), check CI (mục 10 CI-01 đến CI-03).
- **ĐX-21** (mục 02): `AgentFrameworkId` là newtype chuỗi; capability framework do `wb-worker --capabilities` báo; ánh xạ image nằm trong cấu hình daemon; danh sách adapter đăng ký trong P0 (mục 03 §2).
- **ĐX-22** (mục 02 §6.3, mục 06 §12, ĐX-06-10): SSE resume bằng con trỏ theo từng stream, không dùng `Last-Event-ID`.
- **ĐX-23** (mục 02 §6.4): OpenAPI sinh từ mã Rust; framework HTTP `axum`; kiểu TS sinh từ OpenAPI (CI-04).
- **ĐX-24** (mục 03 §3.3; G-04): kiểu con `AgentError`, `ToolDefinition`, `Permission`, `ResourceUsage`, `AgentExecutionContext`, `AdapterHealth`.
- **ĐX-25** (mục 03 §11.4): `healthCheck` báo phiên bản tối thiểu và mức `Degraded`; thu hẹp ADR-0001 phần 4.
- **ĐX-26** (mục 03 §11.2, §11.6): danh sách trắng biến môi trường của tiến trình agent; daemon dời file cấu hình agent của repo khi chuẩn bị workspace. security-reviewer xem.
- **ĐX-27** (mục 04 §5, §8.1, §10, §15): bố cục thư mục dữ liệu của daemon; spool có fsync, `commands.log` dedupe theo `command_id` và cặp (execution, fence), đối soát khi nối lại.
- **ĐX-28** (mục 04 §9.1): repo trên node cá nhân là bản sao gồm thay đổi chưa commit; cách sao chép và giới hạn kích thước kiểm trên repo lớn.
- **ĐX-29** (mục 04 §11, mục 09 §1): mã lỗi tầng thực thi `worker.*`, `sandbox.*`, `spool.*`, `node.shutdown`, phân biệt chi tiết bằng `reason`.
- **ĐX-30** (mục 04 §11): bảng mã thoát của worker (0, 10, 11, 12, 20, 30, 31).
- **ĐX-31** (mục 04 §14.2): nâng cấp daemon bằng drain; worker không sống qua nâng cấp.
- **ĐX-32** (mục 05: ĐX-05-1, -2, -4 đến -12): huỷ là cờ trên run; sub-state suy ra và thứ tự ưu tiên; trạng thái của `WorkflowTask`; retry framework và agent reasoning tạo `AgentExecution` mới; thứ tự giữa stream và `finalWorkerSeq`; trường retry; luật an toàn cho task không idempotent; thứ tự khoá chung; tiêu chí spike Temporal. ĐX-05-9 (đối soát khi daemon nối lại) và ĐX-05-10 (ân hạn khởi động) được thay bằng ADR-0018 (ĐX-65); thứ tự khoá chung được viết lại theo ĐX-66.
- **ĐX-33** (mục 06: ĐX-06-1, -6, -7): luật chọn domain event; control plane không đệm event lệch thứ tự; không ký từng command trong P0.
- **ĐX-34** (mục 07: ĐX-07-1 đến -10, cộng phần thêm khi đối chiếu): enum là `text` có `CHECK`; khoá ngoại ghép giữ tenancy; không dùng RLS trong P0; bảng `user_session`, `enrollment_token`, `node_project_consent`, `event_stream`, `pki_ca`; luật bên ghi duy nhất; hai role Postgres; artifact trong thư mục theo hash; cột `default_policy`, `prev_cert_serial`, `reenroll_node_id`, `chain_seq`, `prev_hash`, `hash`. Thêm sau review: bảng `secret_fetch`; cột `platform_event.disposition`, `approval.command_sha256`, `execution_node.cert_first_used_at`, `activated_at`, `activated_by`, `secret_ref.project_id`, cột sinh `project.repo_secret_purpose` với FK ghép tới `secret_ref`; UQ một phần trên `command (agent_execution_id, fence)` cho `DISPATCH_TASK`, giữ `DISPATCH_TASK` vĩnh viễn; `hash` của audit là HMAC; lệnh `wb-server migrate` với role chủ sở hữu. Thêm sau review lần 2: cột `execution_node.pubkey_sha256`, `disabled_by`, `agent_execution.last_rejected_at`, `reconcile_started_at`; UQ `worker_instance (agent_execution_id, fence)`.
- **ĐX-35** (mục 08 §2, §3, §10): bốn vai trò và ma trận quyền, schema policy snapshot v1, chứng chỉ node 7 ngày, công tắc cấp cài đặt là biến môi trường của operator (`WB_CLI_LOGIN_ENABLED`, `WB_API_KEY_TO_PERSONAL_NODES`, và sau review lần 2 `WB_API_KEY_RELAY_VERIFIED` của ĐX-59) có audit `install.config_changed`; route bật lại node `POST /nodes/{nodeId}/enable`. security-reviewer xem.
- **ĐX-36** (mục 09 §1): mã `limit.memory`, `limit.processes`, `limit.output`, lớp `policy`, không retry.
- **ĐX-37** (mục 01 §10): lệch phiên bản N và N-1, thứ tự nâng cấp; P0 chạy một bản `wb-server`.
- **ĐX-38** (mục 09 §6, §7, §8): schema log, tên metric, `/metrics` sau bearer `WB_METRICS_TOKEN` (trống thì 404); xuất trace OTLP tuỳ chọn, tắt mặc định.
- **ĐX-39** (mục 06 §4, mục 08 §12, mục 09 Quyết định mở 1): từ chối của egress proxy đi trong `EXECUTION_PROGRESS` `kind = policy.denied` trên stream daemon, gộp, tối đa một lần mỗi 10 s.
- **ĐX-40** (mục 05 §6.2, mục 09 hàng 8): lỗi upload artifact không tạo attempt mới (E8 là trạng thái cuối, E10 không áp từ Completed); daemon retry trong suốt; `evidence_wait` nổ thì `artifact.lost`, T12.
- **ĐX-42** (mục 08 Quyết định mở 4): xoay CA nội bộ sau P0; P0 ghi quy trình thủ công.
- **ĐX-43** (mục 07 Quyết định mở): partition `platform_event` sau P0; phải tính đổi PK trước khi bảng lớn.
- **ĐX-44** (mục 10 §6, §7): danh sách check CI, harness `wb-acceptance`, feature `failpoints` tắt trong bản phát hành.
- **ĐX-45** (mục 10 §7.4): khoá `[adapters.claude-code] binary` trong `daemon.toml` để trỏ adapter tới binary CLI (test dùng agent giả). Mục 01 §9.2 thêm khoá này ở ticket khung xương.
- **ĐX-65** (ADR-0018; mục 05 §8, §10, mục 06 §6, §7.1, mục 04 §7.3, §8.2; review F-01, F-12, F-14, F-15, F-16): khi daemon nối lại không liệt kê execution, control plane chờ replay (hai lease kể từ lần replay tiến gần nhất, neo theo execution, trần 30 phút) rồi mới kết luận; ân hạn khởi động bằng trần backoff cộng một lease, hạn lease và timer được đẩy trong DB, chạy cả khi control plane mất rồi có lại kết nối Postgres; trần backoff và giờ của control plane gửi trong `Welcome`; `DISPATCH_TASK` đã gửi chưa có biên nhận luôn được gửi lại ở fence hiện tại và chỉ bị đánh hết hạn khi fence tăng hoặc node được enroll lại; khi gửi lần đầu một `DISPATCH_TASK` còn `pending`, hạn của nó và lease được làm mới; node vừa từ chối chỉ bị loại khi còn node khác, không thì được chọn lại sau backoff; `evidence_wait` mặc định bốn lease, kéo dài khi node Unreachable hoặc heartbeat đã cũ, trần 24 giờ. Huỷ có thêm `kill_grace` (mặc định một heartbeat) để worker tự leo thang trước khi daemon kill.
- **ĐX-66** (mục 05 §10, mục 02 §2 đến §4, mục 07 §4; review F-04, F-05): thứ tự khoá đầy đủ (stream nguồn, run, task, approval, execution, worker, evidence, command, timer, secret_fetch, node, stream của run hoặc node, khoá audit cuối cùng; bản đầy đủ sau review lần 2, M4), dispatcher và sweeper chọn không khoá rồi kiểm lại dưới khoá hàng, mức cô lập READ COMMITTED; module `wb-workflow::executions` (ngoài trait) ghi nhóm cột trạng thái của `agent_execution` và được dùng `wb-store`; `app_user` do `api::auth` ghi.

### (iii) Chưa xác minh, chứng minh bằng spike (chưa duyệt, chờ spike)

- **ĐX-47** (SP-01; ADR-0003 điểm 3, 6): hồ sơ `process` trên macOS bằng `sandbox-exec` lồng nhau; đạt khi có kết cục 1 của mục 08 §7 (S-01, S-03, S-04, S-05, S-08, S-10, S-11 đạt; S-07 không chặn).
- **ĐX-48** (SP-01; ADR-0007): credential `cli-login` chạy được trong Seatbelt với phần mở giới hạn.
- **ĐX-49** (SP-02; mục 03 §11.5): hình dạng NDJSON, cờ CLI, cổng duyệt trong luồng, `--bare` và subagent, usage theo subagent, hành vi sau SIGINT; sau review lần 2 thêm câu 13: file mà CLI đọc và ghi ở `cli-login`, và `CLAUDE_CONFIG_DIR` riêng mỗi execution.
- **ĐX-50** (SP-03; ADR-0014): `tonic` 0.14 cho client auth tuỳ chọn và đọc chứng chỉ peer theo request; giới hạn giải mã mặc định.
- **ĐX-51** (SP-04; ADR-0002): connector HTTP CONNECT qua proxy công ty.
- **ĐX-52** (SP-05; mục 03 §12): hợp đồng adapter v1 đủ cho adapter thứ hai `acp`; cổng G2.
- **ĐX-53** (SP-06; mục 05 §13): trait `WorkflowBackend` hiện thực được bằng Temporal Rust SDK; cổng G3.
- **ĐX-54** (SP-07; ADR-0012): Tauri không cấp IPC cho URL từ xa; WKWebView giữ cookie session.
- **ĐX-55** (SP-08; mục 08 §6.1): user namespace không đặc quyền trên runner CI và bản phân phối đích; chọn crate seccomp hoặc `bwrap`.
- **ĐX-56** (S-09 trong SP-01; mục 08 §7): bind mount Unix socket của egress proxy vào container qua VM trên macOS và Windows.
- **ĐX-58** (ADR-0010; mục 01 §4.1): cookie `Secure` của session được trình duyệt và WKWebView giữ trên `http://127.0.0.1` ở chế độ local. Không cần spike riêng: kiểm ở mốc M1 khi AT-01 chạy trên stack local bằng Chrome, Firefox, Safari. Trượt thì bỏ cờ `Secure` chỉ khi origin là loopback (security-reviewer duyệt).

Các điểm **Chưa xác minh** còn lại trong mục 01 đến 08 không chặn P0 và được chốt trong ticket triển khai hoặc bởi security-reviewer: tên crate và gói sinh kiểu (02 §6.4), tham số Argon2id, phiên bản ASVS và mã OWASP LLM (08 §11, §14), Landlock trong WSL2 (sau P0), lớp lỗi clone kiểu CVE-2024-32002 (04 §9.1, security-reviewer), `RLIMIT_AS` với CLI dựa trên Node (SP-08), biến môi trường tắt traffic không thiết yếu của Claude Code và danh sách file cấu hình agent đầy đủ (SP-02), log vi phạm của Seatbelt (SP-01).

## Chưa có câu trả lời duyệt

Phát hiện khi ghi lần duyệt 2026-12-14: các điểm dưới đây vẫn "proposed (chờ PM duyệt)" trên dòng Status của ADR, nhưng không nằm trong mục ĐX nào và không nằm trong Q-05 đến Q-25. Lần duyệt nhóm (i) không phủ chúng. Câu "mỗi quyết định của PM có đúng một câu trả lời duyệt, nằm ở nhóm (i)" ở đầu file vì vậy không đúng với các điểm này.

- ADR-0001 phần 4 và 5 (hợp đồng adapter, adapter `claude-code` và spike `acp`).
- ADR-0002 điểm 1, 3, 4, 5, 7 (AD-008: gRPC có mTLS, daemon quay ra, một bidi stream; điểm 6 đã bị ADR-0019 thay).
- ADR-0003 điểm 1, 2, 4 đến 7 (AD-009: sandbox theo OS, container cho workload không tin cậy, proxy allowlist).
- ADR-0004 điểm 1 đến 4 (AD-010: trait `WorkflowBackend`, triển khai native trên Postgres, Temporal chỉ spike).
- ADR-0005 điểm 3, phần còn lại của điểm 4, điểm 5 đến 8 (outbox, lease, fence, đối soát).
- ADR-0006 điểm 1, 3, 4, 5 (bố cục monorepo).
- ADR-0007 điểm 3 gạch đầu dòng 2, 3, 5 (mã hoá khi nghỉ, chỉ ghi qua API và audit, key chỉ gửi tới node dùng chung), dù ADR-0011 làm rõ chúng đã được duyệt qua ĐX-12.

Các ADR đã duyệt (ADR-0008, 0011, 0014 đến 0017, 0019) và ADR-0018 (EM) sửa hoặc chi tiết hoá một số điểm này. Đề xuất cho EM: xin PM một câu trả lời duyệt riêng, ví dụ "ĐX-67: duyệt các điểm còn proposed của ADR-0001 đến ADR-0007", trước khi viết mã của các workstream phụ thuộc chúng (WS-02 đến WS-07).
