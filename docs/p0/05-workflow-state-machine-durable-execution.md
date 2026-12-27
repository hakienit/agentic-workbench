# 05. Máy trạng thái workflow và durable execution

Phiên bản: bản nháp phase 1, 2026-12-14; thuộc baseline v1.0 đã duyệt 2026-12-14. Nhãn "proposed" của ADR-0008 đến ADR-0019 và "chờ PM" của mục ĐX nhóm (i) còn sót trong mục này có trước lần duyệt nhóm (i); trạng thái hiện hành là dòng Status của ADR và `00-overview.md` §3. Thuật ngữ theo glossary của `00-overview.md`. Quyết định nền: ADR-0004 (điểm 5 accepted theo Q-12, còn lại proposed), ADR-0005 (điểm 1, 2 và việc bỏ `START_WORKER` ở điểm 4 accepted theo Q-24, còn lại proposed; điểm 1 và 6 thu hẹp bởi ADR-0008, proposed), ADR-0009 (proposed), ADR-0015 (ràng buộc node và fence; proposed, cùng ĐX-18), ADR-0018 (nối lại, ân hạn, gửi lại command, `evidence_wait`; proposed, ĐX-65; thay ĐX-05-9 và ĐX-05-10 cũ). Đã duyệt ngày 2026-12-14 và áp dụng ở đây: Q-16 (ba máy trạng thái tách biệt), Q-09 (AC-17, đúng một loại cổng duyệt: lệnh shell cần duyệt), Q-23 (hai hàng lỗi bổ sung), D-01 đến D-08.

Mục này sở hữu: ba bảng chuyển trạng thái (`WorkflowRun`, `WorkflowTask`, `AgentExecution`), hợp đồng hành vi của trait `WorkflowBackend`, cách triển khai native trên Postgres, cổng duyệt, huỷ, các trường retry của task và tác động của 4 lớp retry lên trạng thái, danh sách điểm crash phải test, tiêu chí của spike Temporal.

Mục này không làm: bảng lỗi và việc gán mã lỗi vào lớp retry (`09-error-handling-observability.md`), bảng và cột (`07-schema-data-ownership.md`), envelope và từ vựng event (`06-event-protocol.md`), cơ chế adapter chặn lệnh shell (`03-agent-runtime-adapter-spec.md`), spool và vòng đời worker (`04-daemon-worker-process.md`).

Nhãn đề xuất cục bộ của mục này: **ĐX-05-n**. Trong `00-gaps.md` chúng được gộp vào ĐX-32 (và ĐX-13 cho ĐX-05-3); nhãn cục bộ giữ nguyên ở đây.

## 1. Luật nền

1. **Chỉ control plane chuyển trạng thái.** Worker, daemon và adapter chỉ gửi event, tức là sự việc đã xảy ra. Mỗi chuyển trạng thái dưới đây do một component của control plane áp dụng sau khi kiểm guard. Không trạng thái nào do worker, daemon hay framework tự đặt (AP-01, AN-01). Ví dụ: `EXECUTION_COMPLETED` nghĩa là "attempt này kết thúc và trả output", không phải "task thành công". Orchestrator mới quyết định task có thành công không.
2. **Không trạng thái nào chỉ nằm trong bộ nhớ** (AN-03). Mỗi bước chuyển được ghi bền trước khi có hiệu ứng ra ngoài. Command đi ra là hàng trong outbox, được ghi cùng bước chuyển.
3. **Event của một attempt là sự việc của attempt, không phải của `AgentExecution`.** `EXECUTION_FAILED` từ worker hoặc daemon nghĩa là attempt đó hỏng. Việc `AgentExecution` sang Failed hay quay về Queued cho attempt mới là quyết định của control plane theo mục 6.
4. **Fence và node là guard chung.** Event gắn với execution chỉ gây chuyển trạng thái khi cặp (execution gốc, `fence`) là một `DISPATCH_TASK` đã gửi cho đúng node của phiên VÀ `fence` bằng `fence` hiện tại của `AgentExecution` gốc (ADR-0015). Fence nhỏ hơn là cũ; lớn hơn là vi phạm giao thức. Event của subagent mang fence của attempt của parent và được kiểm theo execution gốc. Command mang fence nhỏ hơn fence hiện tại không bao giờ được gửi. Event không đạt có được lưu hay không tuỳ loại stream (06 mục 5).
5. **Trạng thái cuối thắng lần đầu.** Khi `AgentExecution` đã ở trạng thái cuối, event đến sau (cùng fence) vẫn được lưu làm lịch sử nhưng không đổi trạng thái.
6. **Run kết thúc khi không còn execution nào sống.** `WorkflowRun` chỉ vào Completed, Failed hoặc Cancelled khi mọi `WorkflowTask` của nó đã ở trạng thái cuối. Nhờ vậy run đã kết thúc thì không còn worker nào của nó đang chạy (trừ trường hợp huỷ không được xác nhận, mục 5).

## 2. Máy trạng thái `WorkflowRun`

Trạng thái theo goal §6: Created, Validating, Ready, Running, Completed, Failed, Cancelled. Running có 4 sub-state: WaitingForApproval, WaitingForExecution, Retrying, Suspended. Huỷ không thêm trạng thái. Huỷ là cờ `cancel_requested_at` trên run; run ở Running cho tới khi mọi task kết thúc (ĐX-05-1).

```mermaid
stateDiagram-v2
  [*] --> Created: R1 submit
  Created --> Validating: R2
  Validating --> Ready: R3 hợp lệ
  Validating --> Failed: R4 không hợp lệ
  Ready --> Running: R5 tạo task
  Created --> Cancelled: R10
  Validating --> Cancelled: R10
  Ready --> Cancelled: R10
  state Running {
    [*] --> WaitingForExecution
    WaitingForExecution --> Executing
    Executing --> WaitingForApproval
    Executing --> Retrying
    Executing --> Suspended
    WaitingForApproval --> Executing
    Retrying --> WaitingForExecution
    Suspended --> Executing
  }
  Running --> Completed: R7
  Running --> Failed: R8
  Running --> Cancelled: R9
  Completed --> [*]
  Failed --> [*]
  Cancelled --> [*]
```

"Executing" trong sơ đồ là Running không có sub-state (cột `sub_state` rỗng): ít nhất một task có `AgentExecution` đang chạy trên node và không task nào cần chú ý hơn.

**Sub-state là giá trị suy ra (ĐX-05-2).** Sau mỗi bước, orchestrator tính lại sub-state từ trạng thái các task và execution hiện tại. Giá trị được lưu để UI truy vấn, không phải nguồn sự thật. Thứ tự ưu tiên là thứ cần người chú ý trước: Suspended > WaitingForApproval > Retrying > WaitingForExecution > rỗng.
- Suspended: có task Suspended.
- WaitingForApproval: có task WaitingForApproval.
- Retrying: có task Retrying.
- WaitingForExecution: có task Running mà `AgentExecution` hiện tại đang ở Created, Queued hoặc Assigned.
- Rỗng: còn lại.

| # | Từ | Tới | Trigger | Guard | Bên áp dụng |
|---|---|---|---|---|---|
| R1 | (không) | Created | API submit run (không do event nào gây ra; bước này ghi `WORKFLOW_RUN_STATE_CHANGED`) | Người gọi có quyền submit trên project (08); `idempotency_key` chưa dùng trong project, nếu đã dùng với cùng thân request thì trả run cũ, với thân khác thì 409 (02 §6.1) | API Gateway gọi `WorkflowBackend` submit |
| R2 | Created | Validating | Bước kế tiếp của backend (cùng tiến trình, transaction riêng) | Run chưa có cờ huỷ | Workflow Orchestrator |
| R3 | Validating | Ready | Kiểm tra đạt | Mọi kiểm tra ở mục 2.1 đạt | Workflow Orchestrator |
| R4 | Validating | Failed | Một kiểm tra hỏng | Ghi `failure` với mã `validation.*` (09) | Workflow Orchestrator |
| R5 | Ready | Running | Bước kế tiếp | Tạo mọi `WorkflowTask` ở Pending (`TASK_CREATED` cho từng task), rồi áp T2 cho task không có phụ thuộc, trong cùng bước | Workflow Orchestrator |
| R6 | Running | Running (sub-state mới) | Sau mỗi bước có thay đổi task hoặc execution | Sub-state khác giá trị cũ | Workflow Orchestrator |
| R7 | Running | Completed | Task cuối cùng kết thúc | Mọi task ở Completed hoặc Skipped; không task nào Cancelled; không có cờ huỷ | Workflow Orchestrator |
| R8 | Running | Failed | Task cuối cùng kết thúc | Mọi task ở trạng thái cuối; có ít nhất một task Failed; không có cờ huỷ | Workflow Orchestrator |
| R9 | Running | Cancelled | Task cuối cùng kết thúc | Mọi task ở trạng thái cuối, và: có cờ huỷ run (kết quả luôn là Cancelled, kể cả khi một task kịp Completed); hoặc không task nào Failed nhưng có ít nhất một task Cancelled (huỷ từng task). Task chỉ vào Cancelled khi có người huỷ hoặc fail-fast; hết giờ (`execution_timeout`) luôn kết thúc task ở Failed (E11 ngoại lệ, T12), nên R9 không bao giờ áp cho run mà không ai huỷ | Workflow Orchestrator |
| R10 | Created, Validating, Ready | Cancelled | Người dùng huỷ | Có quyền huỷ (08); chưa có task nào | Workflow Orchestrator |

Mỗi chuyển ghi một event `WORKFLOW_RUN_STATE_CHANGED` trên stream của run, cùng transaction (06, đề xuất).

**Fail-fast (ĐX-05-3).** Khi một task vào Failed, orchestrator ghi `failure` của run và huỷ các task còn sống theo đúng đường huỷ ở mục 5. Các task Pending thì chuyển sang Skipped. Run sang Failed khi task cuối cùng kết thúc. P0 không có cấu hình "tiếp tục khi task lỗi"; cấu hình đó thêm vào sau mà không đổi máy trạng thái, vì Skipped đã có sẵn.

### 2.1 Kiểm tra ở Validating

- Đọc được đúng phiên bản `WorkflowDefinition` đã submit. Đồ thị `depends_on` không có chu trình. Mọi `task_key` duy nhất.
- Mọi `AgentDefinition` tồn tại. `AgentFramework` của chúng đang bật.
- Policy của project và agent hợp nhất được thành policy snapshot hợp lệ theo schema của 08. Chế độ credential mà policy yêu cầu đang bật trong cài đặt (`cli-login` tắt được bằng cấu hình, ADR-0007).
- Trường retry hợp lệ theo luật ở mục 6.3. Ví dụ: task không idempotent mà có retry lớp framework hoặc agent reasoning lớn hơn 0 thì không hợp lệ.
- Người submit có quyền chạy từng agent trên project (08). Bổ sung 2026-12-27 (WB-012 12B-26; Validating đã dựng, E3 chưa dựng): bước này đọc lại người submit và vai trò của họ dưới khoá, trước mọi kiểm tra khác. Người submit không còn `active`, hoặc không còn `run.submit` trên project, thì R4 với `validation.submitter`; `failure` chỉ ghi `submitter_not_allowed`, không có dữ liệu người dùng. E3 hỏi lại cùng một hàm (12B-27).
- Không kiểm node lúc này. Không có node phù hợp thì run ở WaitingForExecution, không fail.

P0 chỉ hỗ trợ `depends_on`. Rẽ nhánh có điều kiện là việc của P1 (khác biệt D-14 so với goal §6 và ADR-0004 điểm 1; PM duyệt 2026-12-14: ĐX-60). Khi thêm rẽ nhánh, task không được chọn đi vào Skipped; máy trạng thái không đổi.

## 3. Máy trạng thái `WorkflowTask`

Trạng thái (ĐX-05-4, theo Q-16): Pending, Running, WaitingForApproval, Retrying, Suspended, Completed, Failed, Cancelled, Skipped. Task có trường `current_execution_id` trỏ tới `AgentExecution` hiện tại.

```mermaid
stateDiagram-v2
  [*] --> Pending: T1
  Pending --> Running: T2 phụ thuộc xong
  Pending --> Skipped: T3
  Running --> WaitingForApproval: T4
  WaitingForApproval --> Running: T5 quyết định
  Running --> Retrying: T6
  WaitingForApproval --> Retrying: T6
  Retrying --> Running: T7 timer
  Running --> Suspended: T8
  WaitingForApproval --> Suspended: T8
  Suspended --> Running: T9
  Suspended --> Failed: T10
  Running --> Completed: T11
  WaitingForApproval --> Completed: T11
  Running --> Failed: T12
  WaitingForApproval --> Failed: T12
  Running --> Cancelled: T13
  WaitingForApproval --> Cancelled: T13
  Retrying --> Cancelled: T13
  Suspended --> Cancelled: T13
  Completed --> [*]
  Failed --> [*]
  Cancelled --> [*]
  Skipped --> [*]
```

| # | Từ | Tới | Trigger (event hoặc command ở 06) | Guard | Bên áp dụng |
|---|---|---|---|---|---|
| T1 | (không) | Pending | R5 (`TASK_CREATED`) | | Workflow Orchestrator |
| T2 | Pending | Running | Phụ thuộc cuối cùng Completed, hoặc R5 với task không phụ thuộc | Run không có cờ huỷ, không fail-fast. Hiệu ứng: tạo `AgentExecution` (E1, E2) và đông cứng policy snapshot | Workflow Orchestrator |
| T3 | Pending | Skipped | Một phụ thuộc kết thúc không Completed, hoặc run đang kết thúc (fail-fast, huỷ) | | Workflow Orchestrator |
| T4 | Running | WaitingForApproval | `APPROVAL_REQUIRED` rồi `EXECUTION_WAITING` (worker, fence hiện tại) | Execution hiện tại đang Running. Hiệu ứng: tạo `Approval` ở Pending gắn với (execution, fence), đặt timer `approval_expiry` | Workflow Orchestrator |
| T5 | WaitingForApproval | Running | Người duyệt quyết định qua API, hoặc timer `approval_expiry` (coi là từ chối) | `Approval` vẫn Pending và fence của nó bằng fence hiện tại. Hiệu ứng: `APPROVAL_GRANTED` hoặc `APPROVAL_REJECTED`, command `RESOLVE_APPROVAL` (06, đề xuất), E7 | Workflow Orchestrator |
| T6 | Running, WaitingForApproval | Retrying | Attempt kết thúc hỏng (`EXECUTION_FAILED`, hoặc `EXECUTION_COMPLETED` mà output không đạt), hoặc lease hết hạn | Luật retry ở mục 6 cho phép, còn ngân sách. Hiệu ứng: E10 hoặc E9, đặt timer `retry_backoff`; `Approval` đang mở chuyển Cancelled | Workflow Orchestrator |
| T7 | Retrying | Running | Timer `retry_backoff` nổ | Run không có cờ huỷ. Hiệu ứng: lớp infrastructure thì execution hiện tại (đã Queued) được phép dispatch; lớp framework và agent reasoning thì tạo `AgentExecution` mới (E1, E2) | Workflow Orchestrator |
| T8 | Running, WaitingForApproval | Suspended | Kết quả không rõ, không được tự retry: lease hết hạn với task không idempotent (`EXECUTION_LEASE_EXPIRED`), hoặc worker thoát bất thường sau khi đã spawn (`WORKER_EXITED`, `EXECUTION_FAILED` của daemon) với task không idempotent | Fence giữ nguyên trong trường hợp lease (ADR-0005 điểm 7). `Approval` đang mở giữ Pending | Workflow Orchestrator |
| T9 | Suspended | Running | (a) Chính daemon đó nối lại và báo execution vẫn chạy với fence hiện tại (handshake ở 06): gia hạn lease, tự động. Replay spool mang event kết thúc với fence hiện tại cũng đưa task về Running; ngay sau đó T11, T12 hoặc T6 áp như thường. (b) Người có quyền chọn "chạy lại", có audit; người đó chấp nhận rủi ro side effect lặp. Nếu execution còn sống (trường hợp lease): tăng fence, E10(c). Nếu execution đã Failed (worker đã chết, E9): tạo `AgentExecution` mới (E1, E2). (c) `TASK_REJECTED` (daemon, fence hiện tại), thường là `deadline_exceeded` cho `DISPATCH_TASK` gửi lại sau sự cố (ADR-0018 điểm 3): agent chưa chạy, nên E5(a) đưa execution về Queued và task về Running để dispatch lại, tự động, không trừ ngân sách | (a) daemon khớp `node_id`, fence khớp. (b) quyền `task.retry_suspended` (08); có audit (WB-001 §10, D36); dispatcher kiểm lại điều kiện làm hẹp quyền như E3. (c) execution đang Assigned với fence đó | (a) Task Dispatcher gia hạn lease, rồi gọi Workflow Orchestrator. (b) API Gateway gọi Workflow Orchestrator |
| T10 | Suspended | Failed | Người có quyền chọn "đánh dấu thất bại" | Quyền `task.retry_suspended` (08) và có audit (WB-001 §10, D36). Hiệu ứng: nếu execution còn sống thì đi đường huỷ (mục 5) trước khi task vào Failed | Workflow Orchestrator |
| T11 | Running, WaitingForApproval | Completed | `AgentExecution` hiện tại Completed (từ WaitingForApproval: E8 khi execution đang Waiting; `Approval` đang mở chuyển Cancelled cùng bước, như T6) | Output khớp `output_schema` của `AgentDefinition`; mọi evidence mà task bắt buộc đã ở trạng thái `stored` (07). Evidence chưa xong thì chờ, có timer `evidence_wait` | Workflow Orchestrator |
| T12 | Running, WaitingForApproval | Failed | Execution Failed mà không được retry hoặc hết ngân sách; output không đạt và hết ngân sách lớp agent reasoning; timer `evidence_wait` nổ (lỗi artifact upload, 09). Từ WaitingForApproval: `Approval` đang mở chuyển Cancelled cùng bước (mục 7: "Worker chết trong lúc chờ: `Approval` chuyển Cancelled, rồi áp luật retry"; WB-001 W2, D12) | | Workflow Orchestrator |
| T13 | Mọi trạng thái chưa cuối, trừ Pending | Cancelled | Huỷ run hoặc huỷ task (API), hoặc fail-fast | Không còn execution sống: vào ngay. Còn execution sống: đi đường huỷ, vào Cancelled khi execution tới trạng thái cuối | Workflow Orchestrator |

Mỗi chuyển ghi `WORKFLOW_TASK_STATE_CHANGED` trên stream của run (06, đề xuất). Payload có `executionId`, `attempt` và tác nhân (người, timer, event gây ra).

## 4. Máy trạng thái `AgentExecution`

Trạng thái theo goal §6: Created, Queued, Assigned, Running, Waiting, Completed, Failed, Cancelled. Mỗi attempt là một lần đi qua Queued → Assigned → Running với một `fence` và một `WorkerInstance` (glossary). Có hai loại retry:
- Retry lớp infrastructure là attempt mới của cùng `AgentExecution`. Output chưa từng có, nên vẫn là một lần chạy logic.
- Retry lớp framework và agent reasoning tạo `AgentExecution` mới. Lần chạy cũ đã có kết quả (lỗi hoặc output sai); kết quả đó giữ nguyên, có usage riêng (ĐX-05-5).

```mermaid
stateDiagram-v2
  [*] --> Created: E1
  Created --> Queued: E2 snapshot đông cứng
  Queued --> Assigned: E3 dispatch, fence++
  Assigned --> Queued: E5 bị từ chối hoặc chưa gửi
  Assigned --> Running: E4 EXECUTION_STARTED
  Running --> Waiting: E6 EXECUTION_WAITING
  Waiting --> Running: E7 approval quyết định
  Assigned --> Completed: E8
  Running --> Completed: E8
  Waiting --> Completed: E8
  Queued --> Failed: E9 policy.revoked
  Assigned --> Failed: E9
  Running --> Failed: E9
  Waiting --> Failed: E9
  Assigned --> Queued: E10 attempt mới
  Running --> Queued: E10 attempt mới
  Waiting --> Queued: E10 attempt mới
  Created --> Cancelled: E11
  Queued --> Cancelled: E11
  Assigned --> Cancelled: E11
  Running --> Cancelled: E11
  Waiting --> Cancelled: E11
  Completed --> [*]
  Failed --> [*]
  Cancelled --> [*]
```

| # | Từ | Tới | Trigger (06) | Guard | Bên áp dụng |
|---|---|---|---|---|---|
| E1 | (không) | Created | T2 hoặc T7 | | Workflow Orchestrator |
| E2 | Created | Queued | Cùng bước với E1 | Policy snapshot đã ghi (`ExecutionPolicySnapshot`, bất biến). `fence = 0`, `attempt = 0` | Workflow Orchestrator |
| E3 | Queued | Assigned | Vòng dispatcher | Task đang Running (không Retrying, Suspended, không cờ huỷ). Node phù hợp: Online; có framework và phiên bản; có hồ sơ cô lập mà snapshot đòi; chế độ credential đúng loại node; với `cli-login` thì chủ node là người submit; có xác nhận quyền project nếu `process`, và cả `container` khi nguồn là thư mục trên máy của node cá nhân (bổ sung 2026-12-25, PM, "Duyệt lần 48", 08 §4); còn capacity; không phải node vừa trả `TASK_REJECTED` cho execution này, trừ khi nó là node hợp lệ duy nhất và đã qua `retry.infrastructure.backoff.initial_ms` kể từ lần từ chối (`last_rejected_at`, ADR-0018 điểm 3); node cá nhân chỉ nhận task do chính chủ node submit, ở mọi chế độ credential (08 §4). Kiểm lại các điều kiện làm hẹp quyền mà snapshot đông cứng không thấy (SR-11): công tắc cài đặt (`WB_CLI_LOGIN_ENABLED`, `WB_API_KEY_TO_PERSONAL_NODES`, và với `api-key` khi `WB_API_KEY_RELAY_VERIFIED` tắt: người submit còn giữ `secret.write`, ADR-0016 điểm 6), người submit còn `active` và còn membership, trần isolation và credential của organization; lệch thì execution Failed `policy.revoked` (09), không chọn node. Hiệu ứng: `fence += 1`, `attempt += 1`, `node_id`, `lease_expires_at`, command `DISPATCH_TASK` (deadline = thời điểm hết lease, theo đồng hồ Postgres, 06 §7.1), `TASK_DISPATCHED` | Task Dispatcher chọn node và ghi cột lease, fence; Workflow Orchestrator ghi trạng thái trong cùng transaction |
| E4 | Assigned | Running | `EXECUTION_STARTED` (worker) | Fence hiện tại. `TASK_ACCEPTED` (daemon) chỉ gia hạn lease, không đổi trạng thái | Workflow Orchestrator |
| E5 | Assigned | Queued | (a) `TASK_REJECTED` (daemon, fence hiện tại), kể cả khi task đã Suspended (khi đó kèm T9(c)); (b) lease hết hạn trong khi command `DISPATCH_TASK` còn `pending`. `DISPATCH_TASK` đã `sent` mà chưa có biên nhận không bao giờ bị sweeper đặt `expired` khi fence còn hiện tại; nó được gửi lại cho tới khi có biên nhận (ADR-0018 điểm 3) | Cả hai là sự việc dương tính: (a) daemon nói không chạy; (b) trong cùng transaction, sweeper khoá hàng command (`FOR UPDATE`) và chỉ áp E5 nếu hàng còn `pending`, rồi đặt nó `expired`. Bên gửi outbox chỉ ghi `sent_at` bằng `UPDATE ... WHERE status = 'pending'` dưới cùng khoá đó, và commit TRƯỚC khi đẩy lên stream; không cập nhật được hàng nào thì không gửi (06 mục 7.1). Hai bên không thể cùng thắng, nên `pending` nghĩa là command chưa từng rời control plane. Guard này không dựa vào `deadline` hay đồng hồ của daemon. Không trừ ngân sách retry. Với (a), ghi `last_rejected_node_id`, `last_rejected_at`: node đó bị loại khỏi lần dispatch kế tiếp chỉ khi còn node hợp lệ khác; nếu nó là node hợp lệ duy nhất, nó được chọn lại sau `retry.infrastructure.backoff.initial_ms` (mặc định 5 s), nên một node duy nhất không làm execution kẹt ở WaitingForExecution (ADR-0018 điểm 3) | Task Dispatcher, Workflow Orchestrator |
| E6 | Running | Waiting | `EXECUTION_WAITING` (worker, `reason = approval`) | Fence hiện tại. P0 chỉ có lý do approval | Workflow Orchestrator |
| E7 | Waiting | Running | T5 | | Workflow Orchestrator |
| E8 | Assigned, Running, Waiting | Completed | `EXECUTION_COMPLETED` (worker) | Fence hiện tại; áp dụng theo luật thứ tự giữa stream (mục 4.1) | Workflow Orchestrator |
| E9 | Assigned, Running, Waiting; Queued chỉ với `policy.revoked` từ dispatcher (E3) | Failed | `EXECUTION_FAILED` (worker hoặc daemon), hoặc dispatcher thấy điều kiện làm hẹp quyền đã đổi (`policy.revoked`, lớp không retry; kéo theo T12), hoặc stream worker của chính node bị `Rejected` ở fence hiện tại (`limit.output` hoặc `policy.violation`, lớp không retry; kéo theo T12; mục 4.1, ADR-0015 điểm 10), hoặc lease hết hạn với task idempotent khi hết ngân sách infrastructure hoặc khi task ghi `lease.expired` trong `non_retryable_errors` (`lease.expired`, mục 6.2, §8; D37, PM xác nhận P-2 (a); vẫn tăng fence ngay như E10(b); kéo theo T12; WB-001 W2, D13) | Luật retry (mục 6) không cho attempt mới. Gồm: lớp khác infrastructure; hết ngân sách infrastructure; task không idempotent mà worker đã spawn (kèm T8) | Workflow Orchestrator |
| E10 | Assigned, Running, Waiting | Queued | (a) `EXECUTION_FAILED` lớp infrastructure; (b) lease hết hạn với task idempotent (`EXECUTION_LEASE_EXPIRED`); (c) T9(b) | (a) task idempotent, hoặc daemon khẳng định `worker_spawned = false`; còn ngân sách. (b) tăng fence NGAY để chặn worker cũ (ADR-0005 điểm 7). Execution chỉ được dispatch lại khi task về Running (T7) | Task Dispatcher (fence), Workflow Orchestrator (trạng thái) |
| E11 | Mọi trạng thái chưa cuối | Cancelled | Created, Queued: huỷ, áp ngay. Assigned, Running, Waiting: `EXECUTION_CANCELLED` (worker, hoặc daemon khi phải kill), hoặc timer `cancel_grace` nổ mà chưa xác nhận | Timer `cancel_grace`: tăng fence, đánh dấu `cancel_unconfirmed`, xếp `STOP_WORKER` cho node. Ngoại lệ: việc huỷ do timer `execution_timeout` gây ra (`CANCEL_EXECUTION` với `reason = timeout`) không kết thúc ở Cancelled: xác nhận của nó (worker ghi `EXECUTION_FAILED limit.wall_clock` theo 03 §8, hoặc daemon kill) áp E9 với mã `limit.wall_clock` (09), rồi T12; timer `cancel_grace` của một lần huỷ do timeout nổ mà chưa xác nhận cũng áp E9 `limit.wall_clock` (vẫn tăng fence, `cancel_unconfirmed`, `STOP_WORKER`), không phải Cancelled | Workflow Orchestrator; Task Dispatcher tăng fence |

Subagent execution (D-07, Q-13) chỉ là bản ghi:
- Bản ghi tạo từ `AGENT_DELEGATED` bằng INSERT thường, vào thẳng Running; id đã tồn tại là vi phạm giao thức, và cha phải là execution gốc của stream hoặc con đã khai trên cùng stream (ADR-0015 điểm 8). `AGENT_COMPLETED` đưa nó sang Completed hoặc Failed.
- Không qua Queued hay Assigned. Không lease, không fence riêng: event của con mang fence của attempt của parent, kiểm theo execution gốc; cột `fence` của hàng con giữ 0 (ADR-0015 điểm 3, 07 §3.5).
- Khi parent tới trạng thái cuối, mọi subagent còn Running nhận cùng trạng thái cuối, hoặc Cancelled nếu parent Completed. Chi tiết ánh xạ: 03.

### 4.1 Thứ tự giữa stream (ĐX-05-6)

Không có thứ tự toàn cục giữa các stream (ADR-0005 điểm 2). Khi worker thoát, daemon ghi event kết thúc attempt (`WORKER_EXITED`, và nếu cần `EXECUTION_FAILED`) trên stream của daemon. Event đó mang `final_worker_seq`: seq cuối cùng của stream worker mà daemon đã nhận vào spool.

Orchestrator lưu event của daemon ngay. Nhưng nó chỉ áp chuyển trạng thái khi stream của worker đã được ingest tới `final_worker_seq`. Nếu chưa tới, chuyển trạng thái được hoãn; mỗi lần ingest stream worker sẽ kiểm lại. Nhờ vậy, `EXECUTION_COMPLETED` đang trên đường không bị một `EXECUTION_FAILED` đến trước giành mất.

Trong guard, sự việc "thứ tự giữa stream đạt" nghĩa là: event không mang `finalWorkerSeq`, hoặc stream worker đã ingest tới đó, hoặc stream đó đã đóng (xem đoạn cuối mục này). Event của stream worker vì vậy luôn đạt. (WB-001 §10, D32.)
- Sự việc này là guard của E8, của E9 và E10(a) khi trigger là `EXECUTION_FAILED`, và của E11 (hoặc E9 với huỷ do timeout) khi trigger là `EXECUTION_CANCELLED`.
- Nó không là guard của timer `cancel_grace`, lease hết hạn, `policy.revoked` và `Rejected`.
- Không đạt thì chuyển trạng thái được hoãn vào `deferred_exit` (07 §3.5). Đó không phải lỗi.

Daemon chỉ tính `final_worker_seq` sau khi đã đọc stdout của worker tới EOF (04 §10): dữ liệu đã vào pipe vẫn còn sau khi worker chết. Event worker chưa kịp ghi vào pipe thì mất khi worker crash (ADR-0005 điểm 3); chúng không có seq trong spool, nên không chặn gì.

Stream worker nhận `Fenced` hoặc `Rejected` (06 §5) bị đóng: điều kiện "ingest tới `final_worker_seq`" coi là đã đạt ở seq cuối được nhận, nên chuyển trạng thái đang hoãn không treo. Với `Rejected` của chính node, ở fence hiện tại, transaction đóng stream còn áp E9 với mã không retry (`limit.output` hoặc `policy.violation`) rồi T12 (ADR-0015 điểm 10): phần đuôi bị bỏ có thể chứa event kết thúc, nên không thể chờ event nào khác.

## 5. Huỷ (AC-15)

1. Người dùng huỷ run hoặc một task qua API. Control plane kiểm quyền (08), ghi `AuditRecord`, đặt `cancel_requested_at` (run) hoặc yêu cầu huỷ task, trong một bước.
2. Áp T13 cho từng task chưa cuối của phạm vi bị huỷ, theo trạng thái của execution hiện tại:
   - Không có execution, hoặc execution ở Created hay Queued: E11 ngay, task Cancelled ngay. Task Retrying thì huỷ timer `retry_backoff`.
   - Assigned, Running, Waiting: ghi command `CANCEL_EXECUTION` (mang fence, `graceMs` = `cancel.grace_ms`, `killGraceMs` = `kill_grace`; deadline = `cancel.grace_ms` + `kill_grace` + một lease) và timer `cancel_grace` cùng hạn. `Approval` đang mở chuyển Cancelled.
3. Daemon chuyển lệnh huỷ cho worker. Adapter huỷ êm (với `claude-code`: SIGINT; quá `grace_ms` thì SIGTERM, quá thêm `kill_grace / 3` thì SIGKILL; 03 §8). Worker ghi `EXECUTION_CANCELLED`. Worker chưa thoát sau `cancel.grace_ms` + `kill_grace` (worker treo): daemon kill cả sandbox và ghi `EXECUTION_CANCELLED` trên stream của nó, kèm `final_worker_seq` (04 §12). Thứ tự ba mốc luôn là: worker tự kill agent (grace + kill_grace/3) trước daemon kill (grace + kill_grace) trước timer của control plane (grace + kill_grace + lease), ở mặc định sản xuất và ở cấu hình test.
4. E11, rồi T13. Run vào Cancelled khi task cuối cùng kết thúc (R9).
5. Timer `cancel_grace` nổ mà chưa có xác nhận (node mất kết nối, kể cả task Suspended trên node không quay lại):
   - Task Dispatcher tăng fence. Từ lúc này mọi event của worker cũ bị từ chối.
   - Execution sang Cancelled với cờ `cancel_unconfirmed`. Command `STOP_WORKER` được xếp cho node, deadline dài (mặc định 7 ngày, đề xuất), để khi daemon nối lại thì dọn worker cũ.
   - Giới hạn phải ghi rõ: worker cũ vẫn có thể gây side effect cho tới khi daemon của nó nối lại hoặc nó tự hết `timeout_ms`. Fencing chỉ chặn ghi vào platform. Biện pháp là policy mặc định chặn side effect ra ngoài (08) và egress proxy của daemon (ADR-0003).
6. Huỷ và hoàn tất đua nhau: nếu `EXECUTION_COMPLETED` tới trước `EXECUTION_CANCELLED`, execution vào Completed (trạng thái cuối thắng lần đầu). Run vẫn vào Cancelled vì có cờ huỷ.

## 6. Retry: trường của task và 4 lớp

### 6.1 Trường (ĐX-05-7, theo source §17.3)

Khai báo trong mỗi task của `WorkflowDefinition`. Giá trị đã hợp nhất với mặc định được chép vào `workflow_task.retry_policy` lúc R5 (07), nên run đang chạy không đổi khi định nghĩa đổi. Các mặc định dưới đây là đề xuất, chưa đo.

| Trường | Kiểu | Mặc định | Ứng với source §17.3 |
|---|---|---|---|
| `idempotent` | bool | `false` | hành vi khi khôi phục (ADR-0005 điểm 7) |
| `timeout_ms` | số | 3 600 000 | timeout của một attempt, gồm cả thời gian chờ duyệt |
| `retry.infrastructure.max_retries` | số | 2 | số lần tối đa, lớp hạ tầng (đếm attempt thêm) |
| `retry.framework.max_retries` | số | 1 (idempotent), 0 (không idempotent) | lớp framework (đếm `AgentExecution` thêm) |
| `retry.agent_reasoning.max_retries` | số | 0 | lớp agent reasoning |
| `retry.testing.max_retries` | số | 0 | lớp testing; P1, P0 không có lỗi thuộc lớp này |
| `retry.<lớp>.backoff` | `{initial_ms, multiplier, max_ms}` | `{5000, 2.0, 60000}`, jitter đầy đủ luôn bật | backoff |
| `retry.retryable_errors` | danh sách mã lỗi (09) | rỗng | lỗi retry được (ép) |
| `retry.non_retryable_errors` | danh sách mã lỗi | rỗng | lỗi không retry được (ép, thắng `retryable_errors`) |
| `cancel.grace_ms` | số | 30 000 | hành vi khi huỷ; P0 chỉ có "huỷ êm rồi kill" |
| `approval.timeout_ms` | số | 900 000 | hạn duyệt; quá hạn coi là từ chối |
| `required_evidence` | danh sách đường dẫn logic | rỗng | điều kiện của T11 (AP-09) |

**Giới hạn của định nghĩa** (bổ sung 2026-12-26, quyết định thay PM 13; đã dựng). Một `WorkflowDefinition` có tối đa 50 task. `maxRetries` của mỗi lớp retry tối đa 10. Vượt thì tạo định nghĩa trả 422 `input.unprocessable`; Validating kiểm lại cùng luật.

**Hạn duyệt có hiệu lực** (bổ sung 2026-12-26, WB-011 phần A). Lúc chạy chỉ một giá trị được dùng: `shell.approvalTimeoutSeconds` của policy snapshot của execution (08 §3). Timer `approval_expiry` và mọi nơi khác đọc giá trị này. `freeze` lấy số nhỏ nhất trong các giá trị của task, agent và các tầng policy (không ai đặt thì 900 giây), rồi hạ xuống tối đa `max(limits.wallClockSeconds - 1, 1)` giây. Bước này chỉ hạ, không bao giờ nâng: giá trị 0 đã đặt vẫn là 0. Nhờ vậy hạn duyệt hết trước timeout của attempt, trừ khi timeout đó từ 1 giây trở xuống. `approval.timeoutMs` trong `workflow_task.retry_policy` chỉ là bản chép từ định nghĩa: nó không biết trần của policy nên có thể lớn hơn, và không được dùng để đặt timer.

Bộ đếm theo lớp nằm ở `workflow_task.retry_counts`. Bộ đếm attempt nằm ở `agent_execution.attempt`.

### 6.2 Quyết định retry do control plane làm

Event mang `error.code`. Control plane tra mã đó trong bảng của 09 để ra một lớp và một cờ "retry được". Worker không tự chọn lớp, vì worker chạy cạnh mã không tin cậy và có thể tự đẩy mình vào vòng lặp. Sau đó áp `non_retryable_errors` rồi `retryable_errors` của task.

| Lớp | Ví dụ (bảng 09 chốt) | Hiệu ứng lên trạng thái |
|---|---|---|
| infrastructure | Worker crash, daemon mất kết nối quá lease, LLM provider unavailable trước khi agent bắt đầu | Attempt mới của cùng `AgentExecution` (E10), task T6 rồi T7. Hết ngân sách: E9, T12 |
| (riêng) artifact upload failure | `artifact.integrity`, `artifact.lost` (09 hàng 8) | Không có attempt mới: upload chạy sau `EXECUTION_COMPLETED`, mà E8 đã đưa `AgentExecution` tới Completed (trạng thái cuối, luật nền 5) và E10 không áp từ Completed. Daemon retry trong suốt ở tầng truyền tải (04 §13). Timer `evidence_wait` nổ: T12, không tự retry. Khác `evidence.missing` (agent không tạo file bắt buộc, lớp agent reasoning) |
| framework | Framework exception, adapter không parse được output của CLI | `AgentExecution` Failed (E9). Còn ngân sách: T6, tạo `AgentExecution` mới ở T7. Hết: T12 |
| agent reasoning | Output không khớp schema, thiếu evidence bắt buộc, agent bỏ cuộc (hàng bổ sung của Q-23) | Như framework |
| testing | (P1) | Như framework; P0 không phát sinh |
| không retry | Vi phạm policy (hàng bổ sung của Q-23), validation, huỷ | E9 và T12 ngay; vi phạm policy còn báo người duyệt (08, 09) |

### 6.3 Luật an toàn cho task không idempotent (ĐX-05-8)

"Không idempotent" nghĩa là chạy lại có thể lặp side effect. Vì vậy:
- Chỉ tự retry khi có sự việc dương tính rằng agent chưa từng chạy, ghi trên một stream không khoảng trống:
  - `TASK_REJECTED` của daemon.
  - `EXECUTION_FAILED` của daemon với `worker_spawned = false`.
  - Command `DISPATCH_TASK` còn `pending` lúc lease hết (E5).
  - `TASK_REJECTED (deadline_exceeded)` trả cho `DISPATCH_TASK` được gửi lại sau sự cố (ADR-0018 điểm 3; T9(c) nếu task đã Suspended).
- Việc control plane *chưa thấy* `EXECUTION_STARTED` không phải là bằng chứng, vì event có thể còn nằm trong spool hoặc đã mất theo worker.
- Worker đã spawn rồi hỏng, hoặc lease hết hạn: T8 Suspended, người quyết. Worker đã chết thì `AgentExecution` Failed (E9). Lease hết hạn thì execution giữ nguyên trạng thái và fence, chờ daemon quay lại (ADR-0005 điểm 7).
- Retry lớp framework và agent reasoning với task không idempotent phải bằng 0. Validating từ chối định nghĩa khác đi (mục 2.1).
- Output bị từ chối (`EXECUTION_COMPLETED` mà output không đạt) chứng minh agent đã chạy. Vì vậy task không idempotent đi T12, không bao giờ T6, kể cả khi ngân sách khác 0. Đây là lớp chặn thứ hai sau Validating (WB-001 §10, D33).

## 7. Cổng duyệt (AC-17)

Đúng một loại cổng trong P0 (Q-09): lệnh shell mà policy snapshot đánh dấu "cần duyệt" (08 sở hữu trường).

```mermaid
sequenceDiagram
  participant W as Worker (adapter)
  participant D as Daemon
  participant CP as Control plane
  participant U as Người duyệt (UI)
  W->>W: agent muốn chạy lệnh shell khớp "cần duyệt", adapter giữ lại và băm argv cùng cwd (03)
  W->>D: APPROVAL_REQUIRED (commandSha256), EXECUTION_WAITING (stream worker, fence f)
  D->>CP: EventBatch (đã spool, đã redact)
  CP->>CP: tx: lưu event, Approval Pending (execution, f, commandSha256), T4, E6, timer approval_expiry
  CP-->>U: SSE: run WaitingForApproval
  Note over CP: control plane restart: Approval, task, timer nằm trong DB, worker vẫn chờ, daemon spool rồi nối lại
  U->>CP: POST quyết định (grant hoặc reject, kèm commandSha256 đã hiển thị)
  CP->>CP: tx: kiểm Pending, fence == f, hash khớp, người duyệt hợp lệ (08 §2), APPROVAL_GRANTED, T5, E7, command RESOLVE_APPROVAL, AuditRecord
  CP->>D: RESOLVE_APPROVAL (fence f, commandSha256)
  D->>W: IPC: quyết định
  W->>W: grant: chạy đúng argv có hash đó. reject: báo agent tool call bị từ chối, agent tự xử lý tiếp
```

Luật:
- `Approval` gắn với (execution, fence). Quyết định cho một fence cũ bị từ chối, nên một lần duyệt không thể áp nhầm sang attempt mới.
- `Approval` gắn với đúng lệnh: `commandSha256` là SHA-256 của argv chính xác và `cwd`, do adapter tính trước khi redact. Quyết định mang hash mà UI đã hiển thị; adapter chỉ chạy argv có đúng hash đó. UI hiện lệnh đầy đủ, ký tự điều khiển và bidi bị escape; lệnh dài hơn giới hạn preview (8 KiB) thì adapter từ chối luôn, không xin duyệt (03 §6). Allowlist "không cần duyệt" so khớp argv chính xác, không theo tiền tố, và không phải ranh giới bảo mật: cấu hình repo mà agent ghi được (alias git, `npm scripts`, `.git/config`) vẫn đổi được hành vi của lệnh đã duyệt (08 §5).
- Quá `approval.timeout_ms`: timer `approval_expiry` nổ, `APPROVAL_REJECTED` với `reason = expired`.
- Thời gian chờ duyệt tính vào `timeout_ms` (đơn giản; trần đã biết: một lần duyệt lâu có thể làm attempt hết giờ). Validating đòi `approval.timeout_ms < timeout_ms`.
- Trong lúc chờ, worker vẫn sống, daemon vẫn heartbeat nên lease được gia hạn. Daemon mất kết nối quá lease thì áp luật lease (mục 8): task idempotent cho attempt mới, `Approval` chuyển Cancelled; task không idempotent sang Suspended, `Approval` giữ Pending và vẫn quyết được nếu daemon quay lại với cùng fence.
- Worker chết trong lúc chờ: `Approval` chuyển Cancelled, rồi áp luật retry.
- Bị từ chối không làm execution fail. Đó là một tool call bị từ chối; agent quyết bước tiếp, orchestrator đánh giá output như thường.
- Ai được duyệt: 08 §2. Mặc định khuyến nghị (proposed, ĐX-11): người duyệt khác người submit khi phạm vi có từ hai người giữ `approval.decide`.

Cổng duyệt ở mức workflow (một task loại "approval" giữa hai task) không thuộc P0. Bảng `Approval` và trạng thái WaitingForApproval dùng lại được cho nó. Ngoại lệ có điều kiện: nếu spike S-03a buộc chọn đường lùi B của 03 §6 (không có cổng duyệt trong luồng), AC-17 chỉ còn cách chứng minh bằng một bước duyệt trước khi dispatch; khi đó mục này phải thêm chuyển trạng thái Pending sang WaitingForApproval trước T2 (ĐX-09 trong `00-gaps.md`, PM duyệt có điều kiện 2026-12-14: chỉ khi S-03a trượt).

## 8. Lease hết hạn và mất node

Theo ADR-0005 điểm 5 đến 7, cộng hai bổ sung:
- Lease mặc định = 3 chu kỳ heartbeat = 45 s (ADR-0002 điểm 4). Heartbeat liệt kê các cặp (execution, fence); Task Dispatcher gia hạn lease của từng cặp khớp.
- Node vào trạng thái `Unreachable` (cột `execution_node.status = unreachable`, 07) sau 3 heartbeat lỡ; event ghi lại việc đó giữ tên của source là `NODE_UNAVAILABLE`, event quay lại là `NODE_AVAILABLE` (06). Trạng thái node không tự đổi trạng thái task; chỉ lease mới đổi.
- Lease hết hạn, theo trạng thái execution:

| Trạng thái execution | `idempotent = true` | `idempotent = false` |
|---|---|---|
| Assigned, command `DISPATCH_TASK` còn `pending` (khoá hàng, đặt `expired`) | E5, không trừ ngân sách | E5, không trừ ngân sách |
| Assigned (command đã gửi), Running, Waiting | `EXECUTION_LEASE_EXPIRED`, tăng fence, E10, T6 (dispatch cũ thành `expired`, không gửi lại); hết ngân sách infrastructure, hoặc task ghi `lease.expired` trong `non_retryable_errors` (WB-001 §10, D37; PM xác nhận 2026-12-15, P-2 (a): ghi đè được tôn trọng): tăng fence, E9 `lease.expired`, T12 (`decision = fail`) | `EXECUTION_LEASE_EXPIRED`, fence giữ nguyên, T8 Suspended, kể cả khi task ghi đè `lease.expired` (T8 không phải retry; attempt có thể còn chạy); `DISPATCH_TASK` chưa có biên nhận vẫn được gửi lại khi node quay lại (ADR-0018 điểm 3) |

- **Bổ sung 1: đối soát khi daemon nối lại (ADR-0018 điểm 1).**
  - Daemon báo execution với fence cũ hơn fence hiện tại: control plane gửi `STOP_WORKER`; daemon kill worker và bỏ phần spool của stream đó (ADR-0005 điểm 6).
  - Daemon báo execution với fence hiện tại: gia hạn lease; T9(a) nếu task Suspended.
  - Daemon không liệt kê một execution mà control plane nghĩ đang giao cho nó: control plane KHÔNG kết luận gì lúc `Hello`. Có thể worker đã xong trong lúc mất kết nối và `EXECUTION_COMPLETED` còn nằm trong spool, hoặc `DISPATCH_TASK` chưa từng tới daemon. Control plane ghi `reconcile_started_at = coalesce(reconcile_started_at, now())` (neo theo execution: các `Hello` sau không đặt lại), đặt lease `now() + reconcile_timeout` (mặc định 2 lease) và đặt lại như vậy mỗi khi `ackedSeq` của một stream trong `spoolStreams` tăng, không bao giờ quá `reconcile_started_at + reconcile_timeout_max` (mặc định 30 phút). `reconcile_started_at` được xoá khi có sự việc dương tính hoặc heartbeat liệt kê lại execution. Control plane chỉ hành động theo sự việc dương tính: `WORKER_EXITED` và `EXECUTION_FAILED` của boot hiện tại, `EXECUTION_FAILED` với `worker.orphaned` khi daemon có boot mới (04), event kết thúc của stream worker, hoặc `TASK_REJECTED` cho `DISPATCH_TASK` gửi lại (T9(c) nếu Suspended).
  - Nếu đã ingest mọi stream tới `lastSeq` mà `Hello` khai (`spoolStreams`), mọi `DISPATCH_TASK` gửi lại đã có biên nhận hoặc kết quả, mà vẫn không có sự việc nào cho execution đó: coi là worker đã mất. Áp đường "worker thoát bất thường", coi như worker đã spawn. Trường hợp này là lỗi của daemon và được đếm. Lease hết khi replay không còn tiến trong `reconcile_timeout`, hoặc chạm trần `reconcile_timeout_max`: luật lease thường áp. Node nối lại liên tục không giữ được lease mãi, vì neo không đặt lại.
- **Bổ sung 2: ân hạn khi control plane khởi động (ADR-0018 điểm 2).** Lúc control plane chết, không daemon nào gia hạn được lease, và daemon có thể đang chờ backoff tới `reconnect_backoff_max` (mặc định 60 s, jitter nằm trong trần). Vì vậy `startup_grace = reconnect_backoff_max + lease` (mặc định 105 s). Khi mở listener node, control plane trong một transaction đặt `lease_expires_at = greatest(lease_expires_at, now() + startup_grace)` cho mọi execution sống, và `due_at = greatest(due_at, now() + startup_grace)` cho timer `cancel_grace`, `evidence_wait`, `execution_timeout`. Sweeper node bỏ qua node chưa heartbeat trong cùng khoảng. Ân hạn nằm hết trong DB nên control plane restart lần nữa vẫn đúng. Daemon nối lại sớm thì heartbeat gia hạn như thường. Không có ân hạn này, mọi task không idempotent sẽ thành Suspended sau mỗi lần restart.
  - **Mất kết nối Postgres được xử lý như restart.** Khi một vòng nền, ingest hay heartbeat gặp lỗi kết nối DB, tiến trình đặt cờ `db_lost` trong bộ nhớ: sweeper lease, sweeper node và vòng timer dừng; ingest không ack (daemon giữ spool); `/readyz` trả 503. Lần kết nối lại thành công đầu tiên chạy đúng transaction ân hạn trên, rồi mới xoá cờ. Lý do: trong lúc mất DB không heartbeat nào ghi được và daemon có thể đã vào backoff, nên không có ân hạn thì mọi lease hết cùng lúc khi DB về. Cờ chỉ chặn hành động; tiến trình chết khi cờ đang bật thì lần khởi động sau vẫn chạy ân hạn (ADR-0018 điểm 2).

## 9. Trait `WorkflowBackend`: hợp đồng hành vi

Native Orchestration (crate `wb-workflow`) gồm định nghĩa, task graph, phụ thuộc, approval và các hàm quyết định thuần. Hàm quyết định nhận (trạng thái run và task, một tín hiệu, thời điểm hiện tại) và trả (trạng thái mới, danh sách hiệu ứng). Hiệu ứng gồm: tạo `AgentExecution`, xếp command, đặt hoặc huỷ timer, ghi event của run. Hàm này không IO, không đọc đồng hồ, không sinh số ngẫu nhiên; thời điểm và id mới đi vào qua tham số. `WorkflowBackend` lo độ bền quanh hàm đó.

Thao tác (tên hành vi, không phải chữ ký):

| Thao tác | Hành vi bắt buộc |
|---|---|
| `submit_run` | Nhận phiên bản định nghĩa, input, tác nhân, `idempotency_key`. Trả `run_id` sau khi run đã bền ở Created. Gọi lại cùng key trả cùng run |
| `signal` | Đưa một tín hiệu vào một run. Mỗi tín hiệu có `signal_id` (id của event hoặc command gây ra nó). Loại tín hiệu: thay đổi của `AgentExecution`, quyết định duyệt, yêu cầu huỷ, hành động của người trên task Suspended, evidence đã lưu, timer nổ |
| `query_run` | Trả ảnh trạng thái run và task. Với triển khai native thì đúng ngay. Với triển khai khác, độ trễ có giới hạn và được công bố |
| `recover` | Gọi lúc khởi động. Tiếp tục mọi run chưa cuối, kể cả run kẹt ở Created, Validating, Ready. Nổ timer quá hạn theo luật ân hạn ở mục 8 |

Bảo đảm (mọi triển khai):
1. **Hiệu lực đúng một lần theo `signal_id`.** Tín hiệu có thể tới nhiều lần (outbox là at-least-once). Trạng thái mới và mọi hiệu ứng của nó xảy ra đúng một lần, khoá bằng `signal_id` và `idempotency_key` của từng command.
2. **Tuần tự theo run.** Hai tín hiệu của cùng một run không bao giờ được áp song song.
3. **Bền trước khi xác nhận.** Khi `signal` trả về thành công, bước chuyển và hiệu ứng đã bền.
4. **Timer.** Timer chỉ được đặt hoặc huỷ qua hiệu ứng của một bước. Timer nổ ít nhất một lần sau `due_at`, dưới dạng tín hiệu; trùng lặp bị bảo đảm 1 khử.
5. **Read model.** `workflow_run` và `workflow_task` trong Postgres là read model cho API và UI với mọi triển khai (07).

Ngoài trait: máy trạng thái `AgentExecution`, dispatcher, lease, fence, ingest event, giao thức node. Chúng luôn nằm trong Postgres của control plane, vì fencing và dedupe cần khoá chính và transaction ở đó (ADR-0005). Chúng đưa tín hiệu vào backend.

## 10. Triển khai native trên Postgres (ADR-0004)

**Một bước = một transaction.** Native đáp ứng bảo đảm 1 và 3 bằng cách gộp vào một transaction: khoá hàng `workflow_run` (`FOR UPDATE`), đọc trạng thái, gọi hàm quyết định, ghi trạng thái mới, ghi event của run (gán seq tiếp theo của stream run), ghi command vào outbox, ghi hoặc huỷ timer, rồi commit. Native không cần bảng dedupe tín hiệu riêng, vì mỗi loại tín hiệu đã có khoá dedupe tự nhiên trong cùng transaction:
- Tín hiệu từ event: insert event theo khoá chính `(stream_id, seq)`; event trùng thì không có gì để áp.
- Timer: `fired_at` rỗng.
- Quyết định duyệt: `Approval` còn Pending.
- Yêu cầu huỷ: cờ huỷ chưa đặt.
- Command: `idempotency_key` duy nhất.

Bảo đảm 2 có từ khoá hàng run.

**Thứ tự khoá chung (ĐX-05-11, viết lại sau review theo ĐX-66, đầy đủ sau review lần 2)**: advisory lock kho evidence của organization (ADR-0033, proposed; chỉ upload và lệnh break-glass) → `event_stream` của stream nguồn (stream daemon hoặc worker đang ingest) → `workflow_run` → `app_user` → `membership` → `workflow_task` → `approval` → `agent_execution` → `worker_instance` → `evidence_artifact` → `command` → `workflow_timer` → `secret_fetch` → `execution_node` → `event_stream` của stream run hoặc stream node (bộ đếm seq, chỉ khoá ngay trước khi insert event đó) → advisory lock của audit (ADR-0010, luôn là khoá cuối cùng, ngay trước insert `audit_record`). Một transaction chỉ khoá tập con của danh sách này, luôn theo thứ tự trên; bảng không có trong danh sách không bị khoá hàng, trừ các ngoại lệ nêu ngay dưới đây (hai đường quản trị và lệnh break-glass).
- Bổ sung 2026-12-27 (WB-012 đợt hai): `app_user` rồi `membership` đứng ngay sau `workflow_run`, vì kiểm người gửi run lúc Validating và ở E3 khoá hai bảng này. Hai đường quản trị đã có khoá thêm bảng ngoài danh sách và không khoá bảng nào của run: `organization` → `app_user` → `membership` (đổi thành viên ghi `membership`; vô hiệu user dừng ở `app_user`), `enrollment_token` → `app_user` → `membership` → `execution_node` (enroll). Chúng không ngược thứ tự trên.
- Bổ sung 2026-12-27 (ADR-0033, proposed, chưa xây): lock kho evidence đứng trước mọi khoá hàng. Upload chỉ thử lấy lock (shared, mức transaction), không được thì trả `UNAVAILABLE`, không bao giờ chờ trên một kết nối của pool; có lock rồi mới khoá và đọc lại hàng `evidence_artifact`. Lệnh break-glass lấy lock độc quyền ở mức phiên, chờ tối đa 30 s, rồi trong từng transaction khoá `evidence_artifact` theo id → hàng `platform_event` theo (stream, seq) → advisory lock của audit. Chỉ lệnh break-glass khoá hàng `platform_event` và `audit_record` đã có. Ingest không lấy lock này.
- Mức cô lập: `READ COMMITTED` cho mọi transaction; tính đúng dựa vào khoá hàng tường minh, không dựa vào snapshot.
- Dispatcher chọn ứng viên bằng truy vấn không khoá (execution Queued có task Running), rồi với từng ứng viên khoá `workflow_run` → `workflow_task` → `agent_execution` theo thứ tự trên và kiểm lại guard của E3 dưới khoá; guard không còn đúng thì bỏ ứng viên. Dispatcher không bao giờ giữ khoá `agent_execution` trong lúc chờ khoá `workflow_run`.
- Sweeper lease cũng chọn không khoá, rồi khoá theo thứ tự và kiểm lại `lease_expires_at < now()` dưới khoá hàng trước khi áp luật mục 8 (heartbeat có thể vừa gia hạn).
- Vòng timer chọn timer tới hạn không khoá, rồi khoá `workflow_run` trước, sau đó mới khoá hàng `workflow_timer` (`FOR UPDATE SKIP LOCKED`) và kiểm lại `fired_at IS NULL`.
- Heartbeat gia hạn lease bằng một `UPDATE agent_execution ... WHERE id = ? AND node_id = <node của phiên> AND fence = ? AND state IN ('assigned', 'running', 'waiting')` có điều kiện (ADR-0015 điểm 1), trong transaction riêng không khoá gì khác. T9(a) (task Suspended) chạy trong một transaction riêng theo thứ tự đầy đủ.
- Gửi outbox `DISPATCH_TASK`: khoá `agent_execution` rồi `command` (ADR-0018 điểm 3). Upload xong: đặt `evidence_artifact` `stored` trong transaction riêng, rồi đưa tín hiệu "evidence đã lưu" vào run như một bước.
- Ingest kiểm lại fence dưới khoá `agent_execution` trước khi áp, và ghi `disposition` sau khi áp (06 §5 bước 6).
- Lỗi deadlock hoặc serialization của Postgres được retry cả transaction.

Các vòng lặp trong `wb-server`. Không vòng nào giữ trạng thái chỉ trong bộ nhớ; `NOTIFY` chỉ để đánh thức, có poll dự phòng mỗi giây.

| Vòng | Việc | Truy vấn chính |
|---|---|---|
| Ingest | Mỗi phiên daemon: nhận `EventBatch`, áp theo từng stream đúng thứ tự (06), mỗi event là một bước | Insert `ON CONFLICT DO NOTHING` |
| Dispatcher | Execution Queued có task Running, chọn node, E3 | Chọn không khoá, rồi khoá run, task, execution theo thứ tự và kiểm lại |
| Timer | `workflow_timer` tới hạn → tín hiệu "timer nổ" | Chọn không khoá `due_at <= now() AND fired_at IS NULL`; rồi khoá `workflow_run`, sau đó hàng timer `FOR UPDATE SKIP LOCKED` và kiểm lại `fired_at IS NULL` |
| Sweeper lease | `lease_expires_at < now()` với execution sống → luật mục 8 | index một phần trên `lease_expires_at` |
| Sweeper node | `last_heartbeat_at` quá 3 chu kỳ → `NODE_UNAVAILABLE` | |
| Gửi outbox | Mỗi phiên daemon: command `pending` của node theo thứ tự tạo. Ghi `sent_at` và commit, rồi mới đẩy lên stream. Với `DISPATCH_TASK`: cùng transaction làm mới `deadline` và lease (ADR-0018 điểm 3). Lúc phiên mở lại: gửi lại theo 06 §7.1 | `UPDATE command SET status = 'sent', sent_at = now() [, deadline = now() + lease] WHERE command_id = ? AND status = 'pending'`; 0 hàng thì không gửi |

Loại timer của P0: `retry_backoff`, `approval_expiry`, `cancel_grace` (= `cancel.grace_ms` + `kill_grace` + một lease, mục 5), `execution_timeout` (= `started_at + timeout_ms` + một chu kỳ lease; dự phòng khi worker không tự dừng ở `timeout_ms`: gửi `CANCEL_EXECUTION` với `reason = timeout`, kết quả là E9 với `limit.wall_clock`, không phải Cancelled; đồng hồ cứng của daemon ở `timeout_ms + lease + cancel.grace_ms + kill_grace` là lớp cuối, 04 §12), `evidence_wait` (mặc định 4 lease = 180 s; nổ khi node của execution đang Unreachable, có heartbeat cuối cũ hơn một chu kỳ heartbeat, hoặc đang có upload dở thì đặt lại thêm một khoảng, trần `evidence_wait_max` 24 giờ tính từ E8; sau trần thì T12 `artifact.lost`; ADR-0018 điểm 5).

Tham số thời gian của control plane (mặc định, đề xuất): `heartbeat` 15 s; `lease` 45 s (3 heartbeat); `reconnect_backoff_max` 60 s (gửi xuống daemon trong `Welcome`); `startup_grace` = `reconnect_backoff_max + lease`; `reconcile_timeout` 2 lease; `reconcile_timeout_max` 30 phút; `kill_grace` 1 heartbeat (15 s; worker gửi SIGTERM sau `cancel.grace_ms`, SIGKILL sau thêm `kill_grace / 3`; daemon kill sandbox ở `cancel.grace_ms + kill_grace`); `evidence_wait` 4 lease; `evidence_wait_max` 24 giờ; `event_ack_timeout` 30 s (daemon không nhận `EventAck` trong khoảng này thì đóng stream và nối lại theo backoff; gửi xuống daemon trong `Welcome` là `eventAckTimeoutMs`; 09 hàng 7); `retry.infrastructure.backoff.initial_ms` 5 s (cũng là thời gian chờ trước khi chọn lại node duy nhất vừa từ chối). Cấu hình ở 01 §9.1; test rút theo 10 §7.1.

**Khôi phục khi control plane khởi động lại (AC-10):**
1. Chạy migration dưới advisory lock (01 mục 10, 07).
2. Trong một transaction: đẩy `lease_expires_at` và `due_at` của các timer cần liên lạc với node tới ít nhất `now() + startup_grace` (mục 8 Bổ sung 2); rồi mở listener node.
3. `recover`: bước tiếp các run ở Created, Validating, Ready. Run ở Running không cần làm gì, vì trạng thái của chúng đã đầy đủ trong DB.
4. Vòng timer, sweeper lease và sweeper node chạy ngay; các hạn đã được đẩy ở bước 2 nên chúng không nổ trong ân hạn.
5. Mỗi daemon nối lại (06):
   - Handshake gửi mức ack của từng stream; daemon gửi lại phần spool còn lại.
   - Daemon báo các execution đang chạy; control plane đối soát theo mục 8.
   - Outbox gửi lại theo 06 §7.1: command `pending` (với `DISPATCH_TASK`, `deadline` và lease được làm mới lúc chuyển sang `sent`); `DISPATCH_TASK` `sent` chưa có biên nhận với fence hiện tại, không xét hạn; command khác `sent` chưa có biên nhận còn hạn. Daemon khử trùng theo `command_id`.
7. Mất kết nối Postgres mà tiến trình không chết: các vòng dừng, rồi chạy lại bước 2 khi DB về (mục 8 Bổ sung 2).
6. Client SSE tự nối lại, đọc lại ảnh trạng thái qua API (06).

## 11. Điểm crash phải test

Mục 10 biến mỗi dòng thành một test tự động có tiêm lỗi. "CP" là control plane.

| # | Điểm crash hoặc lỗi | Kết quả mong đợi |
|---|---|---|
| C-01 | CP chết sau khi commit E3 (outbox có `DISPATCH_TASK` còn `pending`), chết lâu hơn lease | Ân hạn khởi động đẩy lease; outbox gửi với `deadline` và lease mới (ADR-0018 điểm 3); daemon nhận dispatch, không `deadline_exceeded` oan, không E5. Nếu sweeper lease kịp khoá hàng trước (C-01b) thì E5, command `expired`, dispatch lại, không trừ ngân sách |
| C-01b | Sweeper lease và bên gửi outbox đua nhau trên cùng một command | Đúng một bên thắng: hoặc command được gửi và luật lease thường áp, hoặc E5 và command không bao giờ được gửi |
| C-02 | CP chết sau khi ghi `sent_at`, trước hoặc sau khi đẩy lên stream | Gửi lại sau restart; daemon khử trùng theo `command_id`; không có worker thứ hai |
| C-03 | Daemon chết sau khi spawn worker, trước khi `TASK_ACCEPTED` rời spool | Daemon khởi động lại (boot mới), dọn worker mồ côi (04), báo execution không còn; luật "worker mất" |
| C-04 | Worker bị SIGKILL giữa chừng (kịch bản tham chiếu) | `WORKER_EXITED` + `EXECUTION_FAILED` của daemon; idempotent thì attempt mới; không idempotent thì Suspended |
| C-05 | CP restart trong khi task WaitingForApproval (AC-17) | Approval còn Pending; duyệt sau restart thì worker chạy tiếp; không có Suspended giả |
| C-06 | Mất mạng giữa daemon và CP lâu hơn lease, task idempotent | Fence tăng, attempt mới trên node khác; khi node cũ quay lại, event của nó bị từ chối, nó nhận `STOP_WORKER` |
| C-07 | Như C-06, task không idempotent | Suspended, không dispatch lại; daemon quay lại với cùng fence thì T9(a) tự động |
| C-08 | CP restart lâu hơn lease, mọi daemon khoẻ, daemon đang ở trần backoff | Nhờ ân hạn `reconnect_backoff_max + lease`: không lease nào hết, không task nào Suspended, không fence nào tăng |
| C-09 | Gửi lại một batch event đã lưu, kể cả sau restart | Không event trùng; trùng khoá mà khác `event_id` thì ghi audit lỗi toàn vẹn |
| C-10 | `EXECUTION_FAILED` của daemon tới trước `EXECUTION_COMPLETED` đang trên đường | Chuyển trạng thái hoãn tới `final_worker_seq`; execution Completed |
| C-11 | Huỷ trong lúc node mất kết nối | `cancel_grace` nổ: tăng fence, Cancelled với `cancel_unconfirmed`, `STOP_WORKER` khi nối lại |
| C-12 | CP chết giữa Validating và Ready | `recover` bước tiếp run, không tạo task hai lần |
| C-13 | Duyệt gửi tới sau khi đã có attempt mới | Bị từ chối vì fence không khớp |
| C-14 | Task không idempotent; stream đứt ngay sau khi `DISPATCH_TASK` được ghi `sent_at`, trước khi tới daemon; sự cố dài hơn lease; chỉ có một node | T8 Suspended lúc lease hết; khi node nối lại, `DISPATCH_TASK` được gửi lại, daemon trả `TASK_REJECTED (deadline_exceeded)`, T9(c) và E5: task Running, execution Queued, dispatch lại không cần người, không trừ ngân sách; node duy nhất được chọn lại sau `retry.infrastructure.backoff.initial_ms` và execution chạy xong |
| C-15 | CP chết lâu hơn `reconnect_backoff_max`; daemon nối lại ở giây cuối của ân hạn; rồi CP restart lần hai giữa ân hạn | Không lease nào hết trong ân hạn, kể cả qua lần restart thứ hai (hạn nằm trong DB); node không nối lại trong ân hạn thì luật lease thường áp khi ân hạn hết |
| C-16 | Worker xong trong lúc mất mạng; `EXECUTION_COMPLETED` nằm trong spool; `Hello` không liệt kê execution | Không kết luận lúc `Hello`; replay mang `EXECUTION_COMPLETED`, execution Completed; không attempt mới, không Suspended |
| C-17 | Đồng hồ node nhanh 10 phút so với Postgres | Daemon bù độ lệch từ `serverTime` của `Welcome`; dispatch được nhận, không `deadline_exceeded` oan |
| C-18 | Event có `correlationId` sai trên stream daemon, kẹp giữa hai event hợp lệ của execution khác | Placeholder `quarantined` giữ seq, ack, `AuditRecord event.integrity`; event kế tiếp được áp; không `StreamRewind` lặp; cùng event đó trên stream worker: `Rejected`, daemon kill worker, `EVENTS_DISCARDED (rejected)` và `EXECUTION_FAILED (reason = rejected)`, stream đóng, execution E9 `policy.violation` rồi task T12 Failed trong cùng transaction đóng stream, không attempt mới; không có gì treo |
| C-19 | Node hợp lệ duy nhất trả `TASK_REJECTED (capacity)` | Execution về Queued; node đó không được chọn trong `retry.infrastructure.backoff.initial_ms`, rồi được chọn lại; khi có node hợp lệ thứ hai, node vừa từ chối bị bỏ qua ở lần kế tiếp |
| C-20 | Postgres mất kết nối lâu hơn lease, CP không restart, daemon vào backoff | Sweeper và timer dừng khi mất DB; khi DB về, transaction ân hạn chạy trước khi các vòng chạy lại; không lease nào hết, không fence nào tăng, không task nào Suspended, timer `cancel_grace` và `execution_timeout` không nổ sớm |
| C-21 | Daemon nối lại liên tục mỗi lease mà không bao giờ báo execution đang thiếu, không replay tiến | `reconcile_started_at` không đặt lại; lease hết sau `reconcile_timeout` kể từ lần tiến cuối, chậm nhất ở `reconcile_timeout_max`; luật lease thường áp |

## 12. Kịch bản tham chiếu

Định nghĩa `repo-analysis` v1, một task `analyze`:
- Agent `repo-analyst`, framework `claude-code`.
- `idempotent = true`: task chỉ đọc repo và ghi vào thư mục output; điều này cho phép đường crash chứng minh một attempt mới.
- `output_schema`: tóm tắt, danh sách phát hiện, đường dẫn báo cáo. `required_evidence = ["report.md"]`.
- Policy: đọc repo, ghi thư mục output, mạng chỉ tới nhà cung cấp mô hình, không có lệnh shell cần duyệt (AC-17 test riêng ở C-05).

### 12.1 Đường thành công (AC-04, AC-16)

```mermaid
sequenceDiagram
  participant UI
  participant CP as Control plane
  participant D as Daemon
  participant W as Worker
  UI->>CP: submit run (idempotency key)
  CP->>CP: R1..R5, T1, T2, E1, E2 (TASK_CREATED, WORKFLOW_*_STATE_CHANGED)
  CP->>CP: Dispatcher: E3, fence 1, DISPATCH_TASK vào outbox, TASK_DISPATCHED
  CP->>D: DISPATCH_TASK
  D->>CP: TASK_ACCEPTED (stream daemon)
  D->>W: spawn trong sandbox
  D->>CP: WORKER_STARTED (workerId, pid)
  W->>CP: EXECUTION_STARTED (qua daemon), E4
  W->>CP: AGENT_STARTED, AGENT_TOOL_CALL..., EXECUTION_PROGRESS
  W->>CP: EVIDENCE_CREATED report.md (hash)
  D->>CP: UploadArtifact report.md theo chunk, CP kiểm hash, evidence stored
  W->>CP: AGENT_COMPLETED, EXECUTION_COMPLETED (output), E8
  D->>CP: WORKER_EXITED (code 0, final_worker_seq)
  CP->>CP: T11: output khớp schema, report.md stored, task Completed, R7 run Completed
  CP-->>UI: SSE cập nhật, UI đọc kết quả, event, evidence qua API
```

Từng bước:
1. UI gửi submit. API Gateway gọi `submit_run` (R1). Run Created; `correlationId` = id của run (09 chốt).
2. Các bước nối tiếp: R2 trong một transaction, rồi R3 và R5 trong cùng một transaction (sửa 2026-12-26, WB-011; trước đó mỗi bước một transaction). Lý do: phép kiểm của R3 và snapshot của E2 phải đọc cùng các hàng; nếu tách, trần policy hoặc key có thể đổi ở giữa, mà không có đường từ Ready sang Failed. Task `analyze` Pending rồi Running (T1, T2). `AgentExecution` Created rồi Queued, kèm `ExecutionPolicySnapshot`. Sub-state: WaitingForExecution.
   Thứ tự event trên stream của run cho tới đây (chốt 2026-12-26, WB-011 11A-09). "Mỗi task" theo thứ tự task trong định nghĩa. `correlationId` của mọi event là id của run; `seq` bắt đầu từ 1, không có khoảng trống.

   | Transaction | Bước | Event |
   |---|---|---|
   | 1 | R1 | `WORKFLOW_RUN_STATE_CHANGED` tới `created` |
   | 2 | R2 | `WORKFLOW_RUN_STATE_CHANGED` tới `validating` |
   | 3 | R3 | `WORKFLOW_RUN_STATE_CHANGED` tới `ready` |
   | 3 | R5 | `WORKFLOW_RUN_STATE_CHANGED` tới `running`, chưa có sub-state |
   | 3 | R5 | `TASK_CREATED`, mỗi task một event |
   | 3 | T1 | `WORKFLOW_TASK_STATE_CHANGED` tới `pending`, mỗi task một event |
   | 3 | T2, E1, E2 | `WORKFLOW_TASK_STATE_CHANGED` tới `running`, có `executionId`, mỗi task không có phụ thuộc một event. E1 và E2 không có event riêng |
   | 3 | R6 | `WORKFLOW_RUN_STATE_CHANGED` từ `running` tới `running`, sub-state `waiting_for_execution` |

   Kiểm tra hỏng (R4): transaction 3 chỉ có một event, `WORKFLOW_RUN_STATE_CHANGED` tới `failed`.
3. Dispatcher chọn node phù hợp: E3, fence 1, attempt 1, lease 45 s, `DISPATCH_TASK` vào outbox, `TASK_DISPATCHED`.
4. Outbox ghi `sent_at`, đẩy command. Daemon khử trùng, kiểm deadline, ghi `TASK_ACCEPTED` vào stream của nó. Daemon lấy secret nếu chế độ là `api-key` (06), chuẩn bị workspace, spawn worker, rồi ghi `WORKER_STARTED` (`workerId`, `pid`) (04).
5. Worker ghi `EXECUTION_STARTED` (seq 1 của stream worker): E4. Sub-state rỗng.
6. Event của agent chảy về qua spool; control plane ack theo stream.
7. Worker ghi báo cáo vào thư mục output, ghi `EVIDENCE_CREATED`. Daemon upload; control plane kiểm hash rồi đặt evidence `stored` (07).
8. `EXECUTION_COMPLETED` mang output: E8. Orchestrator kiểm T11. Evidence chưa `stored` thì chờ, có timer `evidence_wait`.
9. T11, rồi R7. Run Completed.
10. Daemon ghi `WORKER_EXITED`, xoá workspace sau khi upload xong (04).

Kết quả còn lại khớp danh sách của source §5: id của run, task, execution, node, worker; thời lượng; framework; usage; output; structured log (09); evidence; toàn bộ event; trạng thái cuối.

### 12.2 Đường worker crash (AC-11, source §18.3)

1. Bước 1 đến 6 như trên. Tiêm lỗi: SIGKILL worker (attempt 1, fence 1) sau khi stream worker đã tới seq k.
2. Daemon thấy tiến trình thoát bất thường. Nó ghi `WORKER_EXITED` (`signal = 9`, `final_worker_seq = k`) và `EXECUTION_FAILED` (`error.code = worker.crashed`, `worker_spawned = true`, `causationId` = `WORKER_EXITED`) trên stream của daemon. Event worker chưa tới daemon thì mất; đó là đúng thiết kế.
3. Control plane lưu event. Nó chờ stream worker tới seq k (mục 4.1), rồi áp: mã lỗi thuộc lớp infrastructure (09), task idempotent, còn ngân sách (0 trên 2).
4. E10: `AgentExecution` về Queued, `retry_counts.infrastructure = 1`. T6: task Retrying, timer `retry_backoff` khoảng 5 s. Sub-state: Retrying. `WORKFLOW_TASK_STATE_CHANGED` ghi lý do.
5. Timer nổ: T7, task Running, sub-state WaitingForExecution.
6. Dispatcher chọn node phù hợp, có thể là node cũ: E3, fence 2, attempt 2, worker mới, stream mới.
7. Bước 5 đến 10 của đường thành công. Run Completed. Lịch sử giữ đủ hai stream worker. Evidence của attempt 1 đã kịp `stored` vẫn giữ, gắn `worker_instance_id` của attempt 1. Phần chưa upload bị từ chối vì fence cũ (04, 07 mục 8). T11 chỉ xét evidence của attempt cuối.

Biến thể bắt buộc test:
- (a) Crash ở cả 3 attempt: hết ngân sách, E9, T12, fail-fast, R8 run Failed.
- (b) Cùng định nghĩa với `idempotent = false`: T8, run Suspended, không dispatch lại cho tới khi có người quyết.

## 13. Spike Temporal: tiêu chí chấp nhận (ĐX-05-12)

Spike Temporal Rust SDK theo ADR-0004 điểm 4. Hạn 5 ngày làm việc. Kết quả là ghi chú go hoặc no-go trong `docs/`, không phải mã giao. Thông tin về độ ổn định của SDK lấy từ research §1; ngày 1.0.0 và chữ "stable" là **Chưa xác minh**. Spike đạt khi:
1. Có một triển khai `WorkflowBackend` sau cờ biên dịch `temporal`, ghim phiên bản `temporalio-sdk`. Không sửa hàm quyết định, máy trạng thái `AgentExecution`, dispatcher hay giao thức.
2. Cùng bộ test chấp nhận chạy qua không sửa: đường thành công, C-04, C-05, C-08, C-09, C-11.
3. Bảo đảm 1 (hiệu lực đúng một lần theo `signal_id`) vẫn đạt khi không có transaction chung với outbox. Activity ghi command phải idempotent theo `idempotency_key`. Test bằng cách giao trùng tín hiệu và chạy lại activity.
4. Hàm quyết định chạy trong workflow code mà bộ dò nondeterminism không báo lỗi. Thời gian và id đi vào qua tham số. Replay lịch sử đã ghi cho cùng kết quả. Research ghi bộ dò bỏ sót `SystemTime::now()` và `rand::random()`, nên `wb-workflow` phải có lint cấm hai hàm đó.
5. Read model `workflow_run` và `workflow_task` được cập nhật trong vòng 2 s sau mỗi bước (con số đề xuất); UI không đổi.
6. Ghi chú nêu dấu chân vận hành: dịch vụ thêm vào compose, migration của Temporal, tài nguyên, đường nâng cấp.

Spike không đạt tiêu chí 1 hoặc 3 thì trait phải sửa trước khi đóng băng; đó là mục đích của spike.

## Quyết định mở

- Run không có node phù hợp chờ ở WaitingForExecution vô hạn. Có cần hạn chờ hàng đợi (`queue_timeout_ms`) trong P0 không? Đề xuất: không, người dùng huỷ được; thêm khi có nhiều node dùng chung.
- Thời gian chờ duyệt có nên dừng đồng hồ `timeout_ms` không. P0 chọn không dừng (mục 7); xét lại khi có cổng duyệt dài.
