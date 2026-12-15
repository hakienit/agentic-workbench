# 0005: Event store trên PostgreSQL với sequence theo từng stream, outbox cho command, execution lease và fencing token

Status: accepted (PM, 2026-12-14, theo câu trả lời mặc định Q-24, khác biệt D-01, D-02, D-08) cho điểm 1, 2 và phần bỏ `START_WORKER` của điểm 4; accepted (PM, 2026-12-15, ĐX-67) cho điểm 3, phần còn lại của điểm 4, điểm 5 đến 8, theo dạng đã sửa bởi ADR-0008, ADR-0015 và ADR-0018. Partially superseded by 0008: điểm 1 (thêm stream `node`) và điểm 6 (fencing theo loại stream); ADR-0008 accepted (PM, 2026-12-14, ĐX-18). Sau review (2026-12-14): điểm 6 được sửa và câu "dùng fence của parent" ở điểm 5 được làm rõ ở ADR-0015 (gắn node và fence, fence của execution gốc; accepted, PM, ĐX-18); đối soát khi nối lại, ân hạn khởi động và gửi lại outbox của điểm 7 chi tiết hoá ở ADR-0018 (accepted, EM, ĐX-65). Điểm 7, câu "chỉ khi daemon không quay lại hoặc báo worker đã mất thì mới chờ người quyết", có thêm một ngoại lệ tự động: `TASK_REJECTED (deadline_exceeded)` cho `DISPATCH_TASK` gửi lại ở fence hiện tại chứng minh agent chưa chạy, nên task Suspended quay lại hàng đợi (T9(c) của `docs/p0/05-workflow-state-machine-durable-execution.md`, ADR-0018 điểm 3)
Ticket: P0 Architecture Deep Dive

## Context
- Goal §6: event at-least-once, idempotent, có sequence, dedupe, bền, replay; event log bền là nguồn sự thật; tách Command (id, idempotency key, deadline, authorization) khỏi Event; không dispatch lại task không idempotent chỉ vì daemon mất kết nối; cần execution lease hoặc fencing token. AC-03, AC-09, AC-10, AC-11, AC-15; AP-05.
- Research §5 (sự kiện có nguồn): sequence Postgres có khoảng trống và cấp trước commit; outbox là at-least-once; `SKIP LOCKED` cho hàng đợi; `NOTIFY` chỉ để đánh thức; fencing token tăng nghiêm ngặt và storage từ chối token thấp hơn. **Chưa xác minh:** thứ tự hiển thị theo commit và cách `xid8`. Phương án seq/fence của research là đề xuất tổng hợp, không phải chuẩn; ADR này áp dụng nó có chủ đích.
- Văn bản gốc (`docs/p0/source-details.md` §3): `sequence` tăng đơn điệu trong phạm vi một execution; command ví dụ `DISPATCH_TASK`, `CANCEL_EXECUTION`, `START_WORKER`, `STOP_WORKER`, `UPLOAD_ARTIFACT`, `REQUEST_APPROVAL`. ADR này thu hẹp phạm vi sequence thành stream (D-01), thêm trường envelope (D-02) và bỏ `START_WORKER` khỏi command của platform (D-08); lý do ở `docs/p0/00-gaps.md`.
- "Message Transport" (component của §6) trong P0 = outbox Postgres + stream gRPC của ADR-0002; không có broker.

## Decision
1. **Stream.** Mỗi event thuộc đúng một stream có một bên ghi duy nhất: worker (một stream mỗi `WorkerInstance`, tức một attempt của một `AgentExecution`), daemon (một stream mỗi lần daemon khởi động, `boot_id`; sống qua mọi lần mất và nối lại kết nối), control plane (một stream mỗi `WorkflowRun`, gán seq trong cùng transaction với chuyển trạng thái). Subagent execution không có stream riêng: event của nó đi trên stream của worker parent.
2. **Sequence.** Bên ghi gán `seq` liên tục từ 1. Khoá chính `(stream_id, seq)`; insert `ON CONFLICT DO NOTHING` là dedupe. Trùng khoá mà khác `event_id` là lỗi toàn vẹn, ghi log và audit. Không có yêu cầu thứ tự toàn cục; bên cần đủ và đúng thứ tự (orchestrator) đọc theo từng stream.
3. **Ack và replay.** Control plane ack seq liên tục cao nhất của mỗi stream. Daemon ghi event của worker vào spool bền trên đĩa trước khi chuyển đi và chỉ xoá tới mức đã ack. Khi kết nối lại, control plane gửi mức ack của từng stream trong handshake, daemon gửi lại phần còn lại. Event worker chưa kịp giao cho daemon thì mất khi worker crash; daemon luôn phát `EXECUTION_FAILED` (kèm mã thoát, tín hiệu) trên stream của mình khi worker thoát bất thường.
4. **Command.** Bảng `command` (outbox): `command_id`, `idempotency_key` duy nhất, node đích, `agent_execution_id`, `fence`, `deadline`, authorization (người hoặc dịch vụ gây ra, tham chiếu snapshot policy). Command được tạo trong cùng transaction với chuyển trạng thái. Daemon dedupe theo `command_id` và từ chối command quá `deadline`. Kết quả của command quay về dưới dạng event.
5. **Lease.** `agent_execution` có `node_id`, `lease_expires_at`, `fence`. Dispatcher lấy `AgentExecution` Queued bằng `SKIP LOCKED`, khớp capability, tăng `fence`, đặt lease (mặc định 3 chu kỳ heartbeat, cấu hình được), phát command `DISPATCH_TASK` mang `fence`. Heartbeat của daemon liệt kê các cặp (execution, fence) nó đang chạy và gia hạn lease của chúng. Subagent execution chỉ là bản ghi: không lease, không dispatch, không fence riêng; dùng fence của parent.
6. **Fencing.** Chỉ event và command gắn với một execution mang `fence`; event của node (heartbeat, capability, capacity) không mang. Insert event có `fence` thấp hơn `fence` hiện tại của execution bị từ chối và đếm. Control plane báo daemon; daemon kill worker cũ, bỏ phần spool của stream đó và ghi số event bị bỏ vào stream của daemon.
7. **Lease hết hạn.** `WorkflowTask` khai báo `idempotent` (mặc định `false`).
   - Idempotent: tăng fence, đưa `AgentExecution` về Queued ngay; daemon cũ quay lại sẽ bị fencing chặn.
   - Không idempotent: `WorkflowTask` chuyển sang Suspended, fence giữ nguyên, không bao giờ tự dispatch lại. Nếu chính daemon đó nối lại và báo execution vẫn chạy với đúng fence hiện tại, control plane gia hạn lease và đưa `WorkflowTask` về Running tự động, có ghi event. Chỉ khi daemon không quay lại hoặc báo worker đã mất thì mới chờ người quyết.
8. Payload đã redact secret trước khi lưu (daemon redact, control plane redact lần nữa). Event không sửa, không xoá trong P0.

## Consequences
- Dễ hơn: dedupe và replay chỉ là khoá chính; không cần đồng hồ đồng bộ; một transaction cho trạng thái, event của run và command.
- Khó hơn: daemon cần spool bền; UI muốn dòng thời gian toàn cục phải gộp nhiều stream (chấp nhận có khoảng trống, không dùng làm nguồn sự thật).
- Giới hạn: fencing không che side effect bên ngoài (ví dụ `git push` do agent làm); biện pháp là luật không dispatch lại task không idempotent và policy mặc định chặn side effect ra ngoài.
- Local và hosted giống nhau.
- Rollback: bảng mới, migration đánh số mới; đổi sang broker về sau giữ nguyên envelope và khoá dedupe.

## Alternatives
- Sequence toàn cục `bigserial` làm thứ tự: có khoảng trống và lệch thứ tự commit, consumer có thể bỏ sót.
- Broker (Kafka, NATS) làm event store: thêm hạ tầng phải vận hành, sớm như microservices; anti-pattern trong goal.
- Lease không có fencing: worker "zombie" sau khi bị giao lại vẫn ghi được kết quả.
