# 0004: Workflow backend sau abstraction `WorkflowBackend`; P0 dùng triển khai native trên PostgreSQL

Status: accepted (PM, 2026-12-14, theo câu trả lời mặc định Q-12) cho điểm 5: không có control plane nhúng, Postgres ở mọi nơi chạy control plane; proposed (chờ PM duyệt; chưa có câu trả lời duyệt trong `docs/p0/00-gaps.md`) cho điểm 1 đến 4, AD-010. Rẽ nhánh có điều kiện ở điểm 1 chuyển sang P1 (D-14, ĐX-60, PM duyệt 2026-12-14). Hợp đồng trait `WorkflowBackend` chỉ đóng băng sau spike Temporal (`docs/p0/05-workflow-state-machine-durable-execution.md` §13)
Ticket: P0 Architecture Deep Dive

## Context
- Goal §6: lớp Native Orchestration trên Durable Execution Backend; workflow không được mất khi control plane restart, daemon mất kết nối, worker crash, mạng đứt, timeout, đóng trình duyệt, framework ném lỗi; đánh giá native, Temporal, Restate sau `WorkflowBackend`. AC-10, AC-16; AP-01, AP-07; anti-pattern "state workflow trong bộ nhớ backend".
- Research §1: Temporal Rust SDK `temporalio-sdk` 1.4.0, vài API còn sau cờ `experimental`, bộ dò nondeterminism bỏ sót `SystemTime::now()` và `rand::random()`; tự cài cần thêm server Temporal. Restate: BSL 1.1, SDK 0.13 "might break", **Chưa xác minh:** SDK 0.13 với server 1.8. DBOS Rust "Pre-production". **Chưa xác minh:** ngày 1.0.0 và chữ "stable" của Temporal Rust.
- AD-007: self-hosted trước. Câu hỏi mở Q-12: chế độ local/desktop có chạy control plane trên máy dev không.

## Decision
1. Native Orchestration (định nghĩa, task graph, phụ thuộc, rẽ nhánh, approval) là crate `wb-workflow`, chỉ nói chuyện với durable execution qua trait `WorkflowBackend`. Hợp đồng chi tiết của trait ở mục 05.
2. Triển khai P0: native trên PostgreSQL. Workflow là máy trạng thái lưu tường minh (không phải workflow-as-code phát lại), nên không có yêu cầu deterministic. Mỗi bước: đọc trạng thái, tính chuyển trạng thái, ghi trạng thái mới cùng command đi ra (outbox) trong MỘT transaction. Timer là hàng có `due_at`, lấy bằng `FOR UPDATE SKIP LOCKED`. `NOTIFY` chỉ để đánh thức. Không có trạng thái workflow nào chỉ nằm trong bộ nhớ.
3. Sở hữu bảng: ADR này sở hữu `workflow_run`, `workflow_task`, `workflow_timer`. ADR-0005 sở hữu `platform_event`, `command` (outbox), cột lease và fence của `agent_execution`.
4. Triển khai thứ hai để kiểm chứng trait: spike Temporal Rust SDK, không giao trong P0. Restate và DBOS hoãn.
5. P0 bắt buộc PostgreSQL ở mọi nơi chạy control plane, kể cả máy dev (compose). Nếu PM trả lời Q-12 là có control plane nhúng: phần đổi là driver lưu trữ của triển khai native (thử trước Postgres đóng gói chạy kèm vỏ Tauri, giữ một dialect; SQLite là phương án hai, cần tách dialect trong `wb-store`). Trait `WorkflowBackend`, orchestrator và giao thức không đổi.

## Consequences
- Dễ hơn: một cơ sở dữ liệu cho domain, event và workflow; transaction chung cho trạng thái và outbox; tự cài chỉ cần Postgres; không có bẫy nondeterminism.
- Khó hơn: tự viết timer, retry, recovery; phải test tường minh từng điểm crash (giữa ghi trạng thái và gửi command). Mục 05 và 10 liệt kê điểm crash phải test.
- Local: máy dev phải chạy Postgres (compose) trong P0. Hosted: Postgres được quản lý hoặc tự cài.
- Bảo mật: không thêm dịch vụ mạng mới ngoài Postgres.
- Rollback và chuyển đổi: run đang chạy không di chuyển giữa backend; đổi backend bằng cờ cấu hình áp cho run mới, run cũ chạy hết trên backend cũ. Migration schema là file đánh số mới, không sửa file cũ.

## Alternatives
- Temporal ngay từ P0: thêm một server phải vận hành và migrate khi tự cài, API còn `experimental`, không chạy được nhúng trên máy dev; giữ làm triển khai thứ hai.
- Restate: một binary gọn nhưng giấy phép BSL và SDK chưa ổn định.
- DBOS hoặc thư viện hàng đợi Postgres có sẵn: pre-production hoặc có vẻ bỏ dở (`underway`).
- Native không có trait: rẻ nhất lúc đầu nhưng goal đòi đánh giá Temporal và Restate sau abstraction.
