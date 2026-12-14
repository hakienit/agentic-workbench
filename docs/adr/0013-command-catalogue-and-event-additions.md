# 0013: Danh mục command và event thêm so với văn bản gốc

Status: accepted (PM, 2026-12-14, ĐX-57; cùng các khác biệt D-10, D-11, D-13, D-17). Ghi chú sau review F-20: `UPLOAD_ARTIFACT` giữ tên trong danh mục nhưng không cài trong P0 (P0 có 4 payload command, `docs/p0/06-event-protocol.md` §7.2)
Ticket: P0 Architecture Deep Dive

## Context
- Source §3 (`docs/p0/source-details.md`): 21 event type; command ví dụ `DISPATCH_TASK`, `CANCEL_EXECUTION`, `START_WORKER`, `STOP_WORKER`, `UPLOAD_ARTIFACT`, `REQUEST_APPROVAL`; envelope bắt buộc `taskId`, `executionId`. Source tự ghi contract là "định hướng, chưa phải schema cuối cùng".
- D-08 (đã duyệt, Q-24) đã bỏ `START_WORKER` và giữ `STOP_WORKER`; D-02 (đã duyệt) cho `taskId`, `executionId` tuỳ chọn với event của node.
- Kịch bản tham chiếu đòi "toàn bộ lịch sử event" và "workflow state cuối" dựng lại được (source §5). Upload artifact đã duyệt đi qua daemon (Q-21). Yêu cầu duyệt đi lên từ worker, quyết định đi xuống.
- Chi tiết: `docs/p0/06-event-protocol.md` §2.1, §4, §7.2.

## Decision
1. Thêm 7 event type (D-10): `WORKFLOW_RUN_STATE_CHANGED`, `WORKFLOW_TASK_STATE_CHANGED`, `EXECUTION_LEASE_EXPIRED`, `WORKER_STARTED`, `WORKER_EXITED`, `NODE_AVAILABLE`, `EVENTS_DISCARDED`. 21 event của source giữ nguyên tên và nghĩa.
2. `UPLOAD_ARTIFACT` giữ tên, đổi vai (D-11): upload thường do daemon tự khởi động sau `EVIDENCE_CREATED`; command chỉ dùng để yêu cầu upload lại một evidence chưa `stored` hoặc sai hash.
3. `REQUEST_APPROVAL` không phải command xuống node (D-11): yêu cầu đi lên bằng event `APPROVAL_REQUIRED`; quyết định đi xuống bằng command mới `RESOLVE_APPROVAL` (`approvalId`, `approvalRequestId`, `executionId`, `fence`, `decision`, `reason`). Tên `REQUEST_APPROVAL` chỉ còn là tên hành động nội bộ của orchestrator nếu PM muốn giữ.
4. Mở rộng D-02 (D-13): ngoài `taskId`, `executionId`, các trường `workspaceId`, `projectId`, `workflowRunId` cũng tuỳ chọn với event chỉ của node; `correlationId` của event chỉ của node bằng `nodeId`. Bảng trường theo loại stream ở mục 06 §2.1.
5. Từ vựng đóng trong payload (không phải khác biệt với source vì source để payload là `Record<string, unknown>`): `TASK_REJECTED.reason`, `EXECUTION_PROGRESS.kind`, `EXECUTION_CANCELLED.confirmed`.

## Consequences
- Dễ hơn: lịch sử và trạng thái cuối dựng lại được hoàn toàn từ log; vòng đời worker (AC-05, cột Worker ID) có bản ghi; luồng duyệt có một command mang quyết định, gắn fence.
- Khó hơn: 28 payload message để giữ phiên bản; UI và tài liệu phải giải thích thêm loại event.
- Tương thích: thêm event và command trong `workbench.node.v1` là thay đổi cộng thêm; bỏ một loại về sau là `reserved` số trường và tăng `schemaVersion` (mục 06 §9).
- Dữ liệu: `platform_event.event_type`, `command.command_type` là `text` có `CHECK`; thêm hay bỏ giá trị là migration mới. Rollback: không xoá event đã lưu; loại bị bỏ chỉ ngừng phát.
- Bảo mật: `RESOLVE_APPROVAL` mang fence; daemon và worker chỉ chấp nhận quyết định khớp lời gọi đang chờ (`docs/p0/05-workflow-state-machine-durable-execution.md` §7).
- Local và hosted như nhau.

## Alternatives
- Chỉ dùng 21 event của source, suy ra trạng thái run và task từ event của execution: không ghi được quyết định của control plane (retry, Suspended, fail-fast, huỷ), nên lịch sử không đủ.
- Giữ `REQUEST_APPROVAL` là command xuống node: sai hướng; node mới là bên phát hiện cần duyệt.
- Upload luôn chờ command `UPLOAD_ARTIFACT`: thêm một vòng control plane cho mọi file, không đem lại an toàn thêm vì control plane đã kiểm fence và hash khi nhận.
