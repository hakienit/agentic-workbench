# 06. Giao thức event và command

Phiên bản: bản nháp phase 1, 2026-12-14; thuộc baseline v1.0 đã duyệt 2026-12-14. Nhãn "proposed" của ADR-0008 đến ADR-0019 và "chờ PM" của mục ĐX nhóm (i) còn sót trong mục này có trước lần duyệt nhóm (i); trạng thái hiện hành là dòng Status của ADR và `00-overview.md` §3. Thuật ngữ theo glossary của `00-overview.md`. Quyết định nền: ADR-0002 (điểm 2 accepted theo Q-11, còn lại proposed), ADR-0005 (điểm 1, 2 và việc bỏ `START_WORKER` ở điểm 4 accepted theo Q-24, còn lại proposed), ADR-0008 (stream `node`, fencing theo loại stream; proposed), ADR-0011 (`FetchSecret`; proposed), ADR-0013 (danh mục command và event thêm so với source; proposed), ADR-0015 (ràng buộc node và fence, placeholder cách ly; proposed), ADR-0018 (nối lại, ân hạn, gửi lại command; proposed), ADR-0019 (bỏ `Poll`/`Report`; proposed, ĐX-63). Đã duyệt ngày 2026-12-14 và áp dụng ở đây: D-01, D-02, D-03, D-08 (Q-24), Q-21 (artifact đi qua daemon, upload theo chunk trên kết nối mTLS sẵn có).

Mục này sở hữu: envelope `PlatformEvent`, từ vựng event, quy tắc stream và sequence, ack và replay ở mức giao thức, envelope và danh mục Command, luồng lease và fence trên dây, quản lý phiên bản, giới hạn kích thước, redaction trên đường đi, cách giao event cho UI, phác thảo service gRPC (file `.proto` trong `proto/`).

Mục này không làm: bảng lưu event và command (`07-schema-data-ownership.md`), máy trạng thái và các mã chuyển R, T, E được tham chiếu dưới đây (`05-workflow-state-machine-durable-execution.md`), retry và bảng lỗi (`09-error-handling-observability.md`), spool và IPC giữa daemon và worker (`04-daemon-worker-process.md`), PKI, enroll và secret (`08-security-sandbox.md`), route HTTP của UI (`02-component-module-boundary.md`).

Nhãn đề xuất cục bộ của mục này: **ĐX-06-n**, giữ nguyên ở đây. Trong `00-gaps.md`: ĐX-06-3 và ĐX-06-2 là khác biệt D-13; ĐX-06-4 là D-12 và ADR-0008; ĐX-06-5 là D-10; ĐX-06-8 và ĐX-06-9 là D-11; ĐX-06-11 là ADR-0008; ĐX-06-1, -6, -7 là ĐX-33; ĐX-06-10 là ĐX-22.

## 1. Ba loại message, cộng Command

Source §3 đòi tách domain event khỏi telemetry và message nội bộ của transport.

| Loại | Là gì | Ví dụ | Lưu ở đâu | Bảo đảm |
|---|---|---|---|---|
| Domain event (`PlatformEvent`) | Sự việc đã xảy ra mà 05 dùng để chuyển trạng thái, hoặc thuộc chuỗi bằng chứng của source §5 | `EXECUTION_STARTED`, `AGENT_TOOL_CALL`, `EVIDENCE_CREATED` | `platform_event`, bất biến (07) | At-least-once, dedupe `(streamId, sequence)`, replay |
| Telemetry | Thông tin vận hành để quan sát | Dòng log có cấu trúc, metric, text từng phần của CLI (`--include-partial-messages`), stderr của agent, heartbeat (D-03) | Log sink (09); heartbeat mới nhất trên hàng `execution_node` | Best effort, không replay |
| Transport message | Message chỉ có nghĩa trong một phiên kết nối | `Hello`, `Welcome`, `EventAck`, `CommandReceipt`, `StreamRewind`, `Fenced`, `Rejected`, `Heartbeat`, chunk upload | Không lưu; chỉ hiệu ứng được lưu (ví dụ `command.delivered_at`) | Theo phiên |
| Command | Yêu cầu từ control plane xuống node | `DISPATCH_TASK` | Outbox `command` (07) | At-least-once, daemon khử trùng theo `commandId` |

Luật chọn (ĐX-06-1): một thứ là domain event khi nó thoả ít nhất một điều kiện:
- (a) gây ra một chuyển trạng thái ở 05;
- (b) thuộc chuỗi bằng chứng: tool call, delegate, evidence, approval, usage;
- (c) đổi vòng đời của node hoặc worker.

Còn lại là telemetry. `EXECUTION_PROGRESS` là event nhưng worker gộp lại, tối đa 1 event mỗi giây mỗi execution.

## 2. Envelope `PlatformEvent`

Tên trường giữ đúng source §3. Trường thêm theo D-02, đánh dấu như vậy.

| Trường | Kiểu | Bắt buộc | Ai đặt | Ghi chú |
|---|---|---|---|---|
| `eventId` | UUIDv7 | có | bên ghi stream | Duy nhất toàn hệ thống |
| `eventType` | enum (mục 4) | có | bên ghi | |
| `schemaVersion` | số nguyên ≥ 1 | có | bên ghi | Theo từng `eventType` (mục 9) |
| `organizationId` | UUID | có | bên ghi | Khoá tenancy |
| `workspaceId` | UUID | xem mục 2.1 | bên ghi | D-02 |
| `projectId` | UUID | xem mục 2.1 | bên ghi | |
| `workflowRunId` | UUID | xem mục 2.1 | bên ghi | |
| `taskId` | UUID | xem mục 2.1 | bên ghi | Id của `WorkflowTask`; tuỳ chọn với event của node (D-02) |
| `executionId` | UUID | xem mục 2.1 | bên ghi | Id của `AgentExecution`; tuỳ chọn với event của node (D-02) |
| `nodeId` | UUID | tuỳ chọn | bên ghi | Bắt buộc trên stream daemon và node |
| `workerId` | UUID | tuỳ chọn | bên ghi | Id của `WorkerInstance`; bắt buộc trên stream worker |
| `streamId` | UUID | có | bên ghi | D-02; mục 3 |
| `sequence` | số nguyên ≥ 1 | có | bên ghi | Liên tục trong stream (D-01) |
| `fence` | số nguyên | khi event gắn với execution | bên ghi | D-02; event của node không mang (ADR-0005 điểm 6) |
| `occurredAt` | RFC 3339, UTC | có | bên ghi, theo đồng hồ của nó | Không dùng để sắp thứ tự |
| `recordedAt` | RFC 3339, UTC | có khi lưu | control plane lúc insert | D-02; giá trị producer gửi bị bỏ qua; đo trễ ingest |
| `source` | `{type: platform \| daemon \| worker \| agent, id}` | có | bên ghi | `agent`: event ánh xạ từ tiến trình agent, `id` = executionId (của subagent nếu là subagent); vẫn đi trên stream worker |
| `correlationId` | UUID | có | bên ghi | = `workflowRunId` (G-18; 09 chốt); với event chỉ của node = `nodeId` (ĐX-06-2) |
| `causationId` | UUID | tuỳ chọn | bên ghi | `commandId` hoặc `eventId` gây ra event này |
| `payload` | message theo `eventType` | có | bên ghi | Đã redact (mục 11) |

### 2.1 Trường tuỳ chọn theo loại stream (ĐX-06-3; khác biệt D-13, PM duyệt 2026-12-14 qua ĐX-57)

G-24 và D-02 mới cho `taskId`, `executionId` tuỳ chọn với event của node. Nhưng event của node cũng không có `workflowRunId` và `projectId`. Node thuộc một organization và có thể phục vụ nhiều workspace (07). Vì vậy đề xuất mở rộng D-02 như sau:

| Stream | org | workspace | project | run | task | execution | node | worker | fence |
|---|---|---|---|---|---|---|---|---|---|
| worker | có | có | có | có | có | có | có | có | có |
| daemon, event về một execution | có | có | có | có | có | có | có | có nếu có worker | có |
| daemon, event chỉ của node | có | không | không | không | không | không | có | không | không |
| run | có | có | có | có | khi liên quan | khi liên quan | khi liên quan | không | khi có execution |
| node | có | không | không | không | không | không | có | không | không |

Daemon biết organization, workspace, project, run và task của một execution từ `DISPATCH_TASK`, nên tự điền. Worker nhận cùng các id đó qua `IpcStart` (04 §4.2). Ba id organization, workspace, project là trường thêm của WB-010 (10-T-4, 2026-12-24, chưa xây): trước đó không message nào mang chúng.

Trong P0 mọi loại event mà mục 4 cho đi trên stream daemon đều có fence, nên event của daemon luôn theo hàng "daemon, event về một execution". Event chỉ của node (`NODE_REGISTERED`, `NODE_UNAVAILABLE`, `NODE_AVAILABLE`) chỉ đi trên stream node. Hàng "daemon, event chỉ của node" là hình dạng của placeholder `quarantined` (mục 5): id mà node khai đã trượt kiểm tra, nên placeholder chỉ mang `organizationId` và `nodeId`; ingest ghi nó thẳng thành hàng `platform_event`, không qua hàm dựng event của domain (WB-001 W2, D1).

Ngoài bảng trên, hàm dựng event của domain (`PlatformEvent::new`, C3) kiểm mọi luật thuần của một event: `sequence` và `schemaVersion` từ 1; `correlationId` theo mục 2; `source.type` theo bên ghi của loại stream (mục 3); fence trên stream run kéo theo `executionId`; tiền tố `_daemon/` của `EVIDENCE_CREATED`; trường chỉ của daemon (mục 4). Hàm dựng cũng kiểm thêm (WB-001 §10, D20 và D25):
- `logicalPath` là đường dẫn tương đối:
  - dài 1 đến 1024 byte; mỗi đoạn 1 đến 255 byte;
  - không đoạn rỗng, `.` hay `..`;
  - không backslash, không ký tự điều khiển.

  Luật tiền tố so đoạn đầu với `_daemon`.
- `sha256` của `EVIDENCE_CREATED` và `commandSha256` của `APPROVAL_REQUIRED` là 64 ký tự hex thường. `mediaType` không có ký tự điều khiển.
- Mọi bộ đếm vào cột Postgres không vượt kiểu của cột:
  - `sequence`, `fence`, `finalWorkerSeq`, `fromSeq`, `toSeq`, `sizeBytes` tối đa `i64::MAX`;
  - `attempt` tối đa `i32::MAX`.
- `fence` từ 1 trên stream worker và daemon. Trên stream run, fence 0 hợp lệ: execution ở Created hay Queued chưa được giao lần nào (E2).

`recordedAt` mà node gửi bị bỏ khi chuyển từ proto (D26). Luật cần DB hoặc phiên (bước 0 đến 6 của mục 5) thuộc ingest (WB-001 W2, D2).

## 3. Stream và sequence (D-01, ADR-0005 điểm 1 và 2)

| Loại stream | `streamId` | Bên ghi duy nhất | Sống bao lâu | Bộ đếm seq nằm ở |
|---|---|---|---|---|
| `worker` | `workerId` (daemon sinh, UUIDv7) | worker | một attempt | bộ nhớ worker; stream kết thúc cùng worker |
| `daemon` | `bootId` (daemon sinh mỗi lần khởi động) | daemon | từ lúc khởi động tới lúc dừng; qua mọi lần mất kết nối | spool của daemon (04) |
| `run` | `workflowRunId` | control plane | cả run | `event_stream.last_seq`, cùng transaction với chuyển trạng thái (07) |
| `node` (ĐX-06-4) | `nodeId` | control plane | cả đời node | `event_stream.last_seq` |

Stream loại `node` là phần thêm vào ba loại của ADR-0005 điểm 1 (ADR-0008, khác biệt D-12; proposed). Lý do: `NODE_REGISTERED`, `NODE_UNAVAILABLE` do control plane quyết (enroll, lỡ heartbeat), không do daemon. Chúng không thuộc run nào. Không thể ghi chúng lên stream của daemon, vì stream đó có đúng một bên ghi là daemon.

Luật:
- Seq bắt đầu từ 1, tăng 1, không khoảng trống. Bên ghi không bao giờ dùng lại seq.
- Mọi `streamId` là UUID nên khoá `(streamId, sequence)` không trùng giữa các loại. Loại stream lưu ở `event_stream.kind` (07).
- Subagent không có stream riêng; event của nó đi trên stream worker của parent (ADR-0005 điểm 1).
- Daemon khởi động lại thì có stream mới. Spool cũ vẫn được giao tiếp tục (stream boot cũ, các stream worker cũ) vì spool sống qua restart (01, 04).

## 4. Từ vựng event

28 loại: 21 loại của source §3 và 7 loại thêm (khác biệt D-10, ADR-0013; PM duyệt 2026-12-14 qua ĐX-57; đánh dấu ★). Cột "05" là chuyển trạng thái mà event kích hoạt hoặc ghi lại.

| Event | Stream | Fence | Payload chính | 05 |
|---|---|---|---|---|
| `NODE_REGISTERED` | node | không | `kind` (`personal`, `shared`), chủ node, số serial chứng chỉ | |
| `NODE_HEARTBEAT` | (không lưu, D-03) | không | Gửi như transport message `Heartbeat`: capacity đã dùng, danh sách (executionId, fence, workerId) | Gia hạn lease (05 mục 8) |
| `NODE_UNAVAILABLE` | node | không | `reason`: `missed_heartbeats`, `disabled` (P0 không có thu hồi chứng chỉ riêng; vô hiệu node là cơ chế duy nhất, mục 08 §10) | Không đổi task trực tiếp |
| `TASK_CREATED` | run | không | `taskKey`, `dependsOn` | T1 |
| `TASK_DISPATCHED` | run | có | `nodeId`, `attempt`, `commandId`, `leaseExpiresAt` | E3 (ghi lại) |
| `TASK_ACCEPTED` | daemon | có | `commandId` | Gia hạn lease |
| `TASK_REJECTED` | daemon | có | `commandId`, `reason`: từ vựng đóng `capacity`, `deadline_exceeded`, `snapshot_invalid` (hash của snapshot không khớp nội dung), `isolation_unavailable`, `adapter_unavailable` (không có adapter `Healthy` hoặc `Degraded` cho `frameworkId`, hoặc chế độ credential không được phép trên node), `consent_missing`, `policy_unsatisfiable` (điều kiện khác của snapshot mà node không đáp ứng). Thứ tự kiểm: 04 §8.2 | E5(a); T9(c) nếu task đã Suspended (ADR-0018) |
| `EXECUTION_STARTED` | worker | có | `frameworkId`, phiên bản adapter, `credentialMode` | E4 |
| `EXECUTION_PROGRESS` | worker; daemon chỉ với `kind = policy.denied` | có | `kind`, từ vựng đóng: `turn` (hết một lượt; bộ đếm token và tool tới lúc này), `usage` (usage tạm, tối đa một lần mỗi 10 s), `policy.denied` (daemon: egress proxy từ chối; `host`, `port`, số denial gộp từ event trước; tối đa một event mỗi 10 s mỗi execution). Không `kind` nào mang trạng thái của framework (03 §5) | Vượt `maxPolicyDenials`: 08, 09 |
| `EXECUTION_WAITING` | worker | có | `reason = approval`, `approvalRequestId` | E6, T4 |
| `EXECUTION_COMPLETED` | worker | có | `output` (giới hạn mục 10), `usage` | E8, T11 |
| `EXECUTION_FAILED` | worker hoặc daemon | có | `error {code, message}`; bản của daemon thêm `workerSpawned`, `finalWorkerSeq`, `exitCode`, `signal`, và `reason = rejected` khi phát sau `Rejected` (mục 5) | E9 hoặc E10; T6, T8, T12 |
| `EXECUTION_CANCELLED` | worker, daemon, hoặc run | có | `confirmed` (bool): `true` khi node xác nhận execution đã dừng, gồm cả trường hợp daemon phải kill cưỡng bức (bản của daemon, thêm `finalWorkerSeq`); `false` chỉ ở bản trên stream run khi timer `cancel_grace` nổ mà node chưa xác nhận (cờ `cancel_unconfirmed`, 05 §5). Kill cưỡng bức nhận ra qua `source.type = daemon`, không có trường riêng | E11, T13 |
| `AGENT_STARTED` | worker | có | Phiên bản CLI, model, mảng `capabilities` (03) | |
| `AGENT_TOOL_CALL` | worker | có | Phát đúng một lần cho mỗi tool call, khi đã biết kết quả (03 §6; lời gọi delegate đã bắt đầu được ghi bằng `AGENT_DELEGATED` thay cho event này). Tên tool, trích tham số và kết quả (đã redact, cắt ngắn), quyết định policy (`allowed`, `denied`), `outcome` (`completed`, `error`, `interrupted`: agent dừng khi tool chưa có kết quả, phát lúc kết thúc), thời lượng | Vi phạm policy: 08, 09 |
| `AGENT_DELEGATED` | worker | có | `childExecutionId` (worker sinh), `parentExecutionId`, mục đích; tuỳ chọn `subagentName`, `delegationRef` (R2, PM duyệt 2026-12-15; luật dưới bảng) | Tạo subagent execution (05 mục 4) |
| `AGENT_COMPLETED` | worker | có | `executionId` của agent (parent hoặc con), `status`, `usage` | Đóng subagent execution |
| `EVIDENCE_CREATED` | worker; daemon chỉ cho artifact do daemon tạo | có | `logicalPath`, `sha256`, `sizeBytes`, `mediaType`. Bản của daemon (log của attempt, `_daemon/execution-log.jsonl`, 04 §13) mang `workerId` của worker đã gắn với node và cùng cặp, và `logicalPath` luôn có tiền tố `_daemon/`; trên stream worker, `logicalPath` có tiền tố đó là vi phạm giao thức | Tạo `evidence_artifact` ở `pending` (07); guard của T11 |
| `APPROVAL_REQUIRED` | worker | có | `approvalRequestId` (worker sinh), `kind = shell_command`, bản xem trước lệnh (đã redact), `cwd`, `commandSha256` (SHA-256 của argv và `cwd` chưa redact; adapter chỉ chạy lệnh có đúng hash này khi nhận grant, 05 §7) | T4 |
| `APPROVAL_GRANTED` | run | có (fence của approval) | `approvalId`, người duyệt | T5, E7 |
| `APPROVAL_REJECTED` | run | có | `approvalId`, `reason` (`rejected`, `expired`, `cancelled`), người duyệt nếu có | T5, E7 |
| ★ `WORKFLOW_RUN_STATE_CHANGED` | run | không | `from`, `to`, `subState`, `reason`, tác nhân, `cancelRequested` | R1 đến R10 |
| ★ `WORKFLOW_TASK_STATE_CHANGED` | run | khi có execution | `taskId`, `from`, `to`, `executionId`, `attempt`, `reason`, tác nhân | T1 đến T13 |
| ★ `EXECUTION_LEASE_EXPIRED` | run | có | `nodeId`, `decision` (`requeue`, `suspend`, `never_sent`, `fail`: task idempotent hết ngân sách infrastructure, WB-001 W2 D13, hoặc task ghi `lease.expired` trong `non_retryable_errors`, WB-001 §10 D37, PM duyệt P-2 (a)) | E5(b), E10(b), T8; E9 và T12 với `fail` |
| ★ `WORKER_STARTED` | daemon | có | `workerId`, hồ sơ cô lập thực tế, `pid`, `ignoredEntries` (tuỳ chọn, dưới bảng) | Tạo `worker_instance` |
| ★ `WORKER_EXITED` | daemon | có | `workerId`, `exitCode`, `signal`, thời lượng, resource usage đo bởi daemon, `finalWorkerSeq` | Đóng `worker_instance`; neo thứ tự (05 mục 4.1) |
| ★ `NODE_AVAILABLE` | node | không | Node quay lại sau `NODE_UNAVAILABLE` | |
| ★ `EVENTS_DISCARDED` | daemon | có | `streamId`, `fromSeq`, `toSeq`, `reason` (`fenced`, `rejected`, `damaged`) | Ghi lại (ADR-0008 điểm 2, ADR-0015); `damaged`: dưới bảng |

Hai trường tuỳ chọn của `AGENT_DELEGATED` (R2; PM duyệt 2026-12-15, câu trả lời "Duyệt R2: thêm subagentName và delegationRef"; thay đổi cộng thêm của C1 và C3 sau G1, `docs/p0/contracts/change-procedure.md`):
- `subagentName`: tên subagent mà framework báo (Claude Code: `system/task_started.subagent_type`, 03 §7).
- `delegationRef`: định danh của lời gọi delegate trong framework (Claude Code: `id` của `tool_use` tên `Agent`, 03 §7).
- Proto: `optional string` (proto3, có presence như các trường tuỳ chọn khác của payload), số trường mới nối tiếp sau số lớn nhất đang dùng trong `AgentDelegatedPayload` (hiện là 3, nên `subagent_name = 4`, `delegation_ref = 5`), không dùng lại số nào. Tên JSON lowerCamelCase theo `pbjson`: `subagentName`, `delegationRef`.
- Domain (C3, `PlatformEvent::new`): mỗi trường tuỳ chọn, vắng khi không biết; khi có, phải là chuỗi khác rỗng, tối đa 256 byte UTF-8, không chứa ký tự điều khiển (Unicode `Cc`). Sai thì hàm dựng từ chối; control plane coi là sai schema ở bước ingest 3 (mục 5).
- Không tăng `schemaVersion` (mục 9). Event đã lưu không có hai trường này vẫn hợp lệ và không bị viết lại.

Bổ sung 2026-12-26 (WB-012 và ADR-0032; thay đổi cộng thêm của C1 và C3, mục 9 của `docs/p0/contracts/change-procedure.md`). Hợp đồng và phần chuyển đổi đã dựng; bên gửi chưa dựng:
- `ignoredEntries` của `WORKER_STARTED`: số mục mà bản sao bỏ ra vì git bỏ qua (một thư mục tính là một). Chỉ là số, không bao giờ có tên hay đường dẫn. Vắng nghĩa là "không báo", không phải 0. Hợp đồng có trường trước; daemon điền ở WB-012 phần E.
- `damaged` của `EVENTS_DISCARDED`: phần cuối của stream worker hỏng trong spool và không gửi được. Luật đóng stream ở ADR-0032. Hợp đồng có giá trị trước; daemon gửi và control plane xử lý ở WB-011 phần C.

Lý do của 7 loại thêm. 21 loại gốc không diễn đạt được những sự việc sau:
- Chuyển trạng thái do control plane quyết. Thiếu chúng thì "toàn bộ lịch sử event" và "workflow state cuối" của source §5 không dựng lại được từ log.
- Vòng đời tiến trình worker, cần cho AC-05 và cột Worker ID.
- Node quay lại.
- Số event bị bỏ do fencing.

`WORKER_EXITED` và `EXECUTION_FAILED` của daemon nói về hai đối tượng khác nhau: tiến trình worker và attempt. Daemon chỉ ghi `EXECUTION_FAILED` khi stream worker, tính tới `finalWorkerSeq`, chưa có event kết thúc execution. `EXECUTION_FAILED` đó có `causationId` = `eventId` của `WORKER_EXITED`.

## 5. Ingest: luật ở control plane

Áp cho từng event trong `EventBatch`, theo thứ tự trong batch, cho từng stream riêng. Node chỉ ghi stream daemon và stream worker; stream run và node do control plane ghi, không qua ingest. Luật ràng buộc node và fence: ADR-0015 (proposed, duyệt cùng ĐX-18).
0. **Chủ của stream.** `event_stream.node_id` phải bằng node của chứng chỉ phiên. Stream chưa có hàng thì được tạo và gắn với node này: stream daemon khi `streamId` là `bootId` của phiên, hoặc là một stream loại daemon mà `Hello.spoolStreams` của phiên khai (stream của boot cũ chưa từng kết nối, ADR-0015 điểm 11; tính vào quota boot của mục 5.1, quá quota thì `Rejected (stream_quota)` và daemon gửi lại ở phiên sau); stream worker khi event đầu tiên của nó qua bước 4 và 4a, hoặc sớm hơn khi một message trên stream daemon của node này nêu `workerId` đó lần đầu (bước 4a; hàng stream worker được tạo cùng `worker_instance`, gắn node, nên node khác không chiếm trước được). Sai chủ: trả `Rejected {streamId, seq, reason = stream_owner}` cho node gửi, ghi audit gộp, metric; không khoá, không lưu, không đóng, không đổi `last_seq` của stream đó. Bước này đứng trước bước 1 để một node không chiếm được seq hay đóng được stream của node khác.
1. **Thứ tự.** Khoá hàng `event_stream`. Nếu `sequence <= last_seq`: trùng, bỏ qua, vẫn ack; nếu `eventId` khác `eventId` đã lưu thì là lỗi toàn vẹn, ghi log và `AuditRecord` (ADR-0005 điểm 2). Với placeholder cách ly, `eventId` đem so là giá trị node đã gửi, giữ trong payload của placeholder. Nếu `sequence > last_seq + 1`: không áp, gửi `StreamRewind {streamId, fromSeq = last_seq + 1}`; control plane không đệm event lệch thứ tự (ĐX-06-6). Nếu `sequence == last_seq + 1`: kiểm tiếp.
2. **Phiên.** Stream daemon phải có `nodeId` trong envelope bằng node của phiên; `workerId` của envelope, nếu có, theo bước 4a. Stream worker: `workerId` đã gắn với node này, hoặc đang được gắn ở bước 0 (ADR-0015 điểm 2).
3. **Schema và quota của attempt.** `eventType` và `schemaVersion` nằm trong phiên bản đã thoả thuận lúc handshake; payload hợp lệ; kích thước trong giới hạn; event không làm vượt quota byte hay số event của attempt (mục 5.1). Phiên bản thoả thuận đúng thì sai schema là lỗi phần mềm, không phải tình huống thường. Quota theo node không phải một bước ingest: nó chỉ làm chậm việc xử lý (mục 5.1), không bao giờ cách ly.
4. **Node và fence.** Với event gắn execution: cặp (execution gốc, `fence`) phải là một `DISPATCH_TASK` đã gửi cho node này. Fence bằng fence hiện tại của execution là hiện tại; nhỏ hơn là cũ; cặp không thuộc node này là lạ; lớn hơn fence hiện tại là vi phạm giao thức. Event của subagent dùng fence của stream worker, so với execution gốc; con phải được khai báo bằng `AGENT_DELEGATED` trên cùng stream (ADR-0015 điểm 3). Bước này đọc fence không khoá để chọn đường; event có thể gây chuyển trạng thái được kiểm lại dưới khoá ở bước 6.
4a. **Id tham chiếu** (ADR-0015 điểm 8). Mọi object id khác trong envelope hay payload phải gắn với node này và cùng cặp với envelope:
   - `workerId` (envelope trên stream daemon, `WORKER_STARTED`, `WORKER_EXITED`, `EVIDENCE_CREATED` của daemon) và `streamId` của `EVENTS_DISCARDED`: id đã biết phải là `worker_instance` (stream worker) của node này, cùng cặp. Id chưa biết, khi cặp của message đã qua bước 4, được gắn với (node, cặp) ngay lúc đó: tạo `worker_instance` và hàng stream worker. Lý do: giữa các stream không có thứ tự, nên `WORKER_EXITED` hay `worker.orphaned` trên stream của boot sau có thể tới trước `WORKER_STARTED`. Cặp đã có `workerId` khác thì là vi phạm giao thức.
   - `commandId` của `TASK_ACCEPTED`, `TASK_REJECTED`: `DISPATCH_TASK` có `node_id` là node này, cùng cặp.
   - `AGENT_DELEGATED`: hàng con được chèn bằng INSERT thường, `childExecutionId` đã tồn tại là vi phạm giao thức; `parentExecutionId` là execution gốc của stream hoặc một con đã khai trên cùng stream. Event mang `executionId` của con (gồm `AGENT_COMPLETED`) chỉ được nhận cho con đã khai trên cùng stream.
   - Một `workerId` mỗi cặp: `WORKER_STARTED` hay event đầu của một stream worker thứ hai cho cùng cặp là vi phạm giao thức. `workerId` mới trùng một `stream_id` hay `worker_instance.id` đã có là vi phạm giao thức.
   - `logicalPath` của `EVIDENCE_CREATED` theo luật tiền tố `_daemon/` (mục 4).
5. **Toàn vẹn.** `organizationId`, `workspaceId`, `projectId`, `workflowRunId`, `taskId` và `correlationId` phải khớp giá trị control plane suy từ DB (ADR-0015 điểm 4).
6. **Kết cục** theo bảng dưới, rồi redaction lần hai (mục 11). Với event đạt hết và có thể gây chuyển trạng thái: khoá `workflow_run`, `workflow_task`, `agent_execution` theo thứ tự của 05 §10, kiểm lại fence dưới khoá, áp chuyển trạng thái theo 05; rồi insert với `recordedAt = now()` và `disposition` xác định sau khi áp (kiểm lại thấy fence đã tăng thì `fenced`, không áp). Mọi việc trong cùng transaction; sau commit đưa `last_seq` vào `EventAck` kế tiếp.

| Kết quả kiểm | Stream daemon | Stream worker |
|---|---|---|
| Sai chủ stream (bước 0) | `Rejected (stream_owner)` cho node gửi; stream không đổi | như cột bên |
| Stream boot cũ vượt quota boot (bước 0, mục 5.1) | `Rejected (stream_quota)` kèm `retryAfterMs`; không hàng nào được tạo; daemon giữ spool của stream đó và gửi lại sau `retryAfterMs`, trong cùng phiên hoặc phiên sau | không áp dụng |
| Trùng (bước 1) | bỏ qua, ack | bỏ qua, ack |
| Đạt hết, fence hiện tại hoặc event không gắn execution | lưu `accepted`, áp chuyển trạng thái | lưu `accepted`, áp |
| Fence cũ (bước 4) | lưu `fenced`, không áp; metric `wb_fence_rejected_total` (ADR-0008) | không lưu; `Fenced {executionId, currentFence, streamId}`; daemon kill worker cũ, bỏ spool của stream, ghi `EVENTS_DISCARDED` (`reason = fenced`) |
| Lạ, vi phạm giao thức, sai toàn vẹn, sai schema (bước 2 đến 5, gồm 4a); vượt quota của attempt (bước 3, chỉ stream worker) | lưu placeholder `quarantined` giữ seq: `event_id` mới do control plane sinh, payload chỉ còn `{reason, claimedEventId, eventType, bytes, sha256}`; ack như thường; `AuditRecord` gộp theo node (`event.quarantined`, `event.integrity`) | không lưu; `Rejected {streamId, seq, reason}`; daemon kill worker nếu còn sống, bỏ spool của stream, ghi `EVENTS_DISCARDED` (`reason = rejected`) rồi `EXECUTION_FAILED` (`reason = rejected`); control plane đóng stream (`closed_at`), coi stream đã ingest tới seq cuối được nhận (luật `finalWorkerSeq`, 05 §4.1), và kết thúc execution theo đoạn dưới |

Lý do của placeholder: stream daemon sống lâu và chứa event của nhiều execution. Bỏ một event ở đây tạo khoảng trống, và `StreamRewind` sẽ gửi lại đúng event đó mãi, làm kẹt mọi execution của node. Bỏ phần đuôi của một stream worker không để lại khoảng trống cần lấp, vì stream đó không bao giờ được ghi tiếp. Ví dụ event cũ hợp lệ: `WORKER_EXITED` và `EVENTS_DISCARDED` mang fence cũ sau `STOP_WORKER` (04).

**Kết cục cho execution khi stream worker bị `Rejected`** (ADR-0015 điểm 10). Chỉ áp cho stream worker của chính node gửi, sau bước 0; không bao giờ áp cho `Rejected (stream_owner)` hay `Fenced`, nên node khác không fail được execution của node này. Nếu cặp của stream đã giao cho node này và mang fence hiện tại, trong cùng transaction đóng stream control plane áp E9 với mã không retry rồi T12 (05): `limit.output` khi lý do là quota của attempt, `policy.violation` (`reason = event_rejected`) với lý do khác. Execution đã ở trạng thái cuối thì không đổi (luật nền 5 của 05). Daemon luôn phát `EXECUTION_FAILED` (`reason = rejected`, cùng mã) trên stream daemon sau `Rejected`, kể cả khi phần đuôi bị bỏ có event kết thúc; event đó chỉ ghi lại lịch sử khi control plane đã áp E9.

Cùng luật ràng buộc áp cho message không phải event:
- Cặp trong `Heartbeat` chỉ gia hạn lease khi qua bước 4 với fence hiện tại; cặp cũ nhận `STOP_WORKER`; cặp lạ bị bỏ qua và ghi audit gộp.
- `CommandReceipt` cho command có `node_id` khác node của phiên bị bỏ qua (không đổi `delivered_at`), ghi audit gộp (ADR-0015 điểm 8).
- `Hello`: `bootId` trùng một `worker_instance`, hoặc trùng một hàng `event_stream` không phải stream daemon của chính node này, làm `Hello` bị từ chối (`protocol_violation`, audit). `bootId` trùng stream daemon của chính node là phiên nối lại bình thường.
- `UploadArtifact` và `FetchSecret`: mục 13.

### 5.1 Quota phía control plane

Giới hạn ở daemon (04 §4.3) chỉ đúng với daemon trung thực. Control plane đếm lại, không tin node. Luật chung (ADR-0015 điểm 9): quota theo node là điều khiển luồng, không bao giờ xoá hay cách ly dữ liệu; cách ly chỉ dành cho nội dung không hợp lệ, gồm quota của attempt.
- **Mỗi attempt (nội dung).** Tổng byte và số event của stream worker (không tính stream daemon, để event kết thúc của daemon luôn vào được) không vượt `limits.maxEventBytes` và `limits.maxEvents` của snapshot (08 §3). Vượt: event đó bị từ chối theo bảng trên (`Rejected`, reason `quota`), execution kết thúc E9 `limit.output` rồi T12. Bổ sung 2026-12-24 (WB-010 phần B; ingest làm ở M4): `EXECUTION_STARTED`, `EVIDENCE_CREATED` và event kết thúc không tính vào hai giới hạn này mà có trần riêng, cùng con số với daemon (04 §4.3).
- **Tốc độ event của node (điều khiển luồng).** Control plane xử lý tối đa `node_event_rate` event mỗi giây của một node (đề xuất 2 000). Vượt thì chỉ chậm lại: event chờ trong hàng đợi của phiên, ack tới muộn; không event nào bị cách ly hay từ chối, không seq nào bị tiêu. Daemon giữ tối đa `maxInFlightEvents` event đã gửi mà chưa ack trên mỗi phiên (gửi trong `Welcome`, đề xuất 5 000), nên hàng đợi có trần. `Heartbeat` được xử lý ngay khi đọc, không xếp sau event, nên lease không trễ vì hàng đợi. Node gửi quá cửa sổ: control plane đóng phiên với `RESOURCE_EXHAUSTED`, audit `node.flow_violation`, không lưu gì của phần vượt (phần đó vẫn nằm trong spool của daemon); daemon trung thực không bao giờ chạm luật này.
- **Stream boot mới.** Tối đa 20 hàng stream daemon mới mỗi node mỗi giờ (đề xuất), gồm `bootId` của phiên và stream của boot cũ khai trong `Hello.spoolStreams` (bước 0). Quota chỉ áp ở batch, không từ chối `Hello` (PM, 2026-12-24). Stream vượt quota, của boot này hay boot cũ: `Rejected (stream_quota)` kèm `retryAfterMs`; không hàng nào được tạo, daemon giữ spool của stream đó và gửi lại sau thời gian chờ.
- **Trần placeholder.** Tối đa 1 000 placeholder `quarantined` mỗi node mỗi giờ (đề xuất). Vượt: đóng phiên, từ chối `Hello` của node tới hết cửa sổ một giờ khi node không có phiên mở, audit `node.quarantine_flood`, metric. Event đã thành placeholder đều đã được ack, nên lần nối lại sau không gửi lại chúng; node tự hết bị chặn khi cửa sổ trôi qua.
- `UploadArtifact`: tối đa 4 upload đồng thời mỗi node; tổng byte trong `.incoming/` của một node tối đa 2 GiB (07 §8). Vượt: `RESOURCE_EXHAUSTED`, daemon retry theo backoff.
- Từ chối lặp lại được gộp thành một `AuditRecord` mỗi node mỗi phút.

Bổ sung 2026-12-23 (WB-008 phần D, chi tiết ở `docs/specs/WB-008-tasks.md` 2.18):
- Một `EventBatch` chỉ chứa event của một stream, seq liên tiếp; sai thì `protocol_violation`. Mỗi batch nhận đúng một trả lời (`EventAck`, `StreamRewind` hoặc `Rejected`).
- Hàng stream daemon được tạo ở batch đầu tiên của stream, không phải lúc `Hello`, nên boot không có event không tính vào quota boot.
- PM duyệt 2026-12-24 (đổi ADR-0015 điểm 9): quota stream boot không bao giờ từ chối `Hello`, vì `Hello` không tạo hàng nào. Nó chỉ áp ở batch, bằng `Rejected (stream_quota)`. Chỉ trần placeholder từ chối `Hello`, và chỉ khi node không có phiên mở. Lý do: kẻ giữ bản sao chứng chỉ có thể làm đầy 20 stream rồi rời đi, mỗi giờ quay lại vài giây để làm đầy lại, và gia hạn trong khi daemon thật bị từ chối.
- `bootId` bằng `last_boot_id` của node khác cũng làm `Hello` bị từ chối.
- Không quota nào từ chối `Hello` khi node đang có phiên mở (đã bị đánh dấu thay thế hay chưa, bất kể `bootId`): `Hello` đó được nhận và đánh dấu hoặc kết thúc phiên kia như ADR-0027, không tạo hàng nào; quota vẫn áp ở từng batch. Lý do: nếu không, bản sao chứng chỉ làm đầy quota rồi giữ kết nối, và daemon thật bị từ chối trước khi bản sao bị phát hiện (thu hẹp ADR-0015 điểm 9).
- Batch vượt trần placeholder được lưu tới trần và ack phần đó. Sau một batch mà một giờ qua có từ 1 000 placeholder trở lên (kể cả khi batch vừa đủ), ghi `node.quarantine_flood` và phiên đóng. Khi không có phiên mở, `Hello` bị từ chối tới khi một giờ qua có dưới 1 000.
- Batch không lưu event mới nào: tối đa 1 200 mỗi phút mỗi node, chung cho mọi phiên của node; vượt thì phiên gửi nó đóng với `unavailable` (phiên đã bị đánh dấu thay thế không bao giờ đóng vì luật này).
- `stream_id` không phải UUID hoặc seq trên `i64::MAX` là `protocol_violation`. `bytes` và `sha256` của placeholder tính trên event đã mã hoá lại. Mọi nơi đọc event để hiển thị hay xử lý phải lọc theo `disposition`.
- `Hello` bị từ chối vì quota không mang `retryAfterMs` (status gRPC chỉ có lý do cố định); daemon chờ hết trần backoff. `Welcome.acks` để trống.

## 6. Ack, spool, handshake và replay

- Control plane gửi `EventAck {streamId, ackedSeq}` sau commit. Ack được gộp: tối đa 200 ms một lần hoặc mỗi batch (đề xuất). `ackedSeq` là seq liên tục cao nhất đã lưu.
- Daemon ghi mọi event (của nó và của worker) vào spool trước khi gửi, và chỉ xoá phần đã ack. Hình dạng spool và fsync: 04.
- Worker giao event cho daemon qua IPC (04). Event chưa tới daemon thì mất khi worker crash (ADR-0005 điểm 3).

```mermaid
sequenceDiagram
  participant D as Daemon
  participant CP as Control plane
  D->>CP: Connect (mTLS), Hello {bootId, phiên bản giao thức, capability, capacity, running[(executionId, fence, workerId)], spoolStreams[(streamId, kind, lastSeq)]}
  CP->>CP: kiểm node chưa bị vô hiệu, bootId mới hoặc là stream daemon của chính node, trần placeholder (mục 5.1), thoả thuận phiên bản, so running với DB (05 mục 8): fence cũ thì dừng, fence hiện tại thì gia hạn (T9(a) nếu Suspended), execution DB có mà Hello thiếu thì chờ đối soát
  CP->>D: Welcome {sessionId, phiên bản được nhận, acks[(streamId, ackedSeq)], heartbeatIntervalMs, leaseMs, serverTime, reconnectBackoffMaxMs, eventAckTimeoutMs, maxInFlightEvents}
  CP->>D: Command STOP_WORKER cho worker có fence cũ (nếu có)
  D->>CP: EventBatch từ ackedSeq+1 của từng stream, theo thứ tự trong spool
  CP->>D: Command pending, DISPATCH_TASK sent chưa có biên nhận (fence hiện tại), command khác sent chưa có biên nhận còn hạn, theo thứ tự tạo
  loop mỗi 15 s
    D->>CP: Heartbeat {capacity, running[(executionId, fence)]}
  end
  CP->>D: EventAck {streamId, ackedSeq}
```

- Daemon gửi spool theo thứ tự ghi ban đầu, nên event của worker đứng trước event kết thúc của daemon cho cùng attempt. Luật `finalWorkerSeq` (05 mục 4.1) vẫn bắt buộc, vì control plane có thể đã gửi `StreamRewind` cho riêng một stream.
- Stream đã kết thúc (worker thoát và mọi event đã ack) thì daemon bỏ khỏi spool. Control plane đánh dấu `event_stream.closed_at` khi nhận `WORKER_EXITED` và ack tới `finalWorkerSeq`, hoặc khi stream worker nhận `Fenced` hay `Rejected` (stream đó không bao giờ được ghi tiếp).
- Execution mà DB ghi đang giao cho node nhưng `Hello` không liệt kê: đối soát theo ADR-0018 điểm 1 và 05 §8 Bổ sung 1. Không kết luận gì lúc `Hello`.
- `serverTime` là giờ của Postgres lúc gửi `Welcome`. Daemon lưu độ lệch `serverTime - giờ cục bộ` và dùng nó khi so `deadline` (mục 7.1). `reconnectBackoffMaxMs` là trần backoff mà daemon dùng từ lần nối lại sau (ADR-0018 điểm 4). `maxInFlightEvents` là cửa sổ event chưa ack của mục 5.1. `eventAckTimeoutMs` là thời gian daemon chờ `EventAck` khi còn event chưa ack trước khi đóng stream và nối lại (mặc định 30 s, 09 §2 hàng 7).
- `Hello` bị từ chối (`node_disabled`, `upgrade_required`, `protocol_violation` của bước bootId ở mục 5, `RESOURCE_EXHAUSTED` của trần placeholder) thì không có `Welcome`; daemon giữ spool và nối lại theo backoff, hoặc sau `retryAfterMs` nếu lớn hơn (riêng `node_disabled`: ngừng nối lại, 04 §6).

## 7. Command

### 7.1 Envelope (ADR-0005 điểm 4, D-08)

| Trường | Ghi chú |
|---|---|
| `commandId` | UUIDv7. Daemon khử trùng theo trường này, qua cả restart. Dòng dedupe của command khác `DISPATCH_TASK` giữ tới `deadline` cộng 24 giờ; dòng của `DISPATCH_TASK` giữ tới khi cả hai điều kiện đúng: event kết quả (`TASK_ACCEPTED` hoặc `TASK_REJECTED`) đã được ack, và đã qua `deadline` cộng 24 giờ (04 §8.1) |
| `commandType` | Mục 7.2 |
| `idempotencyKey` | Duy nhất trong bảng `command`. Sinh tất định từ ý định, ví dụ `dispatch:<executionId>:<fence>`, `cancel:<executionId>:<fence>`, `resolve-approval:<approvalId>`, `stop-worker:<workerId>`, `upload:<artifactId>:<lần>`. Một bước của orchestrator chạy lại không tạo được command thứ hai (05 mục 9, bảo đảm 1) |
| `nodeId` | Node đích. Daemon từ chối command không phải của mình. Ba trường `nodeId`, `executionId`, `fence` của envelope command là phần thêm so với source (D-17, trong ĐX-57) |
| `executionId`, `fence` | Có với mọi command gắn execution. `DISPATCH_TASK` không theo luật fence này: daemon xử lý nó theo khoá dedupe (execution, fence) và bảng kiểm của 04 §8.2, kể cả khi worker của fence cũ hơn vẫn đang bị dừng. `STOP_WORKER` nhắm theo `workerId`. Command khác (`CANCEL_EXECUTION`, `RESOLVE_APPROVAL`) áp cho worker hoặc dispatch đang chuẩn bị có đúng cặp đó; fence nhỏ hơn fence của worker đang chạy cho execution đó là command cũ, bị bỏ qua và ghi `commands.log` |
| `issuedAt`, `deadline` | Thời điểm tuyệt đối theo đồng hồ của Postgres. Daemon so bằng đồng hồ cục bộ đã bù độ lệch đo lúc `Welcome` (ADR-0018 điểm 4), nên node lệch giờ không từ chối oan. Daemon từ chối command quá `deadline`. Với `DISPATCH_TASK` thì trả `TASK_REJECTED` (`deadline_exceeded`); command khác thì bỏ và ghi telemetry |
| `authorization` | `{actor: {type: user \| system, id}, onBehalfOf?: userId, policySnapshotId?, reason?}`. Để audit và để daemon kiểm quan hệ: với `cli-login`, `onBehalfOf` phải là chủ node cá nhân (ADR-0007) |
| `correlationId`, `causationId` | Như event |
| `payload` | Theo `commandType`. Không bao giờ chứa giá trị secret (mục 11, 01 mục 5.2) |

Không có chữ ký riêng cho từng command trong P0 (ĐX-06-7). Daemon chỉ tin control plane qua kênh mTLS mà CA của nó xác thực (ADR-0002). Chữ ký từng command chỉ cần khi có trung gian chuyển tiếp command; P0 không có.

Daemon gửi `CommandReceipt {commandId}` (transport message) khi nhận. Control plane ghi `delivered_at` khi nhận biên nhận cho command có `node_id` là node của phiên (biên nhận cho command của node khác bị bỏ qua và audit, ADR-0015 điểm 8), hoặc khi ingest `TASK_ACCEPTED` hay `TASK_REJECTED` mang `commandId` đó (biên nhận có thể mất; event kết quả thì không). Biên nhận chỉ để điều khiển việc gửi lại. Luật an toàn của 05 dựa trên `sent_at`, vì biên nhận có thể mất trong khi command đã được thực hiện. Kết quả của command luôn quay về dưới dạng event.

Thứ tự: outbox gửi command của một node theo thứ tự tạo. Trước khi đẩy lên stream, control plane chuyển hàng từ `pending` sang `sent` (ghi `sent_at`) bằng một `UPDATE` có điều kiện `status = 'pending'`, và commit. Không cập nhật được hàng nào (sweeper lease đã đặt `expired`) thì không gửi. Với `DISPATCH_TASK`, transaction đó khoá `agent_execution` trước, rồi cùng `UPDATE` đặt `deadline = now() + lease`, và đặt `lease_expires_at = greatest(lease_expires_at, now() + lease)` (ADR-0018 điểm 3): hàng `pending` chưa từng rời control plane, nên hạn cũ sau một lần control plane chết không làm daemon trả `deadline_exceeded` oan. 05 dựa vào điều này (E5). `deadline` chỉ để daemon bỏ command quá cũ; không luật an toàn nào dựa vào đồng hồ của daemon.

Gửi lại (ADR-0018 điểm 3): khi phiên mở lại, outbox gửi lại hàng `pending`, mọi `DISPATCH_TASK` ở `sent` chưa có biên nhận mà fence vẫn là fence hiện tại (không xét hạn), và command khác ở `sent` chưa có biên nhận còn hạn. `DISPATCH_TASK` quá hạn tới daemon thì nhận `TASK_REJECTED (deadline_exceeded)`: bằng chứng dương tính rằng agent chưa chạy. Daemon khử trùng theo `commandId`, nên lần gửi lại của command đã thực hiện không chạy lại.

### 7.2 Danh mục: 6 command của source và cách xử lý

| Command (source §3) | Xử lý | Payload chính |
|---|---|---|
| `DISPATCH_TASK` | Giữ | `AgentExecutionInput` (03 sở hữu trường, gồm phần thêm của D-06), tài liệu policy snapshot (08 sở hữu schema), danh sách `SecretRef` id (không có giá trị), mô tả workspace (repo, 01 mục 5.4), `leaseMs`, `graceMs` và `killGraceMs` (cho đồng hồ wall-clock của daemon, 04 §12), `credentialInjection` (`relay` hoặc `env`, theo cờ `relay_verified`, ADR-0016 điểm 6), `organizationId`, `workspaceId`, `projectId` (bắt buộc; WB-010, chưa xây). Thiếu một id: daemon không dựng được event nào, nên không chạy gì và ghi log lỗi; lease hết hạn đóng lần giao đó |
| `CANCEL_EXECUTION` | Giữ | `executionId`, `fence`, `graceMs` (từ `cancel.grace_ms` của task), `killGraceMs` (tham số `kill_grace` của control plane, mặc định một chu kỳ heartbeat; 05 §5, 04 §12), `reason` |
| `START_WORKER` | Bỏ khỏi command của platform (D-08, đã duyệt). Daemon tự spawn worker khi nhận `DISPATCH_TASK` | |
| `STOP_WORKER` | Giữ (D-08) | `workerId`, `executionId`, fence của worker đó, `reason` (`fenced`, `orphaned`, `cancel_unconfirmed`) |
| `UPLOAD_ARTIFACT` | ĐX-06-8 (khác biệt D-11, ADR-0013): giữ tên trong danh mục, không cài trong P0. Upload do daemon tự khởi động sau `EVIDENCE_CREATED` và tự retry (G-21, Q-21, 04 §13); không bảng trạng thái nào của P0 kích hoạt command này. Dự định về sau: control plane yêu cầu daemon upload lại một evidence đã báo mà chưa `stored` hoặc hash sai. Ghi chú 2026-12-27 (ADR-0033 điểm 13): `sha256` mong đợi không được lưu trong `command.payload`, vì break-glass không xoá hash ở đó; task xây command này phải bỏ hash khỏi payload, hoặc mở rộng redaction tới đó và sửa ADR | `artifactId`, `executionId`, `logicalPath`, `sha256` mong đợi (xem ghi chú) |
| `REQUEST_APPROVAL` | ĐX-06-9 (khác biệt D-11, ADR-0013): không phải command xuống node. Yêu cầu duyệt đi lên dưới dạng event `APPROVAL_REQUIRED`. Thay bằng command `RESOLVE_APPROVAL` (control plane → daemon → worker) mang quyết định. Nếu PM muốn giữ tên của source: dùng `REQUEST_APPROVAL` làm tên hành động nội bộ của orchestrator, không xuất hiện trên dây | `RESOLVE_APPROVAL`: `approvalId`, `approvalRequestId`, `executionId`, `fence`, `commandSha256` (hash mà người duyệt đã thấy; gate chỉ chạy argv có đúng hash này, 05 §7, 03 §6; WB-001 §10, D35), `decision` (`granted`, `rejected`), `reason` |

## 8. Luồng lease và fence trên dây (ADR-0005)

**Giao và gia hạn.**

```mermaid
sequenceDiagram
  participant CP as Control plane
  participant D as Daemon
  participant W as Worker
  CP->>CP: tx: E3, fence = f, lease = now + 45 s, outbox DISPATCH_TASK(f), TASK_DISPATCHED
  CP->>CP: tx: sent_at = now
  CP->>D: DISPATCH_TASK(f)
  D-->>CP: CommandReceipt
  D->>CP: TASK_ACCEPTED(f), WORKER_STARTED(f)
  D->>W: spawn, giao input và fence f
  loop mỗi 15 s
    D->>CP: Heartbeat running[(exec, f)]
    CP->>CP: lease = now + 45 s nếu node và fence khớp (ADR-0015)
  end
```

**Mất mạng, task idempotent: giao lại và chặn worker cũ.**

```mermaid
sequenceDiagram
  participant CP as Control plane
  participant D1 as Daemon node A
  participant D2 as Daemon node B
  Note over D1,CP: mạng đứt, worker trên A vẫn chạy với fence f
  CP->>CP: sweeper: lease hết, idempotent, EXECUTION_LEASE_EXPIRED, fence = f+1, E10, T6
  CP->>CP: timer retry_backoff, T7, E3: fence = f+2, node B
  CP->>D2: DISPATCH_TASK(f+2)
  D1->>CP: nối lại: Hello running[(exec, f)]
  CP->>D1: STOP_WORKER(worker cũ)
  D1->>CP: EventBatch stream worker cũ (fence f)
  CP->>D1: Fenced {exec, currentFence f+2}
  D1->>D1: kill worker, bỏ spool của stream đó
  D1->>CP: EVENTS_DISCARDED (stream daemon)
```

**Mất mạng, task không idempotent: Suspended rồi tự tiếp tục.**

```mermaid
sequenceDiagram
  participant CP as Control plane
  participant D as Daemon
  CP->>CP: lease hết, không idempotent, EXECUTION_LEASE_EXPIRED(decision=suspend), T8, fence giữ f
  Note over CP: không tự dispatch lại
  D->>CP: nối lại: Hello running[(exec, f)]
  CP->>CP: fence khớp, node khớp, gia hạn lease, T9(a) task Running
  D->>CP: replay spool từ ack, execution chạy tiếp như chưa có gì
```

Daemon nối lại mà không liệt kê execution đó: control plane gia hạn lease và chờ đối soát (ADR-0018 điểm 1): replay spool tới `lastSeq` của `Hello`, cộng kết quả của `DISPATCH_TASK` gửi lại nếu dispatch chưa có biên nhận. `TASK_REJECTED (deadline_exceeded)` cho fence hiện tại nghĩa là agent chưa chạy: T9(c), task quay lại hàng đợi không cần người quyết. Nếu có `WORKER_EXITED` hoặc `EXECUTION_FAILED` (`worker.orphaned`), hoặc nếu đối soát xong mà không có sự việc nào, thì worker coi như đã mất. Task vẫn Suspended và chờ người quyết (ADR-0005 điểm 7; 05 mục 8). Nếu replay mang `EXECUTION_COMPLETED` với fence hiện tại, execution Completed như thường.

## 9. Phiên bản

- Package proto `workbench.node.v1`. Luật protobuf: chỉ thêm trường với số mới; không đổi số, không dùng lại số; trường bỏ đi thì `reserved`. Thay đổi phá vỡ thì mở `workbench.node.v2`; control plane phục vụ cả hai trong thời gian chuyển.
- `Hello` mang `protocolVersion` (số nguyên trong v1) và phiên bản binary. Control plane nhận phiên bản hiện tại và phiên bản liền trước. Ngoài khoảng đó thì từ chối với lỗi `upgrade_required`. Thứ tự nâng cấp (control plane trước, daemon sau) ở 01 mục 10. `Welcome` ghi phiên bản được nhận; daemon chỉ gửi loại event và trường có trong phiên bản đó.
- `schemaVersion` theo từng `eventType`, bắt đầu từ 1:
  - Thêm trường tuỳ chọn: không tăng.
  - Đổi nghĩa, bỏ trường, đổi trường tuỳ chọn thành bắt buộc: tăng.
- Event đã lưu không bao giờ bị viết lại (07). `wb-proto` giữ một hàm nâng cấp cho mỗi cặp (`eventType`, phiên bản cũ) sang hình dạng hiện tại trong bộ nhớ. API trả hình dạng hiện tại, kèm `schemaVersion` gốc.
- Mã hoá: trên dây, `payload` là `oneof` các message có kiểu, mỗi `eventType` một message. Khi lưu, payload là JSONB theo ánh xạ JSON chuẩn của protobuf. Source định nghĩa `payload: Record<string, unknown>`; JSON khớp với hình dạng đó.
- Dạng JSON lưu cụ thể (C3; WB-001 W2, D8): đúng thứ thư viện `pbjson` ghi cho message payload. Khoá lowerCamelCase; số nguyên 64 bit là chuỗi JSON, 32 bit là số; trường mang giá trị mặc định bị bỏ (vắng = mặc định), trường `optional` đã đặt thì luôn ghi; `Timestamp` là RFC 3339 với `+00:00` (spec protobuf cho bên ghi dùng `Z`; mọi bên đọc nhận cả hai, event đã lưu không bao giờ viết lại). Payload không có trường enum của proto (từ vựng đóng là chuỗi), nên tên `EVENT_TYPE_...` không vào payload; cột envelope của `platform_event` lấy từ giá trị domain. Trường JSON tự do (`output`, `context`, ...) là `google.protobuf.Struct`/`Value`: số là IEEE 754 double, số nguyên trên 2^53 mất chính xác (trần đã biết). `jsonb` viết lại số dạng mũ (`1.765e+18`) thành số nguyên, mà `pbjson` từ chối số nguyên từ 2^53. Vì vậy bên đọc (`payload_from_json`) đổi mọi số nguyên JSON ngoài ±(2^53 − 1) thành số thực trước khi giải mã. Việc này an toàn: số nguyên 64 bit của proto luôn được ghi thành chuỗi, nên số trần lớn như vậy chỉ có thể nằm trong trường tự do. Bên ghi không đổi (WB-001 §10, D21). Cột `command.payload` cũng là `jsonb`, nên `command_to_proto` áp đúng phép đổi đó cho `input` đã lưu của `DISPATCH_TASK` trước khi giải mã: số nguyên tự do từ 2^53 trong input của agent không bị từ chối khi đọc lại. `fence` là trường có kiểu, nằm ngoài `context` tự do, được ghi thành chuỗi nên không bị đổi thành số thực (WB-001 §10.5, D44).
- Kiểu trên dây của C1 (`docs/specs/WB-001-tasks.md` §2.8): id là `string` chứa UUID chữ thường có gạch nối; thời điểm là `google.protobuf.Timestamp`; `sequence`, `fence`, `attempt` là `uint64`. Từ vựng đóng là trường `string`, domain kiểm giá trị. `EventType` và `CommandType` là enum proto, tên giá trị có tiền tố (`EVENT_TYPE_...`, `COMMAND_TYPE_...`), giá trị 0 là `..._UNSPECIFIED`. IPC của worker nằm cùng package (file `worker_ipc.proto`, message tiền tố `Ipc`, mục 04 §4.2).
- Luật lint và luật phá vỡ của package (CI-05 khi chưa có `buf`, OQ-8 (b) của WB-001): danh sách L1 đến L7 và luật so với baseline ở `docs/specs/WB-001-tasks.md` §2.9, cộng luật đổi presence (proto3 `optional`) là phá vỡ (WB-001 §10, D31). Test trên `FILE_DESCRIPTOR_SET` kiểm chúng, so với baseline đã commit `crates/wb-proto/tests/baseline/workbench.node.v1.binpb` (thuộc C1). `buf lint` và `buf breaking` được đánh giá lại ở M1. Đổi C1 sau G1 theo `docs/p0/contracts/change-procedure.md`.
- Message chứa secret (`EnrollRequest`, `FetchSecretResponse`) không có ánh xạ JSON: không bao giờ được ghi JSON, log hay lưu (WB-001 W2, D10).
- Phần thêm của C1 so với phác thảo mục 13 (WB-001 W2, D9; mỗi trường có nguồn): `EnrollRequest {token_secret, csr_der, node_info}` và `NodeInfo {hostname, os, arch, daemon_version}` (08 §10, 07 §3.2); trường chứng chỉ của `EnrollResponse` và `RenewCertificateResponse` (08 §10); `Capacity` (04 §7.2); `AgentToolCallPayload.truncated`, `originalBytes` (mục 10); bộ đếm và `host`, `port`, `denials` của `ExecutionProgressPayload` (mục 4); `WorkspaceDescriptor {repoPath | repoUrl, revision}` (01 §5.4, 04 §9.1; control plane ghi `revision` và `context.repo.commit` của 03 §3.1 từ cùng một giá trị); `IpcStart.egressProxyUrl`, `sandboxCheckPaths` (04 §4.2). Payload của `CANCEL_EXECUTION`, `STOP_WORKER`, `RESOLVE_APPROVAL` chép `executionId` và `fence` của envelope (mục 7.2); hai bản phải bằng nhau. `reason` của `CANCEL_EXECUTION` là từ vựng đóng `user`, `timeout` (04 §4.2). `ResolveApprovalPayload` và `IpcResolveApproval` có `commandSha256`, với số trường mới (mục 7.2; WB-001 §10, D35). Sau G1: `AgentDelegatedPayload.subagentName`, `delegationRef` (mục 4, R2, PM duyệt 2026-12-15). WB-010 (ghi 2026-12-24, chưa xây; `change-procedure.md` mục 6): `DispatchTaskPayload.organizationId`, `workspaceId`, `projectId`; `IpcStart` cùng ba id đó, `graceMs`, `killGraceMs`, `sandboxCheckAddress`. Chuỗi rỗng hoặc 0 nghĩa là thiếu, và bị từ chối.

## 10. Giới hạn kích thước

Mọi con số là đề xuất, chưa đo; cấu hình được ở control plane và truyền xuống trong `Welcome`.

| Thứ | Giới hạn | Vượt thì |
|---|---|---|
| Một event (envelope và payload sau mã hoá) | 64 KiB | Worker cắt ngắn trường văn bản, đặt `truncated = true` và `originalBytes`. Bản đầy đủ của agent nằm trong evidence `transcript.ndjson` mà worker luôn tạo (03, 04) |
| Trích tham số và kết quả trong `AGENT_TOOL_CALL` | 8 KiB mỗi trường | Cắt ngắn như trên |
| `output` trong `EXECUTION_COMPLETED` | 64 KiB | Output lớn hơn ghi thành evidence; `output` giữ tham chiếu |
| `EventBatch` | 1 MiB hoặc 500 event | Daemon chia batch |
| Một command | 1 MiB | Control plane từ chối tạo; `DISPATCH_TASK` lớn hơn nghĩa là prompt quá lớn, Validating nên bắt trước |
| Message gRPC tối đa | 4 MiB hai phía (WB-008 phần B: server nhận tối đa 64 KiB, từ phần D là 65 544 byte để vừa một event 64 KiB; chỉ nâng tiếp sau khi server đếm số event trước khi decode, rà soát bảo mật 2026-12-23), đặt tường minh bằng `max_decoding_message_size` và `max_encoding_message_size` trên từng service wrapper, cả server (`NodeGatewayServer`) lẫn client (`NodeGatewayClient`). Service nào thiếu hai lệnh gọi này nhận mặc định của `tonic` 0.14: decode 4 MiB, encode không giới hạn (đã xác minh, SP-03 câu 4) | Server decode vượt, server encode vượt, client decode vượt: lỗi gRPC `OUT_OF_RANGE` (không phải `RESOURCE_EXHAUSTED`). Client encode vượt hiện ra là `INTERNAL` (lỗi h2), nên daemon tự kiểm kích thước trước khi gửi, không dựa vào mã này. Trên stream `Connect`, một message vượt giới hạn kết thúc cả phiên (quan sát trong spike; nối lại sẽ gửi lại đúng message đó), nên daemon kiểm kích thước mọi message trước khi gửi và chia batch theo hàng `EventBatch`. Các `RESOURCE_EXHAUSTED` khác của mục này (quota, upload) là mã ứng dụng, không đổi |
| Chunk upload | 1 MiB | |
| Một artifact | 100 MiB | Control plane từ chối, artifact `failed`, lỗi thuộc 09 |
| Tổng artifact mỗi execution | 1 GiB | Như trên |

## 11. Redaction

Event bất biến, nên redaction phải xong trước khi lưu. Không có bước xoá sạch về sau (ADR-0005 điểm 8), trừ lệnh break-glass ở điểm 6.

1. **Daemon, trước khi ghi spool.** Daemon biết chính xác giá trị secret mà execution này dùng (lấy qua `FetchSecret`; với `api-key` theo ADR-0016 giá trị chỉ nằm trong relay của daemon, không trong sandbox). Nó thay mọi lần xuất hiện nguyên văn, dạng mã hoá URL, và dạng base64 ở cả ba độ lệch căn (secret bắt đầu ở byte thứ 0, 1, 2 của một nhóm 3 byte; khớp phần lõi không phụ thuộc ký tự biên) bằng `[REDACTED:<secretRefId>]`. Sau đó áp bộ mẫu cho định dạng key phổ biến; danh sách mẫu do 08 và 09 sở hữu. Áp cho event của worker và của chính daemon.
   - So khớp chạy trên luồng văn bản đã ghép của từng trường theo thứ tự (text delta, chunk của tool output), giữ một cửa sổ chồng dài bằng secret dài nhất, để secret bị chia qua hai delta hay hai chunk vẫn bị bắt. Phần cuối của cửa sổ chỉ được ghi spool khi phần kế tiếp đã đến hoặc trường đã đóng.
2. **Control plane, trước khi insert.** Áp lại so khớp nguyên văn với mọi secret đang dùng của organization và mọi key cấp cài đặt (`organization_id` rỗng), cùng ba dạng mã hoá và bộ mẫu. Nếu lần hai tìm thấy thứ daemon bỏ sót: vẫn redact, tăng metric, ghi `AuditRecord` (`redaction.missed_by_daemon`).
3. **Worker không phải một tầng redaction**, vì nó chạy cạnh tiến trình agent không tin cậy trong cùng sandbox.
4. **Command không chứa secret do cấu trúc**: payload chỉ mang `SecretRef` id. Control plane kiểm điều này trước khi ghi outbox.
5. **Giới hạn còn lại.** Redaction là lưới an toàn cho tai nạn, không phải kiểm soát chống agent thù địch: agent đọc được secret thì mã hoá lạ được. Kiểm soát thật là secret không vào sandbox (ADR-0016 cho `api-key`). Credential của `cli-login` không bao giờ đi qua platform (ADR-0007), nên không tầng nào so khớp nguyên văn được; chỉ còn bộ mẫu. security-reviewer phải xem điểm này.
6. **Secret đã lọt vào dữ liệu bất biến.** Chỉ còn lệnh break-glass của 08 §12a (ĐX-64, PM duyệt 2026-12-14): thay payload bằng tombstone, có audit. Sửa 2026-12-24 (WB-009): trước ghi "proposed". WB-009 làm cho event và audit; blob evidence đi cùng ticket M4 dựng kho artifact, và chưa có nó thì không được lưu evidence. Event đã xoá nội dung giữ nguyên `stream_id`, `seq`, `event_id`, nên daemon gửi lại vẫn là trùng và tombstone không bị ghi đè. Mọi chỗ đọc `payload` phải chấp nhận tombstone.

## 12. Giao event cho UI qua SSE

SSE chỉ để cập nhật UI; nguồn sự thật là `platform_event` (goal §6, AN-04). Route, xác thực và quyền: 02 và 08.

- UI đăng ký theo run. Server gửi event đã lưu (đã redact) của các stream thuộc run: stream run, stream worker của các execution trong run, và event trên stream daemon có `workflowRunId` bằng run đó.
- **Con trỏ theo stream (ĐX-06-10).** Không có seq toàn cục không khoảng trống. Một cột `bigserial` có khoảng trống và lệch thứ tự commit (ADR-0005, Alternatives), nên client resume theo nó có thể bỏ sót event. Vì vậy con trỏ của client là bảng `streamId → seq` cao nhất đã thấy. Seq liên tục trong stream, nên đọc từng stream với `seq > con trỏ` không bao giờ sót. Một run chỉ có vài stream, nên con trỏ nhỏ.
- SSE không dùng `Last-Event-ID` (02 mục 6.3). Khi nối lại, client đọc lịch sử qua API JSON từ con trỏ của mình, rồi mở lại SSE. API lịch sử nhận đúng con trỏ theo stream này.
- Đánh thức: transaction ingest gửi `NOTIFY` kèm id của run sau commit; handler SSE truy vấn lại. Có poll dự phòng.
- Server gửi comment SSE mỗi 15 s để proxy không cắt kết nối im lặng (research §2: nginx cắt sau 60 s).
- UI khử trùng theo `eventId`.

## 13. Phác thảo gRPC (chỉ tên service và message)

Package `workbench.node.v1`, file trong `proto/` (ADR-0006). Một service trên listener node (01 mục 5.3).

Service `NodeGateway`:
- `Enroll(EnrollRequest) returns (EnrollResponse)`: RPC duy nhất không cần chứng chỉ client; enrollment token và CSR (04, 08). Từ WB-012 (2026-12-26, đã dựng, chưa nghiệm thu) response có thêm `nodeKind` và `ownerUserId` (tuỳ chọn, chỉ với node `personal`), lấy từ hàng của token (04 §6).
- `RenewCertificate(RenewCertificateRequest) returns (RenewCertificateResponse)`: mTLS (08).
- `Connect(stream DaemonMessage) returns (stream ControlMessage)`: đường chính (ADR-0002 điểm 3). Tên RPC này va chạm với hàm `connect(dst)` mà `tonic-build` sinh cho client khi bật transport (`error[E0592]: duplicate definitions with name connect`, SP-03). `build.rs` của `wb-proto` đặt `build_transport(false)`; daemon dựng channel bằng `Endpoint` rồi gọi `NodeGatewayClient::new(channel)`. Không đổi tên RPC (giữ hợp đồng).
- Không có RPC `Poll`/`Report` trong P0 (ADR-0019, proposed, ĐX-63; thay ADR-0002 điểm 6). Hai tên này được ghi là dành riêng trong chú thích của service; thêm lại về sau là thay đổi cộng thêm (mục 9).
- `UploadArtifact(stream ArtifactChunk) returns (ArtifactReceipt)`: client-streaming (G-21, Q-21). Chunk đầu mang `ArtifactHeader` (executionId, fence, workerId, logicalPath, sha256, declaredSha256, redacted, sizeBytes, mediaType). `redacted = true` nghĩa là daemon đã phải redact lại file sau khi worker khai báo, nên `sha256` (hash nội dung gửi lên) khác `declaredSha256` (hash trong `EVIDENCE_CREATED`); control plane chỉ nhận hai hash khác nhau khi cờ này bật (07 mục 8). Khi mở, control plane kiểm: `workerId` đã gắn với node của phiên và với (executionId, fence) trong header (ADR-0015); fence bằng fence hiện tại của execution; hàng `pending` khớp `(worker_instance_id, logical_path)`. Fence cũ bị từ chối `FAILED_PRECONDITION` và daemon xoá bản cục bộ (07 mục 8); cặp lạ hay node khác bị từ chối `PERMISSION_DENIED` và audit. Kiểm hash khi đóng. Quota upload: mục 5.1. Chưa có evidence `pending` khớp (event chưa ingest): lỗi retry được `UNAVAILABLE` (04 §13). Upload luôn bắt đầu từ chunk đầu; không có offset. Upload có thể diễn ra sau khi worker đã thoát.
- `FetchSecret(FetchSecretRequest) returns (FetchSecretResponse)`: request (executionId, fence, secretRefId), response (giá trị trong trường bytes, không bao giờ log; `secretRefId`). Gắn với execution và fence. Chỉ hợp lệ khi đủ mọi điều kiện: execution ở trạng thái `assigned`; `agent_execution.node_id` là node của chứng chỉ phiên; `fence` bằng fence hiện tại; `lease_expires_at > now()`; chưa có lần lấy nào cho cùng (execution, fence, secretRefId) (bảng `secret_fetch`, 07 §3.7); node là `shared` (hoặc `allow_personal_nodes` bật, chỉ với key `api-key`); và `secretRefId` là một trong: key `model_api_key` cấp cài đặt của nhà cung cấp trong snapshot khi `credential.mode = api-key`, hoặc `project.repo_secret_ref_id` của chính project của execution khi node là `shared` (chuẩn bị workspace, trước spawn). Mảng `secrets` của snapshot rỗng trong P0 (08 §3). Sai bất kỳ điều kiện nào: `PERMISSION_DENIED`, `AuditRecord` `secret.denied`. Thành công: `AuditRecord` `secret.used`. Chỉ daemon gọi; worker không có client gRPC (02 §3). Ngữ nghĩa: 08 §9, ADR-0011.

Message:
- `DaemonMessage` oneof: `Hello`, `Heartbeat`, `EventBatch`, `CommandReceipt`, `CapabilityReport`.
- `ControlMessage` oneof: `Welcome`, `Command`, `EventAck`, `StreamRewind`, `Fenced`, `Rejected`.
- Envelope: `PlatformEvent`, `EventSource`, `Command`, `CommandAuthorization`.
- Phụ: `RunningExecution`, `StreamPosition`, `Capability`, `Capacity`, `ArtifactHeader`, `ArtifactChunk`, `ArtifactReceipt`.
- Payload: mỗi `eventType` một message (ví dụ `ExecutionStartedPayload`, `WorkerExitedPayload`); mỗi `commandType` cài trong P0 một message (`DispatchTaskPayload`, `CancelExecutionPayload`, `StopWorkerPayload`, `ResolveApprovalPayload`); `UPLOAD_ARTIFACT` chỉ có tên trong enum, chưa có payload (mục 7.2).

## Quyết định mở

- Đã đóng (SP-03, 2026-12-14): mặc định của `tonic` 0.14 là decode 4 MiB, encode không giới hạn, nên giới hạn ở mục 10 phải đặt tường minh trên từng service wrapper ở cả hai phía.
