# P0: chi tiết lấy từ văn bản gốc của PM (ChatGPT, Product Architecture v1.1 + P0 Foundation Architecture)

Nguồn: bản chia sẻ ChatGPT mà PM gửi ngày 2026-12-14, EM đọc qua Chrome. Đây là phần mà `product-goal-v1.1.md` chỉ tóm lược hoặc bỏ sót. Văn bản gốc tự ghi các contract TypeScript là "định hướng, chưa phải schema cuối cùng". Mọi chỗ khác với bản này trong tài liệu P0 phải ghi rõ là thay đổi có chủ đích.

## 1. 12 component (§9.2) và 4 boundary (§9.1)

12 component có bảng trách nhiệm: API Gateway, Project Service, Workflow Orchestrator, Task Dispatcher, Agent Registry, Policy Engine, Workflow Backend, Event Store, Message Transport, Node Daemon, Worker Runtime, Framework Adapter. Artifact Storage nằm ở boundary Durability & Communication nhưng KHÔNG có trong bảng 12. Boundary Extensibility có 4 nhóm adapter: Agent Framework, LLM Provider, Tool, Testing. Vậy "12" là đếm theo bảng trách nhiệm; Artifact Storage và 3 nhóm adapter còn lại không được đếm.

## 2. AgentExecutionInput / AgentExecutionOutput / AgentFrameworkAdapter (§10.1)

`AgentFrameworkId` = `native | langgraph | crewai | openai-agents | custom`.

- `AgentExecutionInput`: `executionId`, `taskId`, `agentDefinitionId`, `prompt`, `context: Record<string, unknown>`, `tools: ToolDefinition[]`, `permissions: Permission[]`, `timeoutMs`.
- `AgentExecutionOutput`: `executionId`, `status: completed | failed | cancelled`, `result?`, `error?: AgentError`, `usage?: ResourceUsage`.
- `AgentFrameworkAdapter`: `frameworkId`, `validate(input)`, `execute(input, context: AgentExecutionContext)`, `cancel(executionId)`, `healthCheck(): AdapterHealth`.
- Adapter chịu trách nhiệm: khởi tạo runtime riêng của framework, ánh xạ input/output, ánh xạ tool call, chuyển tiếp execution event, quản lý cancellation, chuẩn hoá lỗi, báo resource usage, tích hợp subagent. `AgentError`, `ToolDefinition`, `Permission`, `ResourceUsage`, `AgentExecutionContext`, `AdapterHealth` không được định nghĩa trong văn bản gốc.

## 3. PlatformEvent (§13.1), từ vựng event (§13.2), thứ tự (§13.3), command (§13.4)

Envelope: `eventId`, `eventType`, `schemaVersion: number`, `organizationId`, `projectId`, `workflowRunId`, `taskId`, `executionId`, `nodeId?`, `workerId?`, `sequence: number`, `occurredAt: string`, `source: { type: platform | daemon | worker | agent, id }`, `correlationId`, `causationId?`, `payload: Record<string, unknown>`.

21 event ban đầu: Node (`NODE_REGISTERED`, `NODE_HEARTBEAT`, `NODE_UNAVAILABLE`); Task (`TASK_CREATED`, `TASK_DISPATCHED`, `TASK_ACCEPTED`, `TASK_REJECTED`); Execution (`EXECUTION_STARTED`, `_PROGRESS`, `_WAITING`, `_COMPLETED`, `_FAILED`, `_CANCELLED`); Agent (`AGENT_STARTED`, `AGENT_TOOL_CALL`, `AGENT_DELEGATED`, `AGENT_COMPLETED`); Evidence (`EVIDENCE_CREATED`); Approval (`APPROVAL_REQUIRED`, `_GRANTED`, `_REJECTED`). Phải phân biệt domain event, telemetry log và message nội bộ của transport: không phải log line nào cũng là domain event.

Quy tắc thứ tự: `sequence` tăng đơn điệu TRONG PHẠM VI MỘT EXECUTION; `eventId` duy nhất; `correlationId` nối workflow, task, execution; `causationId` trỏ event hoặc command gây ra nó; event đã lưu không sửa, sửa lỗi bằng event mới.

Command ví dụ: `DISPATCH_TASK`, `CANCEL_EXECUTION`, `START_WORKER`, `STOP_WORKER`, `UPLOAD_ARTIFACT`, `REQUEST_APPROVAL`. Mỗi command có command ID, idempotency key, deadline, authorization context.

## 4. Bảng 10 loại lỗi (§17.1)

| Lỗi | Xử lý mong đợi |
|---|---|
| Platform unavailable | Workflow backend giữ state |
| Daemon disconnected | Đánh dấu node unavailable; dispatch lại task đủ điều kiện |
| Worker crash | Phát hiện và khôi phục task |
| Framework exception | Chuẩn hoá lỗi và báo cáo |
| LLM provider unavailable | Retry theo policy |
| Tool timeout | Timeout, huỷ và báo cáo |
| Event delivery failure | Lưu cục bộ và retry |
| Artifact upload failure | Giữ artifact tạm và retry |
| Duplicate event | Ingest idempotent |
| Worker orphaned | Daemon dọn dẹp hoặc đối soát |

Khôi phục (§17.2): không dispatch lại task không idempotent chỉ vì daemon mất kết nối (worker cũ có thể vẫn chạy); cần execution lease, fencing token hoặc cơ chế tương đương. Retry (§17.3): mỗi task định nghĩa số lần tối đa, backoff, timeout, lỗi retry được, lỗi không retry được, hành vi khi huỷ, hành vi khi khôi phục; phân biệt retry hạ tầng, framework, agent reasoning, testing.

## 5. AP-01 đến AP-10 (§21), kết quả mong đợi của kịch bản (§18)

AP-01 Platform owns workflow state · AP-02 Workers are ephemeral · AP-03 Daemon owns worker lifecycle · AP-04 Framework adapters are replaceable · AP-05 Events are durable and idempotent · AP-06 All execution is policy-bound · AP-07 Workflow execution is resumable · AP-08 Testing engines are pluggable · AP-09 Evidence is traceable · AP-10 Control Plane and execution nodes are loosely coupled.

Kịch bản tham chiếu phải để lại: Workflow Run ID, Task ID, Agent Execution ID, Node ID, Worker ID, thời lượng, thông tin framework, resource usage, output cuối, structured log, evidence artifact, toàn bộ lịch sử event, workflow state cuối. Đường lỗi (§18.3): daemon thấy process thoát bất thường, gửi event thất bại, backend lưu, orchestrator xác định retry policy, dispatcher chọn node phù hợp, retry nếu an toàn bằng execution attempt mới, workflow tiếp tục hoặc kết thúc theo policy.

## 6. Bảng xác minh tiêu chí chấp nhận (§20)

AC-01 integration test · AC-02 node lifecycle test · AC-03 network interruption test · AC-04 end-to-end test · AC-05 process lifecycle test · AC-06 runtime integration test · AC-07 framework test · AC-08 collaboration test · AC-09 event consistency test · AC-10 recovery test · AC-11 failure injection test · AC-12 security test · AC-13 artifact integration test · AC-14 observability test · AC-15 cancellation test · AC-16 E2E acceptance test.

## 7. Definition of Done của P0 (13 mục)

Nguồn: văn bản gốc, theo review F-10 (`review-findings.md`); thay giả định "12 mục" trước đây (G-25 đóng). Ánh xạ sang test: mục 10 §10.

1. User submit AI task từ Workbench.
2. Platform tạo durable workflow.
3. Platform chọn execution node.
4. Daemon nhận và xác nhận task.
5. Daemon tạo isolated worker.
6. Worker chạy agent qua framework adapter.
7. Agent dùng được authorized tools.
8. Agent làm được subagent delegation cơ bản.
9. Execution events được ghi nhận.
10. Output và evidence được lưu.
11. Workflow recover được sau gián đoạn.
12. Permissions được thực thi lúc chạy.
13. Có automated tests cho đường thành công và thất bại.
