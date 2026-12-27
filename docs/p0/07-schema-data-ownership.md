# 07. Schema và quyền sở hữu dữ liệu

Phiên bản: bản nháp phase 1, 2026-12-14; thuộc baseline v1.0 đã duyệt 2026-12-14. Nhãn "proposed" của ADR-0008 đến ADR-0019 và "chờ PM" của mục ĐX nhóm (i) còn sót trong mục này có trước lần duyệt nhóm (i); trạng thái hiện hành là dòng Status của ADR và `00-overview.md` §3. Thuật ngữ theo glossary của `00-overview.md`. Quyết định nền: ADR-0004 (điểm 5 accepted theo Q-12, còn lại proposed), ADR-0005 (điểm 1, 2 và việc bỏ `START_WORKER` ở điểm 4 accepted theo Q-24, còn lại proposed), ADR-0007 (BYOM accepted; cơ chế một phần accepted có điều kiện spike), ADR-0008, ADR-0010, ADR-0011 (proposed). Đã duyệt ngày 2026-12-14 và áp dụng ở đây: Q-08 (giữ 14 entity lõi, thêm bảng hỗ trợ `User`, `Membership`, `ExecutionPolicySnapshot`, `Approval`, `AuditRecord`, `SecretRef`, `Command`), Q-15, Q-21, Q-22.

Mục này sở hữu: bảng và cột, khoá, index, khoá tenancy, bên ghi duy nhất của từng bảng, lưu giữ, tính bất biến, luật migration, bố cục kho nội dung artifact.

Mục này không làm: chuyển trạng thái (`05-workflow-state-machine-durable-execution.md`), envelope và từ vựng event (`06-event-protocol.md`), schema của policy snapshot và danh sách role (`08-security-sandbox.md`), trường `AgentExecutionInput/Output` (`03-agent-runtime-adapter-spec.md`).

Nhãn đề xuất cục bộ của mục này: **ĐX-07-n**, giữ nguyên ở đây; trong `00-gaps.md` chúng được gộp vào ĐX-34. Cột và bảng thêm ở lượt căn chỉnh 2026-12-14 (`default_policy` của organization và workspace, `prev_cert_serial`, `reenroll_node_id`, `pki_ca`, chuỗi hash của `audit_record`) cũng thuộc ĐX-34. Phần thêm sau review lần 1 (cột `platform_event.disposition`, UQ dispatch của `command`, cột PKI của `execution_node`, `approval.command_sha256`, `secret_ref.project_id`, bảng `secret_fetch`, FK ghép của `project.repo_secret_ref_id`, HMAC của chuỗi audit) đi theo ADR mà chúng phục vụ (ADR-0015, ADR-0017) và theo ĐX-34.

## 1. Quy ước

- **Id**: UUIDv7 (có thứ tự thời gian), do bên tạo sinh ra. Phần lớn là control plane. Một số id do node sinh, vì chúng là `streamId` hoặc id trong event: `workerId` và `bootId` (daemon); `eventId`, id của subagent execution và `approvalRequestId` (worker).
- **Thời gian**: `timestamptz`, UTC. Mọi bảng có `created_at`.
- **Enum**: cột `text` có `CHECK`, không dùng kiểu enum của Postgres (ĐX-07-1). Lý do: thêm hoặc bỏ giá trị chỉ là sửa `CHECK` trong một migration mới; kiểu enum của Postgres không bỏ được giá trị.
- **Tài liệu có schema riêng** (policy, spec, payload, output) dùng `jsonb`, có cột `schema_version` khi chủ schema là mục khác.
- **Tên**: bảng số ít, snake_case. Entity `User` lưu ở bảng `app_user`, vì `user` là từ khoá của Postgres.
- **Cột người tạo** (`created_by` của `project`, `agent_definition`, `workflow_definition`, `enrollment_token`, `secret_ref`; `submitted_by` của `workflow_run`) là `NOT NULL`: chỉ route API có người dùng đăng nhập ghi các hàng này (08 §2), và user không bị xoá cứng. `membership.created_by` rỗng được (membership đầu tiên có thể do lệnh của operator tạo). `workflow_run.idempotency_key` cũng `NOT NULL` (route submit bắt buộc header, R1 của 05 kiểm nó). WB-001 W2, D16.
- **Không xoá cứng** hàng mà event hoặc evidence tham chiếu tới. Organization, workspace, project, định nghĩa thì dùng `archived_at`.
- **Daemon và worker không bao giờ ghi DB.** Mọi ghi đi qua control plane (06).

## 2. Tenancy

Phân cấp: organization → workspace → project (goal §6, quyền 8 tầng ở 08).

- Mọi bảng thuộc tenant có `organization_id`. Bảng nằm dưới project có thêm `workspace_id` và `project_id`, chép xuống để lọc và kiểm quyền không cần join.
- **Khoá chép xuống được DB giữ nhất quán (ĐX-07-2).** `project` có ràng buộc duy nhất `(id, workspace_id, organization_id)`. Bảng con tham chiếu bằng khoá ngoại ghép `(project_id, workspace_id, organization_id) → project(id, workspace_id, organization_id)`. Không thể có hàng mang `project_id` của workspace này với `workspace_id` của workspace khác. Tương tự, `(workspace_id, organization_id) → workspace(id, organization_id)`.
- **Tham chiếu chéo DB giữ (WB-001 §10, D23, D45).** Tham chiếu chọn quyền hạn (ai chạy, theo policy nào, theo định nghĩa nào) cũng là khoá ngoại ghép, để một hàng không trỏ được sang hàng của tenant khác:
  - Theo organization `(x, organization_id)`: `node_id` của `node_project_consent`, `agent_execution`, `command`; `reenroll_node_id`, `used_by_node_id` của `enrollment_token` (tới `execution_node`); `agent_definition_id` của `workflow_task`, `agent_execution`; `workflow_run_id`, `agent_execution_id` của `command` (tới `workflow_run`, `agent_execution`, hai bảng có ràng buộc duy nhất `(id, organization_id)`).
  - Theo project: `workflow_run (workflow_definition_id, project_id)`; `agent_execution (policy_snapshot_id, project_id, credential_mode)`; `execution_policy_snapshot (project_id, organization_id) → project`.
  - Cột rỗng được là MATCH SIMPLE: giá trị rỗng không bị kiểm.
  - DB không giữ, ứng dụng kiểm: hàng con cùng project mà bên ghi duy nhất tạo từ hàng cha trong cùng transaction (run, task, execution, approval, timer, evidence, `worker_instance`, `event_stream`); `secret_fetch` (không có cột tenancy, và `secret_ref` mức cài đặt có `organization_id` rỗng), do `FetchSecret` kiểm trong transaction của nó (06 §13); `last_rejected_node_id`, `worker_instance.node_id`, `secret_fetch.node_id`, do ingest và `FetchSecret` so với node của phiên.
- Node thuộc organization. `workspace_id` của node rỗng nghĩa là phục vụ mọi workspace của organization. Khớp với ĐX-06-3: event chỉ của node không có workspace hay project.
- `agent_framework` thuộc cả cài đặt, không thuộc tenant. `secret_ref` và `audit_record` có `organization_id` rỗng được cho phép, nghĩa là mức cài đặt (Q-15: một API key mỗi nhà cung cấp mỗi cài đặt).
- P0 không dùng Row Level Security của Postgres (ĐX-07-3). `wb-store` buộc mọi hàm truy vấn bảng tenant nhận một ngữ cảnh tenant đã xác thực. Đổi sang RLS khi có SaaS đa tenant là việc cộng thêm, không đổi cột.

## 3. Bảng

Ký hiệu: **PK** khoá chính, **UQ** duy nhất, **FK** khoá ngoại, **IX** index. "Tenancy: O/W/P" nghĩa là có `organization_id`, `workspace_id`, `project_id` với khoá ngoại ghép.

### 3.1 Tenancy và người dùng

**`organization`** (entity Organization)
- Cột: `id`, `slug`, `name`, `default_policy` (`jsonb`, trần policy tầng 1 của 08 §2; rỗng = baseline của cài đặt, trừ phép kiểm trần của 08 §4: ở đó danh sách `tools.allow`, `shell.allow`, `mcpServers` chưa đặt không giới hạn, theo 08 §3 "Trần của organization chưa đặt", WB-001 P-1 (b)), `created_at`, `archived_at`.
- PK `id`; UQ `slug`.

**`workspace`** (entity Workspace)
- Cột: `id`, `organization_id`, `slug`, `name`, `default_policy` (`jsonb`, trần policy tầng 2, chỉ thu hẹp trần org), `created_at`, `archived_at`.
- UQ `(organization_id, slug)`; UQ `(id, organization_id)` cho FK ghép.

**`project`** (entity Project)
- Cột: `id`, `organization_id`, `workspace_id`, `slug`, `name`, `description`, `repo_url` (rỗng được; chỉ `https://`, luật clone ở 08 §9a), `repo_secret_ref_id` (token git, rỗng được), `repo_secret_purpose` (cột sinh `GENERATED ALWAYS AS ('git_token') STORED`, chỉ để làm khoá ngoại), `default_policy` (`jsonb`, schema của 08), `created_by`, `created_at`, `archived_at`.
- UQ `(workspace_id, slug)`; UQ `(id, workspace_id, organization_id)`; FK `(workspace_id, organization_id) → workspace`.
- FK ghép `(repo_secret_ref_id, id, repo_secret_purpose) → secret_ref(id, project_id, purpose)`: token git phải thuộc chính project này và có `purpose = 'git_token'` (SR-04). Postgres không cho `CHECK` đọc bảng khác, nên ràng buộc đi qua khoá ngoại ghép với cột sinh.

**`app_user`** (bảng hỗ trợ `User`, G-22)
- Cột: `id`, `email` (`citext`), `display_name`, `password_hash` (thuật toán do 08 chọn), `status` (`active`, `disabled`), `is_installation_admin`, `created_at`, `last_login_at`.
- UQ `email`.

**`user_session`** (ĐX-07-4: bảng thêm ngoài danh sách Q-08, cần cho session cookie của Q-22)
- Cột: `id` (băm SHA-256 của giá trị cookie; giá trị gốc không lưu), `user_id`, `created_at`, `expires_at`, `last_seen_at`, `revoked_at`.
- IX `user_id`; IX `expires_at`.

**`membership`** (bảng hỗ trợ `Membership`)
- Cột: `id`, `user_id`, `organization_id`, `workspace_id` (rỗng = cả organization), `project_id` (rỗng = cả workspace), `role` (giá trị do 08 định nghĩa), `created_by`, `created_at`.
- UQ `(user_id, organization_id, workspace_id, project_id) NULLS NOT DISTINCT` (cần Postgres 15 trở lên; 01 ghim phiên bản). IX `(organization_id, user_id)`.

### 3.2 Node

**`execution_node`** (entity ExecutionNode)
- Cột: `id`, `organization_id`, `workspace_id` (rỗng = mọi workspace), `name`, `kind` (`personal`, `shared`), `owner_user_id` (bắt buộc khi `personal`, `CHECK`), `status` (`pending`, `online`, `unreachable`, `disabled`; tên trạng thái dùng thống nhất ở mọi mục, glossary của `00-overview.md`; `pending` = chưa được nhận dispatch: chưa enroll, hoặc node dùng chung đã enroll nhưng chờ admin kích hoạt, ADR-0017), `cert_serial`, `prev_cert_serial` (serial trước, chấp nhận tới khi chứng chỉ cũ hết hạn, 08 §10; enroll lại xoá cột này), `cert_first_used_at` (lần đầu `cert_serial` hiện tại được dùng để kết nối; phát hiện dùng lại chứng chỉ cũ, ADR-0017 điểm 4), `activated_at`, `activated_by` (node dùng chung; admin kích hoạt; enroll lại xoá hai cột này, ADR-0017 điểm 7), `pubkey_sha256` (SHA-256 của public key trong CSR của lần enroll gần nhất; admin đối chiếu khi kích hoạt), `disabled_by` (người vô hiệu; quyết ai được bật lại, 08 §2), `cert_expires_at`, `last_boot_id`, `last_heartbeat_at` (D-03: heartbeat mới nhất nằm ở đây, không trong event log), `daemon_version`, `protocol_version`, `os`, `arch`, `capacity_total`, `capacity_used`, `enrolled_at`, `disabled_at`, `created_at`.
- Bổ sung 2026-12-26 (WB-012 phần B-1, đã dựng, chưa nghiệm thu; migration `0003_node_rootful_acceptance.sql`): `rootful_accepted_at`, `rootful_accepted_by` (admin cài đặt chấp nhận runtime rootful của node, 08 §6.4). `CHECK`: cả hai rỗng hoặc cả hai có. Enroll lại xoá hai cột này trong cùng câu lệnh xoá `activated_at`, `activated_by`. Không đổi quyền của `wb_app`.
- IX `(organization_id, status)`; IX một phần `last_heartbeat_at WHERE status = 'online'` cho sweeper node.

**`node_capability`** (entity NodeCapability)
- Cột: `node_id`, `key`, `value` (`jsonb`), `reported_at`.
- PK `(node_id, key)`. Ví dụ khoá: `framework/claude-code` (phiên bản), `isolation/process`, `isolation/container`, `runtime/node`, `credential/cli-login`, `consent/projects` (mảng `project_id` đã được chủ node xác nhận, 04 §7.2; bổ sung 2026-12-25).
- Mỗi `CapabilityReport` thay toàn bộ tập của node trong một transaction.

**`enrollment_token`** (ĐX-07-5: bảng thêm, cần cho Q-11)
- Cột: `id`, `organization_id`, `token_hash`, `node_kind`, `owner_user_id`, `workspace_id`, `reenroll_node_id` (rỗng = node mới; có giá trị = đăng ký lại đúng node đó, giữ `node_id`, 04 §6), `created_by`, `created_at`, `expires_at`, `used_at`, `used_by_node_id`.
- UQ `token_hash`.
- Token có `reenroll_node_id` chỉ được tạo bởi chủ node (node `personal`) hoặc admin cài đặt (node `shared`); route kiểm ở 08 §2 (ADR-0017 điểm 1).

**`pki_ca`** (bảng thêm cho CA nội bộ của 08 §10)
- Cột: `id`, `cert_pem`, `fingerprint_sha256`, `key_ciphertext`, `wrapped_dek`, `key_id` (khoá riêng của CA mã hoá envelope bằng khoá chủ, cùng cách với `secret_ref`), `not_after`, `created_at`, `retired_at`.
- Thuộc cả cài đặt. Đúng một hàng có `retired_at` rỗng trong P0 (xoay CA để sau, 08 Quyết định mở 4).

**`node_project_consent`** (ĐX-07-6: bảng thêm, cần cho xác nhận quyền của chủ node, ADR-0003 Consequences: "lưu kèm phạm vi"). Bảng này là bản chiếu của danh sách xác nhận mà daemon báo trong capability (04 §7.2, §16); nguồn sự thật là `grants.toml` trên máy node. Không có route API nào ghi bảng này (02 §6.2).
- Cột: `id`, `organization_id`, `workspace_id`, `project_id`, `node_id`, `granted_by` (phải là chủ node), `scope` (`jsonb`, schema của 08: đường dẫn repo, shell, mạng), `granted_at`, `revoked_at`.
- UQ một phần `(node_id, project_id) WHERE revoked_at IS NULL`. Tenancy: O/W/P.

### 3.3 Agent

**`agent_framework`** (entity AgentFramework)
- Cột: `id` (`text`, giá trị `AgentFrameworkId`: `claude-code`, `codex`, `custom`, `native`, `langgraph`, `crewai`, `openai-agents`; D-05), `adapter_impl` (`claude_code`, `acp`), `display_name`, `enabled`, `min_version`, `created_at`.
- PK `id`. Thuộc cả cài đặt.
- Migration nạp sẵn các hàng. Chỉ `claude-code` bật trong P0; `codex` và `custom` bật khi spike `acp` chạy (03).

**`agent_definition`** (entity AgentDefinition)
- Cột: `id`, `organization_id`, `workspace_id` (rỗng được), `project_id` (rỗng được), `name`, `version`, `framework_id` (FK `agent_framework`), `prompt_template`, `tools` (`jsonb`), `output_schema` (`jsonb`), `default_policy` (`jsonb`, 08), `model` (rỗng được), `created_by`, `created_at`, `archived_at`.
- UQ `(organization_id, name, version)`.
- Bất biến theo phiên bản: mọi thay đổi là một phiên bản mới. Trigger chỉ cho đổi `archived_at`.

### 3.4 Workflow

**`workflow_definition`** (entity WorkflowDefinition)
- Cột: `id`, O/W/P, `name`, `version`, `spec` (`jsonb`: danh sách task, `depends_on`, các trường retry ở 05 mục 6.1), `spec_sha256`, `created_by`, `created_at`, `archived_at`.
- UQ `(project_id, name, version)`. Bất biến theo phiên bản, như `agent_definition`.

**`workflow_run`** (entity WorkflowRun; bên ghi theo ADR-0004 điểm 3)
- Cột: `id`, O/W/P, `workflow_definition_id`, `backend` (`native`; ADR-0004 Consequences: run không đổi backend), `state`, `sub_state`, `inputs` (`jsonb`), `result` (`jsonb`), `failure` (`jsonb`), `cancel_requested_at`, `cancel_requested_by`, `submitted_by`, `idempotency_key`, `created_at`, `started_at`, `ended_at`.
- UQ `(project_id, idempotency_key)`; IX `(project_id, created_at DESC)`; IX một phần `state WHERE state NOT IN ('completed', 'failed', 'cancelled')` cho `recover`.
- `correlationId` = `id` (G-18), nên không có cột riêng.

**`workflow_task`** (entity WorkflowTask)
- Cột: `id`, `run_id`, O/W/P, `task_key`, `state`, `depends_on` (`text[]` các `task_key`), `agent_definition_id`, `idempotent`, `retry_policy` (`jsonb`, đã hợp nhất mặc định lúc R5), `retry_counts` (`jsonb`, theo lớp), `current_execution_id`, `result`, `failure`, `created_at`, `started_at`, `ended_at`.
- UQ `(run_id, task_key)`; IX `run_id`.

**`workflow_timer`** (ADR-0004 điểm 2 và 3)
- Cột: `id`, `run_id`, `task_id`, `execution_id`, `kind` (`retry_backoff`, `approval_expiry`, `cancel_grace`, `execution_timeout`, `evidence_wait`; 05 mục 10), `dedupe_key`, `due_at`, `fired_at`, `payload`, `created_at`.
- UQ `(run_id, kind, dedupe_key)`; IX một phần `due_at WHERE fired_at IS NULL`.

**`approval`** (bảng hỗ trợ `Approval`)
- Cột: `id`, O/W/P, `run_id`, `task_id`, `execution_id`, `fence` (05 mục 7), `approval_request_id`, `kind` (`shell_command`), `request` (`jsonb`, đã redact), `command_sha256` (hash argv chính xác và `cwd`, 05 §7), `state` (`pending`, `granted`, `rejected`, `expired`, `cancelled`), `requested_at`, `expires_at`, `decided_by`, `decided_at`, `decision_reason`.
- UQ `(execution_id, approval_request_id)`; IX một phần `(organization_id, requested_at) WHERE state = 'pending'` cho hộp duyệt.

### 3.5 Thực thi

**`agent_execution`** (entity AgentExecution). Hai nhóm cột có hai bên ghi khác nhau (mục 4).
- Nhóm trạng thái: `id`, `task_id`, `run_id`, O/W/P, `parent_execution_id` (subagent, D-07), `agent_definition_id`, `framework_id`, `state`, `policy_snapshot_id`, `credential_mode`, `input` (`jsonb`, 03), `output` (`jsonb`), `error` (`jsonb`: `code`, `class`, `message`), `usage` (`jsonb`), `cancel_unconfirmed`, `deferred_exit` (`jsonb`, event kết thúc của daemon đang chờ `final_worker_seq`; 05 mục 4.1), `created_at`, `started_at`, `ended_at`.
- Nhóm lease (ADR-0005 điểm 5): `node_id`, `fence` (mặc định 0), `attempt` (mặc định 0), `lease_expires_at`, `assigned_at`, `current_worker_id`, `last_rejected_node_id`, `last_rejected_at` (E3, E5: node vừa từ chối chỉ bị loại khi còn node hợp lệ khác, ADR-0018 điểm 3), `reconcile_started_at` (neo cửa sổ đối soát, ADR-0018 điểm 1).
- `CHECK`: `parent_execution_id IS NOT NULL` thì `node_id`, `lease_expires_at` rỗng và `fence = 0` (subagent không lease, không fence riêng). Cột này của hàng con chỉ là giá trị giữ chỗ: event của con mang fence của attempt của parent, và ingest so fence của stream worker với `fence` của execution gốc (ADR-0015 điểm 3, 06 mục 5).
- IX một phần `created_at WHERE state = 'queued' AND parent_execution_id IS NULL` (dispatcher). IX một phần `lease_expires_at WHERE state IN ('assigned', 'running', 'waiting') AND parent_execution_id IS NULL` (sweeper lease). IX `task_id`; IX `parent_execution_id`; IX một phần `node_id WHERE state IN ('assigned', 'running', 'waiting')`.

**`execution_policy_snapshot`** (bảng hỗ trợ `ExecutionPolicySnapshot`)
- Cột: `id`, `organization_id`, `project_id`, `schema_version`, `content` (`jsonb`; mục này coi là tài liệu mờ, schema thuộc 08), `content_sha256`, `isolation` (chép từ `content` để dispatcher lọc), `credential_mode` (chép từ `content`), `created_at`.
- Bất biến. Mỗi `AgentExecution` gốc có một snapshot, tạo ở E2. Subagent dùng snapshot của parent.

**`worker_instance`** (entity WorkerInstance)
- Cột: `id` (= `workerId` = `streamId` của stream worker), `organization_id`, `agent_execution_id`, `attempt`, `fence`, `node_id`, `daemon_boot_id`, `isolation_profile`, `pid`, `started_at`, `exited_at`, `exit_code`, `exit_signal`, `resource_usage` (`jsonb`), `final_worker_seq`.
- IX `agent_execution_id`; UQ `(agent_execution_id, fence)`: một `workerId` cho mỗi cặp (execution gốc, fence); hàng thứ hai là vi phạm giao thức (ADR-0015 điểm 8). `id` không được trùng một `event_stream.stream_id` đã có của loại khác (ingest kiểm, 06 §5 bước 4a).
- Là bảng chiếu từ `WORKER_STARTED` và `WORKER_EXITED` (06). Tạo khi lần đầu thấy `workerId` (từ `WORKER_STARTED`, `WORKER_EXITED`, `EVENTS_DISCARDED`, event có `workerId` trên stream daemon, hoặc event đầu của stream worker), vì giữa các stream không có thứ tự; chỉ khi cặp (execution, fence) của message là một dispatch đã gửi cho chính node đó và cặp chưa có `workerId` khác (06 §5 bước 4a).
- Vì hàng có thể được tạo trước `WORKER_STARTED`, ba cột `started_at`, `daemon_boot_id`, `isolation_profile` rỗng được cho tới khi `WORKER_STARTED` tới và điền chúng (`occurredAt`, id stream daemon = boot id, `isolation`). `attempt` lấy từ `input.attempt` của `DISPATCH_TASK` mà bước 4 đã khớp, nên vẫn bắt buộc (WB-001 W2, D17).

### 3.6 Event và command

**`event_stream`** (ĐX-07-7: bảng thêm; ADR-0005 cần một nơi giữ seq của stream run và node, và một hàng để khoá khi ingest)
- Cột: `stream_id`, `kind` (`worker`, `daemon`, `run`, `node`; 06 mục 3), `organization_id`, `node_id`, `workflow_run_id`, `agent_execution_id`, `last_seq` (mặc định 0), `created_at`, `closed_at`.
- PK `stream_id`. Mức ack của một stream chính là `last_seq`: event chỉ được insert khi đúng thứ tự (06 mục 5), nên đó là seq liên tục cao nhất.
- `node_id` là chủ của stream `daemon` và `worker`, gắn một lần khi tạo hàng; ingest kiểm nó trước mọi thứ khác (06 mục 5 bước 0). Stream `worker` cũng ghi `agent_execution_id` và fence qua `worker_instance` lúc gắn.

**`platform_event`** (entity PlatformEvent)
- Cột: `stream_id`, `seq`, `event_id`, `event_type`, `schema_version`, `organization_id`, `workspace_id`, `project_id`, `workflow_run_id`, `task_id`, `execution_id`, `node_id`, `worker_id`, `fence`, `source_type`, `source_id`, `correlation_id`, `causation_id`, `occurred_at`, `recorded_at`, `payload` (`jsonb`). Cột ánh xạ 1-1 với envelope ở 06 mục 2.
- PK `(stream_id, seq)` (dedupe, ADR-0005 điểm 2); UQ `event_id`; FK `stream_id → event_stream`.
- IX `(workflow_run_id, recorded_at)`; IX `(execution_id, recorded_at)`; IX một phần `(node_id, recorded_at) WHERE workflow_run_id IS NULL`; IX `correlation_id`.
- Không có khoá ngoại tới run, task, execution. Ingest kiểm các id đó (06 mục 5). Bảng chỉ thêm, khoá ngoại trên mọi insert là chi phí không cần.
- Không có cột seq toàn cục. UI resume theo con trỏ từng stream (06 mục 12).
- Cột thêm `disposition` (`accepted`, `fenced`, `quarantined`; mặc định `accepted`; ADR-0015). Event của stream worker bị fencing hay bị từ chối thì không được lưu, chỉ được đếm. Trên stream daemon: event mang fence cũ được lưu với `fenced`, không gây chuyển trạng thái; event bị từ chối vì lý do khác được lưu thành placeholder `quarantined` giữ seq (`event_id` mới, payload `{reason, claimedEventId, eventType, bytes, sha256}`, không có payload gốc). Bảng của 06 mục 5. Read model và SSE bỏ qua hàng `quarantined`; trang audit hiện chúng.

**`command`** (bảng hỗ trợ `Command`, outbox của ADR-0005 điểm 4)
- Cột: `command_id`, `idempotency_key`, `command_type`, `organization_id`, `node_id`, `workflow_run_id`, `agent_execution_id`, `fence`, `payload` (`jsonb`, không bao giờ có giá trị secret; 06 mục 11), `authorization` (`jsonb`), `correlation_id`, `causation_id`, `deadline`, `status` (`pending`, `sent`, `delivered`, `expired`), `created_at`, `sent_at`, `delivered_at`, `expired_at`.
- PK `command_id`; UQ `idempotency_key`; IX một phần `(node_id, created_at) WHERE status IN ('pending', 'sent')`; UQ một phần `(agent_execution_id, fence) WHERE command_type = 'DISPATCH_TASK'`, dùng cho kiểm ràng buộc node và fence lúc ingest (ADR-0015: cặp phải là một dispatch đã gửi cho node của phiên).
- `pending` sang `sent` chỉ bằng `UPDATE ... WHERE status = 'pending'`, commit trước khi đẩy lên stream; với `DISPATCH_TASK`, cùng `UPDATE` đặt `deadline = now() + lease` (ADR-0018 điểm 3). Sweeper lease khoá hàng và đặt `expired` trong transaction của E5 (05, 06 mục 7.1). `DISPATCH_TASK` ở `sent` chưa có `delivered_at` không bị đặt `expired` khi fence của nó còn hiện tại (ADR-0018 điểm 3); khi fence tăng, hàng đó thành `expired` trong cùng transaction. Ngoại lệ: enroll lại node đặt mọi `DISPATCH_TASK` ở `sent` chưa có `delivered_at` của node đó thành `expired` (ADR-0017 điểm 7).

### 3.7 Evidence, secret, audit

**`evidence_artifact`** (entity EvidenceArtifact)
- Cột: `id`, O/W/P, `run_id`, `task_id`, `execution_id`, `worker_instance_id`, `logical_path`, `media_type`, `size_bytes`, `sha256` (hash thực của nội dung đã lưu), `declared_sha256` (hash trong `EVIDENCE_CREATED`; khác `sha256` chỉ khi daemon redact lại), `status` (`pending`, `stored`, `failed`), `created_stream_id` và `created_seq` (event `EVIDENCE_CREATED` gốc, AP-09), `upload_attempts`, `failure` (`jsonb`), `created_at`, `stored_at`.
- UQ `(worker_instance_id, logical_path)`; IX `execution_id`; IX `run_id`; IX `(organization_id, sha256)`.
- Bổ sung 2026-12-27 (ADR-0033, proposed, chưa xây; số migration do solution-architect gán lúc merge):
  - Cột thêm `redaction_started_at`, `redacted_at`, `redaction_reason`.
  - `CHECK` cho `sha256` và `declared_sha256`: rỗng hoặc đúng 64 ký tự `0-9a-f`. `declared_sha256` chỉ rỗng ở hàng đã xoá nội dung; hàng đó không còn hash nào và `failure` rỗng.
  - Trigger: role ứng dụng chỉ đổi được hàng `pending`, chỉ ở `status`, `sha256`, `stored_at`, `upload_attempts`, `failure`; ba cột trên phải rỗng, cả ở hàng mới; `DELETE` bị từ chối. Chỉ lệnh break-glass, bằng role chủ sở hữu, đánh dấu và xoá hash.
  - `failure` không bao giờ chứa hash của nội dung.

**`secret_ref`** (bảng hỗ trợ `SecretRef`, ADR-0007)
- Cột: `id`, `organization_id` (rỗng = cả cài đặt), `project_id` (bắt buộc khi `purpose = 'git_token'`, rỗng khi `model_api_key`; `CHECK`), `purpose` (`model_api_key`, `git_token`), `provider`, `name`, `ciphertext`, `wrapped_dek`, `key_id`, `created_by`, `created_at`, `rotated_at`, `last_used_at`, `disabled_at`.
- UQ `(organization_id, provider, name) NULLS NOT DISTINCT`; UQ `(id, project_id, purpose)` (đích của FK ghép từ `project`).
- P0 không có secret nào được inject qua `secrets` của snapshot (08 §3), nên hai mục đích trên là đủ.

**`secret_fetch`** (bảng thêm, SR-04: mỗi (execution, fence, ref) chỉ lấy một lần)
- Cột: `agent_execution_id`, `fence`, `secret_ref_id`, `node_id`, `fetched_at`.
- PK `(agent_execution_id, fence, secret_ref_id)`. `FetchSecret` insert trong cùng transaction với kiểm điều kiện; trùng khoá thì `PERMISSION_DENIED` (06 mục 13).
- API chỉ ghi, không bao giờ đọc ra `ciphertext` hay giá trị. Xoay key là ghi đè `ciphertext` và `wrapped_dek` trên cùng `id`, nên tham chiếu không đổi. Mỗi lần đặt, xoay, dùng (`FetchSecret`) đều có `AuditRecord`.

**`audit_record`** (bảng hỗ trợ `AuditRecord`)
- Cột: `id`, `chain_seq` (`bigint`, liên tục, gán dưới advisory lock), `organization_id` (rỗng = mức cài đặt), `occurred_at`, `actor_type` (`user`, `system`, `node`), `actor_id`, `action` (tên dạng chấm, danh sách ở 08), `target_type`, `target_id`, `outcome` (`success`, `denied`, `error`), `correlation_id`, `details` (`jsonb`, đã redact), `client_ip`, `prev_hash` (`bytea`, `hash` của bản ghi có `chain_seq` liền trước; bản ghi đầu: 32 byte 0), `hash` (`bytea`, `HMAC-SHA-256(khoá audit, prev_hash || JSON chuẩn hoá của bản ghi)`; khoá audit nằm ngoài DB, 08 §12).
- UQ `chain_seq`; IX `(organization_id, occurred_at)`; IX `(target_type, target_id)`.
- Bất biến. Được ghi trong cùng transaction với hành động mà nó ghi lại. Hành động bị từ chối thì ghi trong transaction riêng. Insert tuần tự hoá bằng advisory lock của transaction, nên `chain_seq` và `prev_hash` không có hai bản ghi tranh nhau (ADR-0010).

## 4. Bên ghi duy nhất

Luật (ĐX-07-8):
- Mỗi bảng, hoặc mỗi nhóm cột khi ghi rõ, có đúng một component được ghi.
- Câu SQL nằm trong module `wb-store` của nhóm bảng (02 mục 2). Chỉ module của component đó gọi hàm ghi.
- Component khác muốn đổi thì gọi component sở hữu, thường trong cùng transaction.
- Tên component theo source §1 (G-01). Ánh xạ component sang module là của 02; cột "Module gọi" dưới đây theo 02.

| Bảng (nhóm cột) | Bên ghi duy nhất (component) | Module gọi | Ai gọi vào |
|---|---|---|---|
| `organization`, `workspace`, `project`, `membership` | Project Service | `projects` | API Gateway |
| `app_user`, `user_session` | API Gateway (xác thực, 08) | `api::auth` | Route quản lý người dùng của 02 §6.2 (tạo, vô hiệu, đặt lại mật khẩu) |
| `execution_node`, `node_capability`, `enrollment_token`, `pki_ca` | Message Transport | `node_gateway` (`pki` cho `pki_ca`) | API Gateway (admin tạo token, vô hiệu node) |
| `node_project_consent` | Policy Engine | `policy` | `node_gateway` khi nhận `CapabilityReport` (bản chiếu từ node, 04 §16); không có lời gọi từ API Gateway |
| `agent_framework`, `agent_definition` | Agent Registry | `agent_registry` | API Gateway; migration nạp sẵn |
| `workflow_definition`, `approval` | Workflow Orchestrator | `wb-workflow` | API Gateway (tạo định nghĩa, quyết định duyệt) |
| `workflow_run`, `workflow_task`, `workflow_timer` | Workflow Backend (ADR-0004 điểm 3) | `wb-workflow` (triển khai native) | Workflow Orchestrator qua trait |
| `agent_execution` (nhóm trạng thái) | Workflow Orchestrator (máy trạng thái `AgentExecution`, ngoài trait; 05 mục 9) | `wb-workflow::executions` (module ngoài `native/`, được phép dùng `wb-store`; 02 §4, CI-02) | Ingest, Task Dispatcher, sweeper lease |
| `agent_execution` (nhóm lease) | Task Dispatcher (ADR-0005 điểm 5) | `dispatcher` | Heartbeat (gia hạn), đối soát khi nối lại (`reconcile_started_at`), bên gửi outbox (làm mới lease khi gửi `DISPATCH_TASK` `pending`, ADR-0018 điểm 3); cả ba gọi hàm của `dispatcher`, không ghi thẳng. Workflow Orchestrator gọi Task Dispatcher để tăng fence ở E10, E11 |
| `execution_policy_snapshot` | Policy Engine | `policy` | Workflow Orchestrator ở E2. ADR-0035 (proposed, 2026-12-26) đổi hàng này: `policy` tính nội dung, `wb-workflow::executions` ghi hàng ở E2. Hàng này được sửa khi ADR được chấp nhận |
| `event_stream`, `platform_event`, `worker_instance` | Event Store | `wb-store` (ingest) | `node_gateway` (event của node), `wb-workflow` (event của run) |
| `command` (insert) | Message Transport, hàm outbox | `wb-store` (outbox) | Workflow Orchestrator, Task Dispatcher |
| `command` (`status`, `sent_at`, `delivered_at`, `expired_at`) | Message Transport | `node_gateway` | |
| `evidence_artifact`, kho nội dung | Artifact Storage | `artifacts` | Ingest (tạo `pending` từ `EVIDENCE_CREATED`), RPC upload. Bên ghi thứ hai, ngoại lệ (ADR-0033, proposed, chưa xây): lệnh `wb-server break-glass`, bằng role chủ sở hữu, chỉ để đánh dấu, xoá hash và `failure`, và xoá file |
| `secret_ref` | Policy Engine (08) | `secrets` (02) | API Gateway; `node_gateway` (`FetchSecret`, chỉ đọc và cập nhật `last_used_at`) |
| `secret_fetch` | Policy Engine (08) | `secrets` | `node_gateway` (`FetchSecret`) |
| `audit_record` | Hàm audit | `wb-store` (audit) | Mọi module, trong transaction của hành động |

Hệ quả kiểm được: test kiến trúc ở 10 có thể quét mã nguồn để xác nhận mỗi hàm ghi của `wb-store` chỉ được gọi từ đúng module ở bảng trên.

## 5. Bất biến

- `platform_event`, `audit_record`, `execution_policy_snapshot`: trigger `BEFORE UPDATE OR DELETE` ném lỗi. Role ứng dụng không có quyền `UPDATE`, `DELETE` trên ba bảng này. Sửa sai bằng event mới (source §3, ADR-0005 điểm 8).
- `agent_definition`, `workflow_definition`: trigger chỉ cho đổi `archived_at`.
- `agent_execution.policy_snapshot_id` và `credential_mode` chỉ được đặt một lần (WB-001 §10, D24):
  - Trigger `BEFORE UPDATE` từ chối đổi khi `policy_snapshot_id` đã có giá trị.
  - `CHECK` buộc hai cột cùng rỗng hoặc cùng có.
  - Khoá ngoại ghép `(policy_snapshot_id, project_id, credential_mode)` buộc bản chép bằng `credential_mode` của snapshot, và snapshot thuộc đúng project.
- Migration 0001 kết thúc bằng phép kiểm quyền hiệu lực của `wb_app` (WB-001 §10, D19, D45): sai thì 0001 thất bại và không để lại gì. Các trường hợp sai:
  - `wb_app` có `CREATE` trên schema nào đó, trừ `pg_*` và `information_schema` (schema trùng tên role đứng đầu `search_path` và che tên bảng), hoặc `CREATE`/`TEMP` trên database;
  - `wb_app` là thành viên của role nào đó;
  - `wb_app` có `UPDATE`, `DELETE` hay `TRUNCATE` trên ba bảng bất biến và `schema_migration`, hoặc `TRUNCATE`, `TRIGGER` hay `REFERENCES` trên bảng nào đó của schema `public`;
  - `wb_app` có `UPDATE` mức cột trên ba bảng bất biến và `schema_migration`, hoặc `INSERT` (mức bảng hay mức cột) trên `schema_migration`;
  - `wb_app` có `DELETE` trên `agent_execution`;
  - một mục default ACL (`ALTER DEFAULT PRIVILEGES`) cấp quyền cho `wb_app`;
  - một mục parameter ACL (ví dụ `SET` trên `session_replication_role`, tắt mọi trigger) cấp quyền cho `wb_app`;
  - `wb_app` sở hữu đối tượng nào đó (bảng, schema, database);
  - role chạy migration không sở hữu database, hay không sở hữu `public` qua membership.

  Không dựa vào việc `REVOKE` thành công, vì `REVOKE` không có tác dụng chỉ là WARNING. Hai phép kiểm default ACL và parameter ACL chỉ xét mục cấp cho chính `wb_app`; mục cấp cho `PUBLIC` không được kiểm.
- Hai role Postgres (ĐX-07-9): role chủ sở hữu chạy migration; role ứng dụng chỉ có DML theo bảng trên. Tiến trình `wb-server` đang phục vụ chỉ có `WB_DATABASE_URL` (role ứng dụng) và không bao giờ giữ credential của role chủ sở hữu; thấy `WB_MIGRATION_DATABASE_URL` trong môi trường của mình thì từ chối khởi động (fail closed, CI-06 (e)). Migration chạy bằng lệnh riêng `wb-server migrate`, đọc `WB_MIGRATION_DATABASE_URL`, chạy một lần rồi thoát (01 mục 9.1, 10). Role chủ sở hữu tính lại được chuỗi audit, nên chuỗi dùng HMAC với khoá ngoài DB (08 §12).
- Tên và quyền của hai role, cố định trong 0001 nên đóng băng cùng C6 (`docs/specs/WB-001-tasks.md` §2.11):
  - Role ứng dụng tên là `wb_app`. Operator, file compose (M1) hoặc script cụm test tạo nó trước khi chạy migration, chỉ với `LOGIN`. 0001 thất bại ngay từ đầu, trước khi tạo gì, khi `wb_app` không tồn tại, khi migration chạy bằng chính `wb_app`, hoặc khi `wb_app` có `SUPERUSER`, `CREATEROLE`, `CREATEDB` hay `BYPASSRLS`.
  - `wb_app` có `USAGE` trên schema `public` và DML trên mọi bảng của mục 3: `SELECT`, `INSERT`, `UPDATE`, `DELETE`, trừ các bảng sau. `agent_definition`, `workflow_definition`: không `DELETE` (định nghĩa có phiên bản). `agent_execution`: chỉ `SELECT`, `INSERT`, `UPDATE`, không `DELETE`, vì trigger đặt-một-lần của `policy_snapshot_id`/`credential_mode` chỉ thấy `UPDATE`, nên `DELETE` rồi `INSERT` lại cùng id sẽ gắn execution với snapshot khác (D45). `platform_event`, `audit_record`, `execution_policy_snapshot`: chỉ `SELECT`, `INSERT`. `schema_migration`: chỉ `SELECT`. `pki_ca`: từ migration 0002 chỉ `SELECT`, `INSERT` (WB-009, 2026-12-24). Không có quyền DDL, không sở hữu gì.
  - Role chủ sở hữu là role chạy `wb-server migrate`, không có tên cố định. Nó sở hữu database, không phải superuser. Nó tạo extension `citext` (extension trusted) với tư cách chủ database. 0001 thu hồi `CREATE` trên `public` và `TEMPORARY` trên database khỏi `PUBLIC`.
  - Test dùng hai biến riêng `WB_TEST_OWNER_DATABASE_URL` (role `wb_owner`) và `WB_TEST_APP_DATABASE_URL` (role `wb_app`), không bao giờ đọc tên của production.
  - Nhánh break-glass của 08 §12a không có trong 0001; nó đi bằng migration riêng về sau (thay đổi cộng thêm). Thêm 2026-12-24 (WB-009, đã dựng, chưa nghiệm thu): migration đó là `0002_break_glass_redaction.sql` (ADR-0028). Nó cũng thêm index `event_stream (node_id, created_at)` và `execution_node (last_boot_id)`, và thu lại UPDATE, DELETE trên `pki_ca` của `wb_app`.
- File trong kho nội dung artifact không bao giờ bị ghi đè (địa chỉ theo hash).

## 6. Lưu giữ

Mọi con số là đề xuất. Việc dọn do một sweeper trong `wb-server` làm, xoá theo lô.

| Dữ liệu | Lưu giữ trong P0 | Ghi chú |
|---|---|---|
| `platform_event` | Vĩnh viễn | Không xoá trong P0 (ADR-0005 điểm 8). Sau P0: partition theo tháng của `recorded_at`, chuyển phần cũ ra kho lưu trữ |
| `audit_record` | Vĩnh viễn | |
| `workflow_run`, `workflow_task`, `agent_execution`, `worker_instance`, `approval`, `execution_policy_snapshot` | Vĩnh viễn | Event và evidence tham chiếu tới |
| `evidence_artifact` và nội dung | Vĩnh viễn trong P0 | Chưa có GC; xem mục 8 |
| `command` | 30 ngày sau `delivered` hoặc `expired`, và chỉ khi execution liên quan đã ở trạng thái cuối; hàng `DISPATCH_TASK` giữ vĩnh viễn | Command không phải lịch sử; event mới là lịch sử. `DISPATCH_TASK` là bằng chứng node nào đã nhận cặp (execution, fence) nào, ingest cần nó để xử lý event fence cũ đến muộn (ADR-0015) |
| `workflow_timer` đã nổ | 7 ngày | |
| `user_session` hết hạn hoặc bị thu hồi | 7 ngày | |
| `enrollment_token` đã dùng hoặc hết hạn | 30 ngày | |
| `node_capability` | Thay mỗi lần báo | |
| Spool, workspace trên node | Không thuộc DB | 04 |

## 7. Migration

- File SQL đánh số trong `crates/wb-store/migrations/`, tên `NNNN_<slug>.sql`, 4 chữ số (ADR-0004 Consequences).
- Chỉ tiến. File đã merge không bao giờ sửa. Bảng theo dõi migration lưu checksum; checksum lệch thì `wb-server` từ chối khởi động.
- Chạy bằng `wb-server migrate` (role chủ sở hữu, `WB_MIGRATION_DATABASE_URL`) dưới advisory lock, trước khi khởi động server. Server khởi động kiểm phiên bản schema: cũ hơn binary hay mới hơn binary thì từ chối khởi động (01 mục 10).
- Không có migration lùi. Muốn lùi thì khôi phục bộ sao lưu ba phần (01), hoặc viết một migration tiến mới.
- Thay đổi phá vỡ đi theo expand và contract qua hai bản phát hành:
  1. Thêm cột hoặc bảng mới.
  2. Chép dữ liệu bằng một migration riêng, chạy lại được.
  3. Đổi mã sang dùng cột mới.
  4. Bỏ cột cũ trong một migration sau.
- Migration đụng dữ liệu đã có là việc cấp `critical` khi chia task.
- Bộ chạy migration (WB-001 OQ-6 (a), `docs/specs/WB-001-tasks.md` §2.11): bộ chạy riêng trong `wb-store` (`migrate.rs`) trên `tokio-postgres`, không dùng thư viện migration. File SQL nhúng vào binary. Thứ tự:
  1. Lấy advisory lock mức phiên `pg_advisory_lock(0x7762_5f6d_6967_7261)` trên một kết nối. Nếu phiên chưa đặt `lock_timeout` (giá trị `0`), bộ chạy đặt `10min` trước khi chờ lock và đặt lại sau khi lấy được; giá trị có sẵn, ví dụ `options=-c lock_timeout=...` trong URL, được giữ. Hết thời gian chờ thì trả lỗi SQLSTATE `55P03` "migration lock held by another session"; chạy lại được (WB-001 §10, D39). Không đặt `statement_timeout`, vì migration dữ liệu về sau có thể chạy lâu.
  2. Tạo bảng theo dõi nếu chưa có: `schema_migration (version integer PRIMARY KEY, name text NOT NULL, checksum text NOT NULL, applied_at timestamptz NOT NULL DEFAULT now())`. Checksum là SHA-256 hex chữ thường của đúng các byte của file.
  3. So mọi hàng đã ghi với các file của binary, trước khi áp gì: checksum lệch hoặc phiên bản lạ (binary không biết) thì dừng với lỗi.
  4. Áp từng phiên bản còn thiếu trong transaction riêng của nó, cùng hàng theo dõi. File migration không có `BEGIN`, `COMMIT`.
  5. Mở lock. Kết nối đóng thì lock cũng được nhả, nên crash không giữ lock.

  Lỗi của một bước ngoài mọi migration (lock, bảng theo dõi, đọc bảng theo dõi) mang phiên bản 0; phiên bản thật bắt đầu từ 1 (WB-001 W2, D15).
- Postgres: bản 17 là bản ghim, tối thiểu 15, vì 0001 dùng `NULLS NOT DISTINCT` và tự kiểm phiên bản (01 §8).
- Sau G1, file `0001_baseline.sql` là hợp đồng C6 (`docs/p0/contracts/freeze.json`). Đổi schema bằng file mới theo `docs/p0/contracts/change-procedure.md`.

## 8. Artifact: metadata và kho nội dung

Chốt mặc định của `00-overview.md` mục 3 (ĐX-07-10):
- Metadata nằm ở `evidence_artifact`.
- Nội dung nằm trong thư mục `WB_ARTIFACT_DIR` (01: `/var/lib/wb/artifacts`), địa chỉ theo hash.
- Kho object để sau.

Bố cục:

```
<WB_ARTIFACT_DIR>/
  .incoming/<upload-id>                      file tạm khi đang nhận
  <organization_id>/sha256/<h0h1>/<h2h3>/<sha256 đầy đủ>
```

- Gốc theo organization: dedupe chỉ trong một organization, nên không lộ "nội dung này đã tồn tại" giữa các tenant. Xoá một organization cũng chỉ là xoá một thư mục.
- Hai tầng thư mục hai ký tự hex giữ số mục mỗi thư mục nhỏ.

Đường upload (đường đi do 04 sở hữu, RPC do 06 sở hữu):
1. Daemon upload bất đồng bộ sau `EVIDENCE_CREATED` (04 mục upload). Upload có thể tới trước khi event đó được ingest, vì spool có độ trễ. Khi chưa có hàng `pending` khớp, control plane từ chối với lỗi retry được, và daemon retry theo backoff (04).
2. Header của `UploadArtifact`: control plane kiểm `workerId` đã gắn với node của phiên và với (execution, fence) của header (ADR-0015), và fence bằng fence hiện tại của execution. Fence cũ bị từ chối, và daemon xoá bản cục bộ (04). Vì vậy evidence của một attempt đã bị thay chỉ còn nếu nó kịp `stored` trước đó. Control plane kiểm `(worker_instance_id, logical_path)` khớp một hàng `pending`, và kích thước trong giới hạn (06 mục 10).
3. Ghi chunk vào `.incoming/`, tính SHA-256 dần, dừng khi vượt kích thước. Tổng byte đang nằm trong `.incoming/` của một node tối đa 2 GiB, tối đa 4 upload đồng thời mỗi node (06 mục 5.1); vượt thì `RESOURCE_EXHAUSTED`, daemon retry theo backoff.
4. Khi đóng, nội dung phải có đúng `sha256` mà header khai.
   - Hash của header khác hash trong `EVIDENCE_CREATED`: chỉ nhận khi header có `redacted = true`, tức daemon đã phải redact lại file (04). Khi đó hàng lưu cả `declared_sha256` (từ event) và `sha256` (thực), và metric lỗi redact của worker tăng.
   - Khớp: fsync file; `rename` vào chỗ (đích đã có thì nội dung giống hệt, xoá file tạm); fsync thư mục; rồi trong transaction đặt `status = stored`, `stored_at`; gửi biên nhận.
   - Không khớp: xoá file tạm, tăng `upload_attempts`; quá số lần thì `failed`, và T11 không đạt (05).
5. File đã lưu có quyền chỉ đọc cho user của `wb-server`.

Bổ sung 2026-12-27 (ADR-0033, proposed, chưa xây), cho đường upload và kho:
- Lúc mở: hàng đã đánh dấu hoặc đã xoá nội dung thì `FAILED_PRECONDITION`, daemon xoá bản cục bộ; lệnh break-glass đang giữ lock của organization thì `UNAVAILABLE`. Không giữ kết nối hay lock trong lúc nhận chunk.
- Bước 4, sau khi file tạm đã fsync: một transaction thử lấy lock (không được thì `UNAVAILABLE`), rồi **đọc lại hàng dưới lock, trước khi xem đích và trước `rename`**. Hàng đã bị đánh dấu hoặc xoá nội dung trong lúc đó thì `FAILED_PRECONDITION`, xoá file tạm, không đặt file trở lại. Một trong hai hash thuộc một lần xoá chưa xong thì `UNAVAILABLE`. Xem đích, `rename`, fsync thư mục, `stored` và commit đều nằm dưới lock.
- `rename` lỗi hay file tạm đã mất: `UNAVAILABLE`, hàng không thành `stored`.
- Không ghi hash của nội dung (khai hay nhận được) vào `failure`, audit hay log; hash không khớp chỉ ghi mã cố định và id evidence.
- `serve` xoá mọi file trong `.incoming/` lúc khởi động, trước upload đầu tiên.
- `<organization_id>/redaction-<id>` là file đánh dấu của một lần break-glass đang mở, chỉ chứa id đó. Nó nằm ngoài `sha256/`, không phải evidence và không được đếm. Không xoá bằng tay: thiếu nó thì lần xoá đó dừng lại, file chứa secret có thể còn trên đĩa, và upload mang hash đó nhận `UNAVAILABLE` mãi. Nếu file bị mất: lệnh in tên file và id; operator kiểm đây đúng là thư mục mà `serve` dùng, tạo lại file bằng tay với nội dung là id đó, rồi chạy lại lệnh (ADR-0033 điểm 5).
- Chỉ lệnh break-glass xoá file trong `sha256/`.

Đọc ra:
- Chỉ qua API, sau kiểm quyền (08).
- Server tự chọn `Content-Type`, không lấy `mediaType` do agent khai: chỉ ảnh raster (PNG, JPEG, GIF, WebP) và `text/plain; charset=utf-8` được giữ, và chỉ khi nội dung khớp (magic bytes cho ảnh, UTF-8 hợp lệ cho text); mọi thứ khác là `application/octet-stream`.
- Mọi response nội dung luôn có `Content-Disposition: attachment`, `X-Content-Type-Options: nosniff` và `Content-Security-Policy: sandbox; default-src 'none'`. Evidence HTML, SVG hay JavaScript do agent tạo không bao giờ được hiển thị hay nạp làm script trên origin của ứng dụng (chống XSS, 08 §11, §13).

Đổi sang kho object về sau: dùng cùng khoá `<organization_id>/sha256/...` làm object key; chỉ module `artifacts` thay đổi. P0 không dựng trait cho việc này vì mới có một triển khai.

GC (sau P0): xoá blob khi không còn hàng `evidence_artifact` nào trong organization trỏ tới và đã qua hạn lưu giữ.

## 9. Sơ đồ quan hệ

```mermaid
erDiagram
  organization ||--o{ workspace : has
  workspace ||--o{ project : has
  organization ||--o{ membership : grants
  app_user ||--o{ membership : holds
  app_user ||--o{ user_session : has
  organization ||--o{ execution_node : owns
  execution_node ||--o{ node_capability : reports
  execution_node ||--o{ node_project_consent : grants
  project ||--o{ node_project_consent : scoped
  agent_framework ||--o{ agent_definition : runs
  project ||--o{ workflow_definition : defines
  workflow_definition ||--o{ workflow_run : instantiates
  workflow_run ||--o{ workflow_task : contains
  workflow_run ||--o{ workflow_timer : schedules
  workflow_task ||--o{ agent_execution : tries
  agent_execution ||--o{ agent_execution : "parent of subagent"
  agent_definition ||--o{ agent_execution : configures
  execution_policy_snapshot ||--o{ agent_execution : binds
  agent_execution ||--o{ worker_instance : "one per attempt"
  execution_node ||--o{ worker_instance : hosts
  agent_execution ||--o{ approval : requests
  agent_execution ||--o{ evidence_artifact : produces
  worker_instance ||--o{ evidence_artifact : uploads
  event_stream ||--o{ platform_event : orders
  execution_node ||--o{ command : receives
  agent_execution ||--o{ command : targets
  secret_ref ||--o{ project : "git token"
  agent_execution ||--o{ secret_fetch : "one fetch per fence"
```

## Quyết định mở

- Một cài đặt self-hosted có một hay nhiều organization trong P0? Schema hỗ trợ nhiều. Việc UI P0 chỉ hiện một organization thuộc 02 và PM. Đề xuất: schema nhiều, UI P0 một.
- Partition `platform_event` và kho lưu trữ event cũ: để sau P0, khi có số đo kích thước thật. Partition về sau đòi khoá chính chứa khoá partition. Việc đó sẽ đổi PK `(stream_id, seq)` thành `(stream_id, seq, recorded_at)` và chuyển dedupe sang một ràng buộc khác. Phải tính trước khi bảng lớn.
