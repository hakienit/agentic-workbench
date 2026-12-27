# 09. Error handling và observability

Phiên bản: bản nháp phase 1, 2026-12-14. Thuật ngữ theo glossary của `00-overview.md`. Quyết định nền: ADR-0005 (stream, seq, ack, lease, fence), ADR-0002 (heartbeat, reconnect), ADR-0003 và mục `08-security-sandbox.md` (giới hạn, vi phạm policy, redaction). Văn bản gốc: `source-details.md` §4 (bảng 10 loại lỗi, §17.2, §17.3), §5 (kết quả mong đợi của kịch bản tham chiếu).

PM đã duyệt ngày 2026-12-14 và mục này viết theo: Q-23 (thêm hai hàng lỗi sau 10 hàng gốc, ghi rõ là bổ sung), Q-16 (ba máy trạng thái tách biệt), Q-21 (artifact đi qua daemon, upload theo chunk trên kết nối mTLS), Q-24 (D-01 đến D-08).

Mục này sở hữu: danh mục mã lỗi và ánh xạ mã sang lớp retry (kiểu trong `wb-domain`), bảng lỗi, quy ước correlation và causation, schema log, tên metric và span, health check, danh mục evidence của một attempt, kịch bản tiêm lỗi. Không sở hữu: bảng chuyển trạng thái, trường retry của task và luật an toàn cho task không idempotent (mục `05-workflow-state-machine-durable-execution.md`; mục này trích mã chuyển trạng thái của mục 05 như T6, E10); `AgentErrorCode` của adapter (mục `03-agent-runtime-adapter-spec.md` §3.3, mục này gộp vào danh mục); spool và mã thoát của worker (mục `04-daemon-worker-process.md`); envelope, kiểu event và RPC (mục `06-event-protocol.md`); listener (mục `01-system-context-deployment.md`); cột (mục `07-schema-data-ownership.md`); cơ chế tiêm lỗi và test (mục `10-implementation-plan-acceptance-tests.md`).

## 1. Mã lỗi và lớp retry

Trên dây, lỗi chỉ mang `code` (dạng `nhóm.tên`), `message` đã redact và `detail` đã redact. Lớp retry và cờ retry được KHÔNG do worker chọn: control plane tra `code` trong danh mục dưới đây (mục 05 §6.2), vì worker chạy cạnh mã không tin cậy. Cờ `retryable` mà adapter gửi chỉ là gợi ý.

- Bốn lớp retry của source §17.3: `infrastructure`, `framework`, `agent_reasoning`, `testing`. `testing` không phát sinh trong P0 (không có Test Execution).
- Lớp không retry: `policy` (Q-23) và lỗi validation. Huỷ không phải lỗi (`status = Cancelled`, mục 03).
- Mã `validation.*` (R4 của mục 05) là lỗi của run (`workflow_run.failure`), không gắn vào execution nên không đi qua tra lớp retry. Ba mã đầu có tên trong bảng dưới từ 2026-12-26 (WB-011 phần A) và vào `ErrorCode` với lớp `validation` ở task T0 của `docs/specs/WB-012-tasks.md` (thay đổi cộng thêm; A-18 của WB-001 buộc hai nơi đi cùng nhau): `validation.definition` (định nghĩa không dùng được nữa lúc chạy, ví dụ framework đã tắt), `validation.policy_ceiling` (yêu cầu rộng hơn trần, hoặc policy đã lưu không đọc được), `validation.credential_mode` (chế độ credential bị tắt, hoặc không có key). Một lỗi Validating đã có mã: `policy.unsupported` (08 §4). WB-001 W2, D11.

| Mã | Nguồn | Lớp | Retry mặc định | Hàng ở mục 3 |
|---|---|---|---|---|
| `platform.unavailable` | daemon (log) | infrastructure | trong suốt | 1 |
| `node.unreachable`, `lease.expired` | control plane | infrastructure | theo mục 05 §6.3, §8 | 2 |
| `worker.crashed`, `worker.spawn_failed` | daemon | infrastructure | có | 3 |
| `worker.orphaned` | daemon | infrastructure | có | 10 |
| `sandbox.setup_failed` | daemon | infrastructure | có (node khác) | 3 |
| `input.invalid`, `protocol.error`, `credential.unavailable` | adapter (03) | framework | không | 4 |
| `runtime.unavailable`, `framework.crashed` | adapter (03) | framework | có | 4 |
| `provider.unavailable` | adapter (03) | infrastructure | có, tôn trọng retry-after nếu có | 5 |
| `tool.timeout` | adapter, worker (03) | framework | có | 6 |
| `limit.wall_clock` | daemon, adapter (03) | framework | không | 6 |
| `spool.full` | daemon | infrastructure | có | 7 |
| `artifact.integrity`, `artifact.lost` | control plane | infrastructure | không tự động (execution đã Completed nên không có attempt mới; người chạy lại run) | 8 |
| `node.shutdown` | worker runtime, daemon (04) | infrastructure | có | 2 |
| `event.integrity`, `event.quarantined` | control plane | không áp dụng (mã của audit và metric, không gắn vào execution; event bị cách ly hoặc `Rejected` theo mục 06 §5). Khi stream worker của chính node bị `Rejected` ở fence hiện tại, execution kết thúc với mã lớp `policy` của hàng 11 (`limit.output` cho quota của attempt, `policy.violation` với lý do khác), không phải mã này | không | 9 |
| `policy.revoked` | control plane (dispatcher, E3 và T9(b) của mục 05) | policy | không bao giờ | 11 |
| `policy.violation`, `policy.unsupported` | worker, daemon, adapter (03) | policy | không bao giờ | 11 |
| `limit.memory`, `limit.processes`, `limit.output` | daemon; `limit.output` cũng do worker (WB-010, 2026-12-24) | policy | không bao giờ | 11 |
| `agent.no_result` | adapter (03) | agent_reasoning | có | 12 |
| `agent.output_invalid`, `evidence.missing` | control plane; `evidence.missing` cũng do daemon khi run báo thành công mà thiếu `result.json` hoặc transcript (WB-010 phần B, 2026-12-24; 04 §11) | agent_reasoning | có | 12 |
| `validation.definition`, `validation.policy_ceiling`, `validation.credential_mode` | control plane (R4 của mục 05) | validation | không | không có: lỗi của run, không của attempt |
| `validation.submitter` (WB-012 12B-26; đã dựng 2026-12-27, bước 2 của đợt xây thứ hai: kiểm lúc Validating, `failure` ghi chuỗi cố định `submitter_not_allowed`) | control plane (R4 của mục 05) | validation | không | không có: lỗi của run, không của attempt |

Bổ sung 2026-12-25 (WB-010 phần D, trạng thái ở `docs/specs/WB-010.md`), hồ sơ `container`: `limit.memory` cũng do worker phát, khi agent bị kill vì bộ nhớ mà worker còn sống. Worker cũng phát `sandbox.setup_failed` khi agent báo thành công nhưng worker không đọc được `memory.events`; trường hợp này agent đã chạy và hồ sơ không bị bỏ. Lớp và cờ retry không đổi.

Cột "Retry mặc định" là cờ `retryable_by_default` của `ErrorCode` (C2; WB-001 §10, D34).
- Đúng: "có", "có (node khác)", "có, tôn trọng retry-after nếu có", "theo mục 05 §6.3, §8". Với dòng cuối, guard của 05 (idempotent, bằng chứng agent chưa chạy, ngân sách) quyết phần còn lại.
- Sai: "trong suốt" (không bao giờ tới tầng workflow), "không", "không tự động", "không bao giờ".

Control plane tính "retry được" bằng cờ này, rồi áp `non_retryable_errors`, rồi `retryable_errors` (05 §6.2).

`node.unreachable` mang tên trạng thái node `Unreachable` (glossary của `00-overview.md`); event ghi lại việc node vào trạng thái đó giữ tên của source là `NODE_UNAVAILABLE`. Mã của tầng thực thi (`worker.*`, `sandbox.*`, `spool.*`, `node.shutdown`, `limit.memory`, `limit.processes`, `limit.output`) là đề xuất của kiến trúc sư (ĐX-29, ĐX-36 trong `00-gaps.md`); mục 04 §11 đã dùng đúng các tên này và phân biệt chi tiết bằng trường `reason` của payload. Ghi đè theo task (`retry.retryable_errors`, `retry.non_retryable_errors`, mục 05 §6.1) không mở được lớp `policy`: định nghĩa có mã `policy.*` hay `limit.memory|processes|output` trong `retryable_errors` bị từ chối lúc lưu. Ngược lại, `lease.expired` trong `non_retryable_errors` được chấp nhận lúc lưu và được tôn trọng (PM duyệt 2026-12-15: WB-001 §10, D37, P-2 (a)): task idempotent mất node quá lease thì fence tăng ngay, E9 `lease.expired`, T12, thay vì attempt mới; task không idempotent vẫn T8 Suspended, vì attempt có thể còn chạy (05 §8).

**Ai quyết thử lại.** Mục 05 §6 sở hữu trường retry (ngân sách theo lớp, backoff, `cancel.grace_ms`, `timeout_ms`, `approval.timeout_ms`, `required_evidence`) và luật an toàn §6.3: task không idempotent chỉ tự chạy lại khi có bằng chứng dương tính rằng agent chưa chạy (`TASK_REJECTED`, gồm `deadline_exceeded` cho `DISPATCH_TASK` gửi lại sau sự cố; `EXECUTION_FAILED` của daemon với `worker_spawned = false`; command có `sent_at` rỗng). "Chưa thấy `EXECUTION_STARTED`" không phải bằng chứng. Mục này không định nghĩa lại các trường đó. Kịch bản tham chiếu (phân tích repo, viết báo cáo) khai báo `idempotent: true`, nên đường worker crash của nó tự chạy attempt mới.

Hai loại retry:
- **Retry trong suốt**: ở tầng truyền tải (reconnect, gửi lại từ spool, upload lại chunk). Không tạo attempt, không đổi trạng thái, không tính vào ngân sách.
- **Retry ở mức workflow**: orchestrator quyết định theo mục 05 (lớp infrastructure: attempt mới của cùng `AgentExecution`, E10; lớp framework và agent reasoning: `AgentExecution` mới ở T7).

## 2. Bảng lỗi

Mười hàng đầu là bảng gốc (source §4, giữ đúng tên). Hai hàng cuối là bổ sung theo Q-23. Cột "Trạng thái bị ảnh hưởng" chỉ nêu điểm đến kèm mã chuyển trạng thái của mục 05; chi tiết và guard ở mục 05.

| # | Lỗi | Phát hiện | Ai quyết | Lớp retry, mã | Trạng thái bị ảnh hưởng | Evidence |
|---|---|---|---|---|---|---|
| 1 | Platform unavailable (control plane hoặc Postgres) | Daemon: stream đứt, không ack. Control plane: `/readyz` trượt khi mất DB. Khi khởi động lại: `recover` của `WorkflowBackend` (mục 05) | Workflow Backend tiếp tục từ DB khi sống lại (ADR-0004); không ai quyết trong lúc chết | `infrastructure`, trong suốt; `platform.unavailable` | Không đổi. Ân hạn khởi động `reconnect_backoff_max + lease` (mặc định 105 s, ghi vào hạn lease và timer trong DB; mục 05 §8, ADR-0018), nên control plane chết lâu không biến thành hàng loạt lease hết hạn giả. Mất Postgres mà tiến trình còn sống được xử lý như restart: sweeper và timer dừng, ân hạn chạy khi DB về (05 §8 Bổ sung 2) | Log `control_plane.recovered` (run tiếp tục, timer quá hạn, command trong outbox); metric outbox |
| 2 | Daemon disconnected | Control plane: 3 heartbeat lỡ (15 s mỗi lần, ADR-0002), event `NODE_UNAVAILABLE`. Lease hết hạn sau 3 chu kỳ heartbeat (ADR-0005) | Task Dispatcher và Workflow Orchestrator theo luật lease (ADR-0005 quyết định 7, mục 05 §8); người quyết khi Suspended | `infrastructure`; `node.unreachable`, `lease.expired`; node drain hoặc bị vô hiệu: `node.shutdown` | Idempotent: fence tăng ngay, E10, T6; hết ngân sách infrastructure, hoặc task ghi `lease.expired` trong `non_retryable_errors` (P-2 (a)): fence tăng ngay, E9, T12. Không idempotent: fence giữ, T8 Suspended; T9(a) tự về Running nếu chính daemon đó quay lại với đúng fence | `NODE_UNAVAILABLE`, `EXECUTION_LEASE_EXPIRED` (tên theo mục 05, mục 06 chốt); metric `wb_lease_expired_total` |
| 3 | Worker crash | Daemon thấy worker thoát bất thường; ghi `WORKER_EXITED` và `EXECUTION_FAILED` trên stream của daemon, kèm `final_worker_seq`, `worker_spawned` (mục 05 §4.1) | Workflow Orchestrator theo mục 05 §6 | `infrastructure`; `worker.crashed`; spawn hỏng: `worker.spawn_failed`, `sandbox.setup_failed` | Idempotent hoặc `worker_spawned = false`: E10, T6 rồi T7. Không idempotent và đã spawn: E9, T8 Suspended. Hết ngân sách: E9, T12 | Payload: mã thoát, tín hiệu, 64 KiB stderr cuối đã redact, đỉnh bộ nhớ, CPU, thời lượng; artifact log và transcript tới thời điểm crash |
| 4 | Framework exception | Adapter: tiến trình agent thoát lỗi, sai giao thức, CLI chưa đăng nhập, thiếu runtime (bảng `AgentErrorCode`, mục 03) | Adapter chuẩn hoá mã; control plane tra lớp; orchestrator quyết | `framework`; `framework.crashed`, `runtime.unavailable` (retry); `protocol.error`, `input.invalid`, `credential.unavailable` (không) | E9; còn ngân sách: T6, `AgentExecution` mới ở T7; hết: T12 | `EXECUTION_FAILED`; transcript; dòng giao thức hỏng (đã redact) trong log |
| 5 | LLM provider unavailable | Adapter đọc kết quả lỗi của CLI (rate limit, quá tải, 5xx, lỗi mạng); log của proxy xác nhận lỗi kết nối tới host nhà cung cấp | Orchestrator theo backoff của lớp infrastructure; retry-after (nếu có) nâng thời gian chờ | `infrastructure`; `provider.unavailable` | Như hàng 3 (luật an toàn của mục 05 áp dụng: agent đã chạy với task không idempotent thì Suspended) | `EXECUTION_FAILED` kèm HTTP status và retry-after; log của proxy |
| 6 | Tool timeout | Worker: `AGENT_TOOL_CALL` không có kết quả quá `limits.toolCallTimeoutSeconds`. Daemon: quá `limits.wallClockSeconds` (= `timeout_ms` của task) | Tool timeout: worker gửi SIGINT cho agent, quá `cancel.grace_ms` thì worker kill process group của agent (thang mục 03 §8), attempt kết thúc `tool.timeout`. Khác nguồn ("timeout, huỷ và báo cáo" cho từng tool): CLI headless không huỷ riêng được một tool call, nên cả attempt dừng (D-15, PM duyệt 2026-12-14: ĐX-61). Wall clock: worker tự dừng ở `timeout_ms` (thang SIGINT, SIGTERM sau `cancel.grace_ms`, SIGKILL sau thêm `kill_grace / 3`); control plane gửi `CANCEL_EXECUTION (timeout)` ở `timeout_ms + lease`; worker treo thì daemon kill cả sandbox ở `grace + kill_grace` sau lệnh huỷ, hoặc ở đồng hồ cứng `wallClockSeconds + lease + grace + kill_grace` (mục 04 §12). Orchestrator quyết retry | `framework`; `tool.timeout` (retry), `limit.wall_clock` (không) | Như hàng 4 | Tool call treo (tên, tham số đã redact, thời điểm bắt đầu); transcript |
| 7 | Event delivery failure | Worker tới daemon: ghi IPC lỗi. Daemon tới control plane: không ack trong `eventAckTimeoutMs` (mặc định 30 s, gửi trong `Welcome`), hoặc stream đứt | Daemon tự xử lý; không có quyết định ở mức workflow | `infrastructure`, trong suốt; kẹt quá lâu: `spool.full` | Không đổi. Spool gần đầy: daemon báo capacity 0. Spool đầy: backpressure lên worker. Kẹt quá `spool.stall_timeout` (mặc định 10 phút, mục 04 chốt): huỷ execution với `spool.full` | Metric spool trong heartbeat; log `spool.backpressure` |
| 8 | Artifact upload failure | Daemon: upload chunk lỗi. Control plane: hash không khớp | Daemon retry trong suốt; control plane quyết hash; orchestrator quyết khi timer `evidence_wait` nổ (mục 05) | `infrastructure`; sai hash lần hai: `artifact.integrity`; `evidence_wait` nổ: `artifact.lost` | Không đổi trong lúc retry. Task chỉ Completed khi `required_evidence` đã lưu và khớp hash (T11 của mục 05). `evidence_wait` nổ: T12 | Metric `wb_artifact_hash_mismatch_total`, `wb_artifacts_lost_total`; artifact giữ trong thư mục `artifacts/` của daemon tới khi control plane xác nhận đã lưu (mục 04 §13). Không có attempt mới vì execution đã Completed (mục 05 §6.2) |
| 9 | Duplicate event | Control plane: insert trùng `(stream_id, seq)` | Không ai; ingest idempotent (ADR-0005) | Không áp dụng | Không đổi; vẫn ack | Metric `wb_events_duplicate_total`. Trùng khoá mà khác `event_id` (với placeholder: khác `claimedEventId`): `event.integrity`, `AuditRecord`, metric `wb_event_integrity_errors_total`. Event bị từ chối vì lý do khác (lạ, sai toàn vẹn, sai schema, vượt quota của attempt; mục 06 §5) không bao giờ làm kẹt stream: stream daemon lưu placeholder `quarantined` rồi ack; stream worker nhận `Rejected`, daemon kill worker, bỏ stream và phát `EXECUTION_FAILED (reason = rejected)`, execution E9 (`limit.output` hoặc `policy.violation`) rồi T12, không retry (ADR-0015 điểm 10); metric `wb_events_quarantined_total`. Tốc độ event của node vượt mức chỉ làm control plane xử lý chậm, không cách ly (mục 06 §5.1); metric `wb_node_ingest_throttled_seconds_total` |
| 10 | Worker orphaned | Daemon khởi động: quét bản ghi worker của `boot_id` cũ. Mỗi heartbeat: control plane so cặp (execution, fence) daemon báo với DB. Worker: IPC EOF thì tự kill agent và thoát | Fence cũ hoặc execution đã kết thúc: control plane gửi `STOP_WORKER`. Worker của boot cũ: daemon tự kill | Không áp dụng (dọn dẹp); nếu fence còn hiện hành: `worker.orphaned` | Không đổi với attempt hiện tại. Fence còn hiện hành: xử lý như hàng 3 | Log và `AuditRecord` việc kill; số event bị bỏ ghi trên stream của daemon (ADR-0005 quyết định 6); metric `wb_node_orphans_killed_total` |
| 11 | **Bổ sung (Q-23):** Vi phạm policy | Worker: tool bị deny đã chạy, delegate khi không cho phép (tripwire, mục 03). Daemon: vượt `maxPolicyDenials`, vượt giới hạn tài nguyên hoặc output (mục 08 §5). Adapter: snapshot đòi thứ không cưỡng chế được | Worker hoặc daemon dừng ngay; không retry; người duyệt được báo | `policy`; `policy.violation`, `policy.unsupported`, `policy.revoked` (dispatcher thấy điều kiện làm hẹp quyền đã đổi, mục 08 §2), `limit.memory`, `limit.processes`, `limit.output` | E9, T12 ngay; run theo fail-fast của mục 05 | `EXECUTION_FAILED`; `AuditRecord` `policy.violation`; danh sách denial; cờ trên UI cho người có `approval.decide` |
| 12 | **Bổ sung (Q-23):** Agent không đạt kết quả | Adapter: agent bỏ cuộc, hết lượt, output sai schema (`agent.no_result`). Control plane: validate lại output theo schema của `AgentDefinition` (không tin worker); thiếu `required_evidence` | Orchestrator theo ngân sách `agent_reasoning` (mặc định 0, mục 05) | `agent_reasoning`; `agent.no_result`, `agent.output_invalid`, `evidence.missing` | `EXECUTION_COMPLETED` mà output không đạt: T6 nếu còn ngân sách, không thì T12 | Output thô đã redact (artifact); lỗi validate schema |

## 3. Luồng khôi phục

### 3.1 Daemon mất kết nối

```mermaid
sequenceDiagram
  participant W as Worker
  participant D as Daemon
  participant CP as Control plane
  Note over D,CP: stream đứt
  W->>D: event tiếp tục qua IPC
  D->>D: ghi spool, không xoá (chưa ack)
  CP->>CP: 3 heartbeat lỡ, NODE_UNAVAILABLE
  D->>CP: reconnect, backoff 1 s tới trần (mặc định 60 s), jitter trong trần
  alt quay lại trước khi lease hết
    CP-->>D: handshake: mức ack của từng stream
    D->>CP: gửi lại phần spool sau mức ack
    D->>CP: heartbeat liệt kê (execution, fence), lease được gia hạn
  else lease đã hết, task idempotent
    CP->>CP: fence+1, E10, giao node khác khi T7
    D->>CP: reconnect, heartbeat báo (execution, fence cũ)
    CP-->>D: STOP_WORKER, event fence cũ bị từ chối và đếm
    D->>W: kill, bỏ phần spool của stream đó
  else lease đã hết, task không idempotent
    CP->>CP: T8 Suspended, fence giữ nguyên
    D->>CP: reconnect, báo execution còn chạy đúng fence
    CP->>CP: T9(a): gia hạn lease, WorkflowTask về Running
  end
```

Daemon không bao giờ tự dừng worker chỉ vì mất kết nối; chỉ control plane quyết qua fence và `STOP_WORKER`. Mọi so sánh hết hạn lease dùng đồng hồ của Postgres, không dùng đồng hồ của node.

### 3.2 Worker crash

```mermaid
sequenceDiagram
  participant W as Worker
  participant D as Daemon
  participant CP as Control plane
  W--xD: thoát bất thường
  D->>D: đọc IPC tới EOF, spool mọi event còn lại của worker
  D->>D: kill cây tiến trình còn sót, dọn sandbox, giữ artifact đã khai báo trong artifacts/ để upload, xoá workspace
  D->>CP: WORKER_EXITED + EXECUTION_FAILED (stream daemon): worker.crashed, final_worker_seq, worker_spawned
  CP->>CP: chờ stream worker ingest tới final_worker_seq (mục 05 §4.1)
  CP->>CP: tra lớp của mã, áp luật retry của mục 05
  alt idempotent và còn ngân sách
    CP->>CP: E10, T6 Retrying, timer backoff, rồi T7: dispatcher chọn node phù hợp, fence+1
  else không idempotent, đã spawn
    CP->>CP: E9, T8 Suspended, chờ người
  else hết ngân sách
    CP->>CP: E9, T12 Failed
  end
```

Nếu worker đã kịp lưu một event kết thúc cho attempt, event của daemon chỉ là thông tin thêm; luật thứ tự giữa stream ở mục 05 §4.1 bảo đảm event kết thúc của worker đang trên đường không bị giành mất.

### 3.3 Worker mồ côi

Daemon ghi một bản ghi cho mỗi worker trong thư mục trạng thái của nó (pid, thời điểm bắt đầu tiến trình, `boot_id`, execution, fence; container: nhãn `wb.worker_id`). Worker theo dõi EOF của IPC, nên daemon chết thì worker tự kill agent và thoát (hồ sơ `process`; với `container` là **Chưa xác minh**, mục 04 §4.1). Trên Linux, pid namespace kéo theo mọi tiến trình con; `PR_SET_PDEATHSIG` chỉ là lớp thêm, và chỉ đúng khi worker được spawn từ thread sống lâu (mục 04 §14.4). Đường bảo đảm cuối cùng là daemon mới dọn theo bản ghi và nhãn. Chi tiết dọn dẹp: mục 04.

```mermaid
flowchart TD
  A[Daemon khởi động, boot_id mới] --> B[Quét bản ghi worker của boot cũ và container có nhãn wb.node_id]
  B --> C{Tiến trình cùng pid và thời điểm bắt đầu còn sống?}
  C -- không --> E[Xoá bản ghi]
  C -- có --> D[Kill cây tiến trình hoặc xoá container, ghi audit]
  D --> F[EXECUTION_FAILED worker.orphaned cho cặp execution, fence]
  F --> G{Fence còn hiện hành ở control plane?}
  G -- có --> H[Xử lý như Worker crash]
  G -- không --> I[Bỏ qua, đếm]
  E --> J[Handshake: danh sách execution đang chạy không có execution đó]
  J --> K[Control plane gia hạn lease, chờ đối soát: replay spool tới lastSeq và kết quả của DISPATCH_TASK gửi lại]
  K --> L{Có sự việc dương tính?}
  L -- EXECUTION_COMPLETED hoặc event kết thúc khác --> M[Áp như thường]
  L -- worker.orphaned hoặc worker.crashed --> H
  L -- TASK_REJECTED deadline_exceeded --> N[Agent chưa chạy: E5, T9c nếu Suspended]
  L -- đối soát xong mà không có gì --> H
```

Control plane không kết luận "đã mất" lúc handshake (mục 05 §8 Bổ sung 1, ADR-0018 điểm 1): `EXECUTION_COMPLETED` có thể còn trong spool.

Mỗi heartbeat là một lần đối soát: control plane trả `STOP_WORKER` cho mọi cặp (execution, fence) mà fence đã cũ hoặc execution đã kết thúc.

### 3.4 Event và artifact giao không được (spool)

```mermaid
sequenceDiagram
  participant W as Worker
  participant D as Daemon (spool)
  participant CP as Control plane
  W->>D: event qua IPC
  D->>D: redact lớp 1, ghi spool bền, rồi mới chuyển
  D->>CP: event
  CP->>CP: redact lớp 2, insert ON CONFLICT DO NOTHING
  CP-->>D: ack = seq liên tục cao nhất
  D->>D: xoá spool tới mức ack
  W->>D: EVIDENCE_CREATED (logicalPath, sha256, kích thước, loại, worker đã redact và băm)
  D->>D: spool event, mở file từ fd của out/ không theo link, chép ra artifacts/, băm lại, redact lại nếu cần
  D->>CP: event EVIDENCE_CREATED (theo spool)
  D->>CP: UploadArtifact theo chunk (RPC của mục 06), luôn từ chunk đầu
  CP->>CP: chưa có evidence pending: lỗi retry được, có: kiểm node, worker, fence, hash, ghi EvidenceArtifact stored
  CP-->>D: ArtifactReceipt
  D->>D: xoá bản cục bộ trong artifacts/
```

Đường đi chi tiết và giới hạn kích thước spool: mục 04. Gửi lại sau reconnect: mục 06. Event của worker chưa kịp ghi vào pipe thì mất khi worker crash (ADR-0005); dữ liệu đã vào pipe được daemon rút tới EOF (mục 04 §10); daemon luôn bù bằng `EXECUTION_FAILED`.

## 4. Huỷ an toàn (AC-15)

Luồng và chuyển trạng thái ở mục 05 §5 (T13, E11, timer `cancel_grace`, cờ `cancel_unconfirmed`). Mục này thêm phần thực thi ở node và các điều kiện phải đo được:

```mermaid
sequenceDiagram
  participant U as Người dùng
  participant CP as Control plane
  participant D as Daemon
  participant W as Worker
  participant A as Tiến trình agent
  U->>CP: huỷ (quyền run.cancel), AuditRecord
  CP->>CP: T13 + CANCEL_EXECUTION vào outbox + timer cancel_grace, cùng transaction
  CP->>D: CANCEL_EXECUTION (fence)
  D->>W: huỷ qua IPC
  W->>A: adapter.cancel: SIGINT (kết thúc lượt sạch)
  opt agent chưa thoát sau grace
    W->>A: SIGTERM, rồi SIGKILL sau kill_grace / 3
  end
  W->>D: flush event, báo evidence đã có (đánh dấu partial)
  alt worker thoát trong grace + kill_grace
    W->>D: EXECUTION_CANCELLED, worker thoát
  else worker treo quá grace + kill_grace
    D->>W: SIGKILL cả cây (cgroup.kill, xoá container, hoặc process group + quét)
    D->>CP: EXECUTION_CANCELLED (stream daemon, final_worker_seq, confirmed: true)
  end
  D->>D: dọn sandbox, xoá workspace, xoá secret khỏi bộ nhớ
```

Điều kiện an toàn, mỗi điều có một kiểm trong FI-20:
- Huỷ idempotent: command dedupe theo `command_id` và `idempotency_key`; huỷ execution đã kết thúc là no-op.
- Không để lại tiến trình: daemon chỉ gửi `EXECUTION_CANCELLED` sau khi xác nhận cây tiến trình hoặc container đã chết (giới hạn trên macOS: mục 08 §16).
- Không để lại secret hay workspace trên node.
- Evidence tạo trước khi huỷ vẫn được upload, mang `partial: true`.
- Subagent chạy trong cùng worker nên dừng cùng parent.
- Huỷ khi node mất kết nối: `cancel_grace` nổ thì fence tăng, execution Cancelled với `cancel_unconfirmed`; UI hiện "huỷ chưa được node xác nhận" vì side effect có thể đã tiếp tục (mục 05 §5 bước 5).
- Huỷ đua với hoàn tất: trạng thái cuối đến trước thắng; run vẫn Cancelled (mục 05 R9).

## 5. Correlation ID và causation ID (AC-14)

**Correlation ID**: một giá trị cho cả `WorkflowRun` (G-18), bằng chính `workflowRunId` (UUIDv7, sinh lúc submit; khớp mục 06 §2). Không sinh giá trị riêng: một id ít hơn để giữ đồng bộ. Cùng một giá trị xuất hiện ở:

| Nơi | Cách mang |
|---|---|
| API | Trả trong body khi submit; header `X-Correlation-Id` trên response của route thuộc một run |
| DB | `id` của `WorkflowRun`; cột `correlation_id` trên `command`, `platform_event`, `audit_record`; `evidence_artifact` qua `run_id` (mục 07) |
| Command xuống daemon | Trường của message Command (mục 06) |
| RPC ngoài stream chính (upload artifact, lấy secret) | metadata gRPC `x-wb-correlation-id`, cùng `traceparent` |
| Daemon tới worker | Handshake IPC (mục 04) và biến môi trường `WB_CORRELATION_ID`, `WB_WORKFLOW_RUN_ID`, `WB_TASK_ID`, `WB_EXECUTION_ID`, `WB_ATTEMPT`, `WB_FENCE`, `WB_WORKER_ID` |
| Event từ worker và daemon | Trường `correlationId` của envelope; control plane từ chối event có `correlationId` khác của run (`event.integrity`) |
| Log | Trường `correlation_id` trên mọi dòng thuộc một run, ở cả ba binary |
| Artifact | Metadata của `EvidenceArtifact`; log của attempt là artifact (mục 12) |
| UI | Trang run hiện correlation ID có nút sao chép; ô tìm kiếm nhận correlation ID; trang audit lọc theo nó |

Event chỉ của node (`NODE_REGISTERED`, `NODE_UNAVAILABLE`, ...) không thuộc run nào: `correlationId` = `nodeId` (mục 06, ĐX-06-2). Log của node ngoài execution dùng `node_id`, không đặt `correlation_id`.

**Causation ID**: trỏ tới thứ gây ra bản ghi này: `eventId`, `command_id`, hoặc id của `AuditRecord` khi nguyên nhân là hành động của người (submit, huỷ, duyệt, quyết định cho task Suspended). Mọi id đều là UUIDv7 nên không trùng giữa các bảng. Chuỗi causation đi ngược từ một event bất kỳ về tới người đã submit.

**Request ID**: mỗi request HTTP hoặc gRPC có một `request_id` (UUIDv7), trả trong header `X-Request-Id` của mọi response, kể cả response lỗi. Không đưa vào body lỗi (sửa 2026-12-15 theo WB-003: body của các lần đăng nhập sai phải giống hệt nhau; hình dạng body lỗi: mục 02 §6.1). Dùng cho thao tác không thuộc run (đăng nhập, quản trị).

## 6. Log có cấu trúc

JSON một dòng mỗi bản ghi, phát qua `tracing` ở cả ba binary. Log là telemetry, không phải event (source §3).

Ghi chú 2026-12-15 (WB-003, M1): `wb-server` không dùng `tracing-subscriber`, vì định dạng `json` của nó không đổi được tên khoá `timestamp` thành `ts` và `message` thành `msg`. Thay vào đó `wb-server` tự cài một `tracing::Subscriber` nhỏ: chỉ ghi event, bỏ qua span (M1 chưa dùng span, mục 8), thêm panic hook ghi qua cùng đường. Không thêm crate nào. `wb-daemon` và `wb-worker` chọn cách làm khi tới ticket của chúng; nếu cần span (mục 8), cách tự viết được thay bằng `tracing-subscriber` với `FormatEvent` riêng.

| Trường | Bắt buộc | Ghi chú |
|---|---|---|
| `ts` | có | RFC 3339, UTC, mili giây |
| `level` | có | `error` cần người vận hành; `warn` suy giảm đã tự xử lý; `info` vòng đời; `debug` tắt mặc định |
| `service` | có | `wb-server`, `wb-daemon`, `wb-worker` |
| `version` | có | phiên bản binary |
| `instance_id` | có | id instance control plane, `node_id`, hoặc `worker_id` |
| `kind` | có | tên máy ổn định, ví dụ `lease.expired`, `spool.backpressure`, `proxy.denied` |
| `msg` | có | câu cho người đọc |
| `target` | có | module Rust |
| `correlation_id`, `causation_id`, `request_id` | khi có | mục 5 |
| `workflow_run_id`, `task_id`, `execution_id`, `attempt`, `fence`, `node_id`, `worker_id` | khi có | |
| `organization_id`, `workspace_id`, `project_id` | khi có | |
| `trace_id`, `span_id` | khi có | mục 8 |
| `error.code`, `error.class`, `error.message` | khi lỗi | mục 1 |
| `fields` | không | dữ liệu thêm, đã redact |

Nơi đến:
- Control plane: stdout; bộ thu log là việc của người vận hành.
- Daemon: stdout (journald hoặc launchd) và file xoay vòng trong thư mục trạng thái. Ghi chú 2026-12-24 (WB-009): hiện daemon chỉ ghi stderr, không có file riêng và không xoay vòng. Khi chạy như service, stderr vào journald (Linux) hoặc `~/Library/Logs/wb-daemon/wb-daemon.log` trong thư mục 0700 (macOS LaunchAgent, không xoay vòng). File xoay vòng để cho ticket sau.
- Worker: stderr; daemon đọc, redact lớp 1, ghi vào log của node và gom thành artifact `_daemon/execution-log.jsonl` của attempt; daemon phát `EVIDENCE_CREATED` cho nó trên stream daemon sau `WORKER_EXITED` (04 §13, 06 §4). Stderr của tiến trình agent thành dòng log `kind: agent.stderr` (cắt mỗi dòng ở 8 KiB).

**Redaction log**: hai lớp như mục 08 §9 (daemon trước khi spool hoặc ghi log node; control plane trước khi ghi DB hoặc log). Áp cho payload event, log, transcript, artifact văn bản, `message` và `detail` của lỗi. Thêm:
- Không bao giờ ghi giá trị secret, token session, enrollment token, khoá riêng, header `Authorization` và `Cookie`.
- Prompt và output đầy đủ không vào log; log chỉ ghi độ dài và hash, nội dung nằm trong artifact transcript. Ngoại lệ (2026-12-27, ADR-0033, proposed): không ghi hash của nội dung evidence, kể cả khi hash không khớp, và không ghi đường dẫn trong kho, vì đường dẫn chứa hash; chỉ ghi id evidence và mã lỗi. Hash còn trong log thì sau khi xoá nội dung vẫn xác nhận được một lần đoán secret yếu.
- Log truy cập HTTP ghi mẫu route, không ghi đường dẫn thô và query.
- Kiểu secret không in được, nên `{:?}` một struct chứa secret không làm lộ giá trị. Test SEC-11 (mục 08 §15) kiểm từng lớp riêng.

## 7. Metric

Định dạng Prometheus text, tiền tố `wb_`. Không dùng id của run, execution hay correlation làm label (giữ cardinality thấp). Label lấy từ dữ liệu của client bị giới hạn về tập đã biết: `route` là mẫu route đã đăng ký (route không khớp ghi `<unmatched>`), `method` là một trong `GET`, `HEAD`, `POST`, `PUT`, `DELETE`, `PATCH`, `OPTIONS`, còn lại ghi `OTHER`.

Ghi chú 2026-12-15 (WB-003, M1): M1 chỉ có `wb_http_requests_total{route,method,status}`, `wb_auth_logins_total{outcome}` (`outcome` là `reason` của `auth.login`, mục 08 §12) và, từ D-2 (PM duyệt 2026-12-15), `wb_authz_denied_total{action}`: mọi 403 trên route ghi, có ghi audit hay không; `action` chỉ nhận tên hành động ghi của mục 08 §12, 16 tên từ 2026-12-26 (`agent_definition.created`, `membership.removed`, `membership.set`, `node.activated`, `node.disabled`, `node.enabled`, `node.rootful_runtime_accepted`, `node.token_created`, `organization.created`, `project.created`, `run.submitted`, `user.created`, `user.disabled`, `user.password_reset`, `workflow_definition.created`, `workspace.created`; M1 có tám), luôn liệt kê đủ 16, kể cả giá trị 0, nên tập label cố định. Người gọi không phải label: 403 bị cửa sổ D-2 bỏ qua (không ghi audit) để lại một sự kiện log `kind` `authz_denied_suppressed` với `actor_id`, `action`, `organization_id` (§6; mục 08 §12; review D-1 và D-2, security L1, 2026-12-15). Ba bộ đếm này được viết tay ra Prometheus text, không dùng crate `prometheus`. Thêm crate khi có histogram (ví dụ `wb_http_request_duration_seconds`). Daemon không có cổng vào (ADR-0002), nên metric của node đi trong heartbeat và control plane xuất lại với label `node_id`.

Control plane:
- API: `wb_http_requests_total{route,method,status}`, `wb_http_request_duration_seconds{route}`, `wb_auth_logins_total{outcome}`, `wb_authz_denied_total{action}` (D-2, ghi chú trên).
- Kênh node: `wb_grpc_streams_active`, `wb_nodes{status}`, `wb_node_heartbeat_age_seconds{node_id}` (chưa xây ở M2: không tiêu chí nào của WB-008 cần; trang Nodes đã hiện nhịp cuối).
- Workflow: `wb_workflow_runs{state}`, `wb_workflow_task_transitions_total{from,to}`, `wb_workflow_tasks_suspended`, `wb_approvals_pending`, `wb_timers_overdue`.
- Thực thi: `wb_agent_executions_total{framework,outcome}`, `wb_agent_execution_duration_seconds{framework}`, `wb_dispatch_latency_seconds` (Queued tới Running), `wb_retries_total{class,code}`, `wb_failures_total{class,code}`.
- Lease và fence: `wb_lease_expired_total{idempotent}`, `wb_fence_rejected_total`.
- Event: `wb_events_ingested_total{source}`, `wb_events_duplicate_total`, `wb_event_integrity_errors_total`, `wb_event_ingest_lag_seconds` (`recordedAt` trừ `occurredAt`).
- Outbox: `wb_outbox_pending`, `wb_outbox_oldest_age_seconds`, `wb_commands_expired_total`.
- Artifact: `wb_artifacts_stored_total`, `wb_artifact_bytes_total`, `wb_artifact_hash_mismatch_total`, `wb_artifacts_lost_total`.
- Bảo mật: `wb_policy_denials_total{kind}`, `wb_policy_violations_total{code}`, `wb_secret_fetch_total{outcome}`, `wb_audit_chain_breaks_total`.
- Hạ tầng: `wb_db_pool_connections{state}`, `wb_db_query_duration_seconds`.

Daemon (qua heartbeat): `wb_node_workers_active`, `wb_node_capacity_slots`, `wb_node_spool_bytes`, `wb_node_spool_events_pending`, `wb_node_spool_oldest_age_seconds`, `wb_node_reconnects_total`, `wb_node_worker_exits_total{reason}`, `wb_node_orphans_killed_total`, `wb_node_egress_denied_total`, `wb_node_disk_free_bytes`.

## 8. Trace

Span của `tracing`; xuất OTLP là tuỳ chọn, tắt mặc định (đề xuất của kiến trúc sư; thêm một phụ thuộc exporter khi bật). Mỗi thao tác một trace, không phải một trace cho cả run (run có thể kéo dài hàng giờ); `correlation_id` là thuộc tính của mọi span. `traceparent` đi trong metadata gRPC và trong message Command để nối trace giữa control plane và node.

Tên span: `http.request`, `run.submit`, `workflow.step`, `dispatch.assign`, `outbox.deliver`, `event.ingest`, `daemon.command`, `worker.spawn`, `sandbox.apply`, `secret.fetch`, `adapter.execute`, `agent.tool_call`, `artifact.upload`, `artifact.verify`.

## 9. Health check

Control plane, trên listener UI (mục 01 §5.3 đã đặt `/healthz`, `/readyz` ở đó):
- `GET /healthz`: 200 khi tiến trình còn phục vụ; không kiểm phụ thuộc.
- `GET /readyz`: 200 khi mọi kiểm đạt, 503 kèm tên kiểm trượt (không kèm chi tiết lỗi). Kiểm: Postgres trả lời; migration ở đúng phiên bản; khoá chủ và khoá CA đã nạp; listener node đang nghe; vòng outbox và vòng timer đã chạy trong 30 s gần nhất. Ở M1 (WB-003 T-12, PM duyệt 2026-12-15) chỉ kiểm những gì đã có: Postgres trả lời và migration đúng phiên bản, cả hai báo dưới một tên kiểm `database` (503 `service.not_ready` với message `database`). Khoá chủ, khoá CA, listener node, vòng outbox và vòng timer được thêm vào `/readyz` cùng ticket làm ra chúng (thêm vào, không đổi luật).
- Cả ba route đi qua kiểm `Host` của mục 08 §11, nên probe và scraper phải gửi một host hợp lệ (WB-004).
- `GET /metrics`: mục 7. Đề xuất của kiến trúc sư: cùng listener UI (mục 01 không có listener metric riêng), xác thực bằng bearer token tĩnh `WB_METRICS_TOKEN`; biến trống thì route trả 404. Lý do: Prometheus không dùng được session cookie, và không cần thêm listener.

Daemon: không có cổng vào. Sức khoẻ của node hiện ở control plane qua heartbeat. Trên máy node, lệnh cục bộ (mục 04) in trạng thái kết nối, worker đang chạy, độ sâu spool, hạn chứng chỉ.

## 10. Người vận hành thấy gì

- **Trang node**: trạng thái, heartbeat cuối, phiên bản, capability gồm mức cô lập thật, worker đang chạy, độ sâu và tuổi spool, hạn chứng chỉ.
- **Trang run**: trạng thái của `WorkflowRun` và từng `WorkflowTask`, correlation ID, dòng thời gian gộp từ các stream (có thể có khoảng trống, không phải nguồn sự thật, ADR-0005), attempt hiện tại, node, worker.
- **Trang execution**: event, tool call, denial, mã lỗi kèm câu giải thích và việc nên làm, evidence kèm hash, artifact log và transcript.
- **Hàng đợi việc cần người**: `WorkflowTask` Suspended (thao tác T9(b) "chạy lại" hoặc T10 "đánh dấu thất bại", quyền `task.retry_suspended`), yêu cầu duyệt shell, vi phạm policy, huỷ chưa được node xác nhận.
- **Trang audit** (admin): lọc theo người, hành động, correlation ID; trạng thái chuỗi hash (mục 08 §12).

Ngưỡng cảnh báo đề xuất (người vận hành gắn vào hệ thống cảnh báo của họ): `wb_outbox_oldest_age_seconds > 60`; `wb_node_spool_oldest_age_seconds > 300`; `wb_fence_rejected_total` hoặc `wb_event_integrity_errors_total` tăng; `wb_audit_chain_breaks_total > 0`; `wb_workflow_tasks_suspended > 0` quá 30 phút; `/readyz` trượt quá 2 phút.

## 11. Evidence của một attempt

Mỗi attempt, kể cả khi thất bại hay bị huỷ, để lại:
- `transcript.ndjson` (loại `transcript`; tên do mục 03 §4 sở hữu): stream của adapter đã redact; dùng làm evidence và làm bản ghi cho contract test của mục 03. Cắt ở `limits.maxEventBytes`.
- `_daemon/execution-log.jsonl` (loại `log`): log có cấu trúc của worker cho attempt, do daemon gom và khai bằng `EVIDENCE_CREATED` trên stream daemon (04 §13).
- File do agent tạo trong thư mục output (ví dụ báo cáo của kịch bản tham chiếu).
- Payload của event kết thúc: `ResourceUsage` (mục 03), thời lượng, framework và phiên bản CLI; khi thất bại thêm mã lỗi và dữ liệu của daemon (mã thoát, tín hiệu, stderr cuối).
- Artifact của attempt bị huỷ mang `partial: true`.

## 12. Kết quả mong đợi của kịch bản tham chiếu (source §5) và nơi tìm thấy

| Kết quả | Nơi |
|---|---|
| Workflow Run ID, Task ID, Agent Execution ID, Node ID, Worker ID | envelope của mọi event; trường log |
| Thời lượng, thông tin framework, resource usage | payload event kết thúc; metric |
| Output cuối, evidence artifact | `AgentExecutionOutput.result`; `EvidenceArtifact` có hash |
| Structured log | `_daemon/execution-log.jsonl` mỗi attempt; log của control plane và daemon lọc theo `correlation_id` |
| Toàn bộ lịch sử event, workflow state cuối | event log theo stream (mục 06, 07); bảng trạng thái (mục 05) |
| Đường lỗi | hàng 3 của bảng mục 2 và luồng 3.2 |

## 13. Kịch bản tiêm lỗi (mục 10 chuyển thành test)

Mỗi kịch bản nêu điều kiện tiêm và kết quả phải thấy. Agent giả theo kịch bản và cơ chế tiêm thuộc mục 10. Danh sách điểm crash của mục 05 (C-xx) bổ sung cho danh sách này, không thay.

- FI-01 Kill -9 worker sau `EXECUTION_STARTED`, task idempotent: attempt mới với fence+1, run hoàn tất; một `EXECUTION_FAILED` `worker.crashed` (AC-11).
- FI-02 Như FI-01, task không idempotent: `WorkflowTask` Suspended; người chọn "chạy lại" thì attempt mới, có audit.
- FI-03 Daemon không spawn được worker (`worker_spawned = false`), task không idempotent: tự chạy attempt mới.
- FI-04 Cắt mạng daemon 30 s (dưới thời hạn lease): reconnect, replay từ mức ack, không event trùng trong DB, task chạy tiếp, attempt không đổi (AC-03).
- FI-05 Cắt mạng daemon quá thời hạn lease, task idempotent: giao node khác; daemon cũ quay lại thì nhận `STOP_WORKER`, event fence cũ bị từ chối và đếm.
- FI-06 Như FI-05, task không idempotent: Suspended; daemon cũ quay lại với đúng fence thì tự về Running.
- FI-07 Restart control plane khi task đang chạy: không lease nào hết hạn giả nhờ ân hạn khởi động `reconnect_backoff_max + lease` (hạn đẩy trong DB, ADR-0018); event trong spool được replay; run hoàn tất (AC-10).
- FI-08 Dừng Postgres 60 s (dài hơn lease ở cấu hình test) khi một task idempotent đang chạy, control plane không restart: `/readyz` trả 503; ingest không ack, daemon giữ spool; sweeper và timer dừng trong lúc mất DB; khi DB về, transaction ân hạn chạy trước khi các vòng chạy lại (ADR-0018 điểm 2); không lease nào hết, không fence nào tăng, không attempt mới; khôi phục không mất event.
- FI-09 SIGKILL daemon: worker tự thoát (EOF IPC; hồ sơ `container`: daemon mới dọn theo nhãn nếu không có EOF); daemon khởi động lại với `boot_id` mới, không bị vô hiệu vì "hai phiên" (ADR-0017 điểm 4), đối soát, execution bị mất xử lý như worker crash sau khi `worker.orphaned` tới (không kết luận lúc handshake).
- FI-10 Worker bỏ qua EOF (cờ test): daemon mới kill nó lúc khởi động; có audit việc kill.
- FI-11 Daemon gửi lại một lô đã ack: không trùng; gửi cùng `(stream_id, seq)` với `event_id` khác: `event.integrity`, audit (AC-09).
- FI-12 Đứt kết nối giữa chunk upload: upload lại từ chunk đầu (P0 không có offset); upload tới trước khi `EVIDENCE_CREATED` được ingest: lỗi retry được, rồi thành công; chunk hỏng: hash không khớp, upload lại; `evidence_wait` nổ: `artifact.lost` (AC-13).
- FI-13 Đầy spool hoặc đầy đĩa: capacity 0, backpressure, không mất event; kẹt quá hạn: `spool.full`.
- FI-14 Nhà cung cấp trả rate limit hoặc 5xx (giả qua proxy): `provider.unavailable`, retry theo backoff.
- FI-15 Agent giả nói sai giao thức hoặc thoát mã 1: `protocol.error`, `framework.crashed`.
- FI-16 Tool treo: `tool.timeout`, agent nhận SIGINT.
- FI-17 Quá `wallClockSeconds` với worker không tự dừng (failpoint `worker.ignore_deadline`) và node bị cắt khỏi control plane (FJ-1), nên không có lệnh huỷ nào tới: daemon kill cây tiến trình ở đồng hồ cứng `wallClockSeconds + lease + grace + kill_grace` (04 §12), `limit.wall_clock`.
- FI-18 Agent gọi tool bị deny hoặc vượt `maxPolicyDenials`: dừng, không retry, `AuditRecord` `policy.violation` (cùng bộ SEC của mục 08 §15).
- FI-19 Output không khớp schema: `agent.output_invalid`; retry theo ngân sách `agent_reasoning`, rồi Failed.
- FI-20 Huỷ: khi Queued, khi Running, khi agent bỏ qua SIGINT (worker tự leo thang SIGTERM rồi SIGKILL, `EXECUTION_CANCELLED` từ stream worker), khi worker treo (failpoint `worker.ignore_cancel`: daemon kill sandbox ở `grace + kill_grace`, `EXECUTION_CANCELLED` từ stream daemon), khi đang chờ duyệt shell, khi daemon mất kết nối, đua với hoàn tất; sau mỗi trường hợp không còn tiến trình, container, workspace hay secret của execution trên node (AC-15).
- FI-21 Sau một run thành công và một run có worker crash: mọi command, event, audit, artifact và dòng log thuộc run mang cùng `correlation_id`; chuỗi causation từ event cuối về tới `AuditRecord` của submit (AC-14).
- FI-22 Hết giờ, năm biến thể: (a) worker tự dừng ở `timeout_ms`, phát `EXECUTION_FAILED limit.wall_clock`; (b) failpoint `worker.ignore_deadline` (worker không tự dừng): timer `execution_timeout` nổ ở `timeout_ms + lease`, worker nhận `Cancel(timeout)` và phát `EXECUTION_FAILED limit.wall_clock`; (c) như (b) và agent bỏ qua SIGINT: worker tự leo thang, event kết thúc từ stream worker; (d) như (b) và failpoint `worker.ignore_cancel`: daemon kill sandbox ở `grace + kill_grace` sau lệnh huỷ, `EXECUTION_FAILED limit.wall_clock` từ stream daemon; (e) node mất kết nối sau dispatch: timer `cancel_grace` nổ, E9 `limit.wall_clock`, và daemon tự kill ở đồng hồ cứng `wallClockSeconds + lease + grace + kill_grace`. Cả năm: task Failed (T12), run Failed, không bao giờ Cancelled (mục 05 R9, E11).
- FI-23 Daemon mất kết nối 3 phút ngay sau `EXECUTION_COMPLETED`, evidence bắt buộc chưa upload: `evidence_wait` được kéo dài vì node Unreachable; khi node quay lại, upload xong, task Completed; không `artifact.lost` (ADR-0018 điểm 5). Biến thể: mất kết nối chỉ 2 chu kỳ heartbeat đúng lúc timer nổ (node chưa Unreachable): timer vẫn được kéo dài vì heartbeat cuối đã cũ.
- FI-24 Mất kết nối Postgres lâu hơn lease, control plane không restart, với: một task không idempotent đang chạy, một `DISPATCH_TASK` còn `pending`, một lệnh huỷ có timer `cancel_grace` đang chờ, một timer `execution_timeout` đang chờ, daemon vào backoff tới trần: khi DB về, ân hạn chạy trước mọi vòng (05 §8 Bổ sung 2); không task nào Suspended, không fence nào tăng, không timer nào nổ trước `now() + startup_grace`; `DISPATCH_TASK` được gửi với `deadline` mới và daemon nhận nó (không `deadline_exceeded`); huỷ kết thúc Cancelled có xác nhận, không `cancel_unconfirmed` (C-20).
- FI-25 Daemon trung thực phát lại spool lớn sau sự cố: 50 000 event (gấp nhiều lần tốc độ `node_event_rate` trong một giây) trên nhiều stream, cộng 25 stream của boot cũ chưa từng kết nối (quá quota 20 boot mỗi giờ): mọi event được nhận với `disposition = accepted`, không placeholder nào; ingest chỉ chậm lại, ack tới đều, heartbeat không trễ và không lease nào hết; 5 stream boot vượt quota nhận `Rejected (stream_quota)`, daemon giữ spool và chúng được nhận ở cửa sổ kế tiếp (ở cấu hình test, cửa sổ quota rút còn 60 s); không mất event nào (ADR-0015 điểm 9).

## Quyết định mở

1. (Đã giải quyết 2026-12-14) Denial của egress proxy đi trong `EXECUTION_PROGRESS` với `kind = policy.denied` trên stream của daemon (mục 06 §4, mục 08 §12); không thêm kiểu event, không cần khác biệt D-xx mới. Chi tiết từng denial nằm trong log của node; `AuditRecord` gộp theo execution.
