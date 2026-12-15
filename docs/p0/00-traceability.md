# P0: ma trận truy vết

Cột "Mục" dùng số file trong bản đồ tài liệu của `00-overview.md` (01 = `01-system-context-deployment.md`, ..., 10 = `10-implementation-plan-acceptance-tests.md`) kèm số phần; mục in đậm là mục chịu trách nhiệm chính. Trạng thái: "đã viết" khi thiết kế đủ và có test ở mục 10; "một phần" kèm phần còn thiếu và mã trong `00-gaps.md`. Hàng không có mục phủ là một phát hiện; hiện không có hàng nào như vậy.

Cập nhật 2026-12-14, sau khi viết xong mục 01 đến 10; cập nhật lại sau review (`review-findings.md`): hàng AP và AN có tham chiếu test, DoD 13 mục. Cập nhật lần 3 (2026-12-14): PM duyệt toàn bộ nhóm (i) của ĐX, EM chấp nhận nhóm (ii) (`00-gaps.md`); "đã viết" vẫn là trạng thái thiết kế, không phải đã cài. Hàng "một phần" còn chờ spike; các điểm còn proposed của ADR-0001 đến ADR-0007 chưa được duyệt (`00-gaps.md`, mục "Chưa có câu trả lời duyệt").

## 1. Mười điều P0 phải chứng minh (goal §6)

| ID | Điều | Mục | Trạng thái |
|---|---|---|---|
| P-01 | Tạo project | **02** §6.2, §10; 07 §3.1; 10 AT-01 | đã viết |
| P-02 | Đăng ký và theo dõi node | **04** §6, §7; 01 §7; 06 §3, §4; 08 §10; 10 AT-02, AT-03 | đã viết |
| P-03 | Dispatch task tới node | **05** §4, §10; 06 §7, §8; 08 §4; 10 AT-04 | đã viết |
| P-04 | Tạo worker ephemeral | **04** §9, §11, §14; 08 §6; 10 AT-05 | đã viết |
| P-05 | Chạy agent qua framework adapter | **03** §2, §5, §11; 10 AT-06, AT-07 | đã viết |
| P-06 | Agent phối hợp subagent trong task | **03** §7, §11.3; 10 AT-08 | một phần: subagent ở chế độ `api-key` (`--bare`) và usage theo subagent chờ spike SP-02 (ĐX-49); nếu SP-02 câu 4 trượt, áp ĐX-10 (PM duyệt có điều kiện) |
| P-07 | Gửi event và kết quả về control plane | **06** §3 đến §6; 04 §10, §13; 10 AT-09, AT-13 | đã viết |
| P-08 | Khôi phục workflow khi worker hoặc daemon gián đoạn | **05** §4.1, §6, §8, §10; 09 §3; 04 §14, §15; 10 AT-03, AT-10, AT-11 | đã viết |
| P-09 | Quản lý permission và policy | **08** §2 đến §5; 02 §6.2; 10 AT-12 | đã viết |
| P-10 | Thu log, output, evidence | **09** §5 đến §7, §11; 07 §8; 04 §13; 10 AT-13, AT-14 | đã viết |

## 2. Tiêu chí chấp nhận

Cột "Xác minh" lấy từ bảng xác minh của văn bản gốc (`source-details.md` §6). Test tự động của từng AC ở mục 10 §8.

| ID | Tiêu chí | Xác minh | Mục | Trạng thái |
|---|---|---|---|---|
| AC-01 | Tạo organization, workspace, project | integration test | **02** §6.2, §10; 07 §2, §3.1; 08 §2, §11; 10 AT-01 | đã viết |
| AC-02 | Đăng ký và quản lý node | node lifecycle test | **04** §6, §7; 01 §7; 08 §2, §10; 07 §3.2; ADR-0014, ADR-0017; 10 AT-02 (SEC-36, SEC-47) | đã viết (ADR-0014 accepted, điều kiện spike SP-03: đạt trên macOS arm64, còn chạy lại trên Linux; Linux khác kết quả thì phương án lùi) |
| AC-03 | Heartbeat và reconnect | network interruption test | **04** §7, §10; 06 §6; 05 §8; ADR-0018; 10 AT-03 (C-14, C-19, C-21) | đã viết |
| AC-04 | Dispatch task tới node | end-to-end test | **05** §4, §10; 06 §7, §8; 08 §4; 10 AT-04 | đã viết |
| AC-05 | Daemon tạo worker ephemeral | process lifecycle test | **04** §9, §11, §14, §15; ADR-0009; 10 AT-05 | đã viết |
| AC-06 | Worker chạy agent qua adapter | runtime integration test | **03** §2, §5, §11; 04 §3, §4; 10 AT-06 | đã viết |
| AC-07 | Ít nhất một framework adapter | framework test | **03** §11, §13; 10 AT-07 | đã viết |
| AC-08 | Agent delegate subtask | collaboration test | **03** §7, §11.3; 07 §3.5; 10 AT-08 | một phần: đường `api-key` và usage theo subagent chờ SP-02 (ĐX-49); nếu câu 4 trượt, áp ĐX-10 (PM duyệt có điều kiện) |
| AC-09 | Event persist và dedupe | event consistency test | **06** §3, §5, §5.1, §6; 07 §3.6, §5; ADR-0005, ADR-0008, ADR-0015; 10 AT-09 (SEC-27 đến SEC-30, SEC-43, FI-25) | đã viết |
| AC-10 | Workflow sống sót sau restart platform | recovery test | **05** §8, §9, §10, §11; 09 §3; ADR-0018; 10 AT-10 (C-20, FI-08, FI-24) | đã viết |
| AC-11 | Worker crash được phát hiện và xử lý | failure injection test | **04** §14.3, §15; 05 §4.1, §6, §12.2; 09 §2, §3.2; 10 AT-11 | đã viết |
| AC-12 | Worker không vượt execution policy | security test | **08** §5 đến §9, §15; 04 §9.3 đến §9.5; ADR-0016; 10 AT-12 (SEC-34, SEC-48, SEC-49, SEC-50) | đã viết (DoD trên Linux `process` và `container` theo ĐX-62, PM duyệt; hồ sơ `process` macOS: không có cho `cli-login` (SP-01 kết cục 3, PM chấp nhận 2026-12-15), cho `api-key` chưa kiểm, chưa quyết (08 §7); nền sandbox Linux chờ SP-08) |
| AC-13 | Evidence lưu và truy xuất | artifact integration test | **07** §8; 04 §13; 06 §13; 09 §11; 10 AT-13 | đã viết |
| AC-14 | Log có correlation ID | observability test | **09** §5, §6, §7; 06 §2; 10 AT-14 | đã viết |
| AC-15 | Huỷ task an toàn | cancellation test | **05** §5; 04 §12; 09 §4; 03 §8; 10 AT-15 (FI-20, FI-22 với `kill_grace`) | đã viết |
| AC-16 | Một workflow từ submit đến report | E2E acceptance test | **10** AT-16; 02 §10; 05 §12.1; 09 §12 | đã viết |
| AC-17 (PM thêm theo Q-09) | Bước cần duyệt dừng ở Waiting for approval, sống sót qua restart | recovery test (ĐX-46, PM duyệt) | **05** §7; 08 §3, §15; 03 §6; 06 §7.2; 10 AT-17 | một phần: cơ chế duyệt trong luồng với `claude-code` chờ SP-02 câu 7; nếu trượt cả đường lùi A, áp ĐX-09 (PM duyệt có điều kiện: duyệt trước dispatch vào P0; G-26) |

## 3. Ràng buộc kiến trúc (tên đúng theo `source-details.md` §5)

| ID | Ràng buộc | Mục | Trạng thái |
|---|---|---|---|
| AP-01 | Platform owns workflow state | **05** §1, §9, §10; 02 §7; 03 §3.3; 10 AT-10, AT-11 (e), CI-02, CI-03 | đã viết |
| AP-02 | Workers are ephemeral | **04** §3, §14.4; ADR-0009; 10 AT-05 | đã viết |
| AP-03 | Daemon owns worker lifecycle | **04** §2, §11, §15; D-08; 10 AT-05, AT-11 (f), AT-15 | đã viết |
| AP-04 | Framework adapters are replaceable | **03** §2, §12; 02 §8.1; 10 AT-07, CI-09, SP-05 | một phần: bằng chứng bằng adapter thứ hai chỉ có khi spike SP-05 đạt (ĐX-52) |
| AP-05 | Events are durable and idempotent | **06** §3, §5, §6; 07 §3.6, §5; 10 AT-09, AT-03 (a) | đã viết |
| AP-06 | All execution is policy-bound | **08** §1, §3 đến §5; 10 AT-12, AT-06, AT-17 | đã viết |
| AP-07 | Workflow execution is resumable | **05** §9, §10, §11; 10 AT-10, AT-17 | đã viết |
| AP-08 | Testing engines are pluggable | **02** §8.2; 10 CI-01 (không có cạnh tới engine test) | đã viết (P0 chỉ extension point theo Q-17; chứng minh thật ở P1) |
| AP-09 | Evidence is traceable | **07** §3.7, §8; 09 §5, §11; 10 AT-13, AT-14 | đã viết |
| AP-10 | Control Plane and execution nodes are loosely coupled | **01** §5, §10; 06 §6, §9; 04 §7.3; 10 AT-02 (daemon `N-1` chạy với server `N`; daemon lệch hai `MINOR` bị từ chối), AT-03 | đã viết |

## 4. Anti-pattern

| ID | Tránh | Mục | Trạng thái |
|---|---|---|---|
| AN-01 | Agent runtime sở hữu workflow engine | **03** §3.3, §5; 05 §1; 02 §9; 10 AT-07 (không event `EXECUTION_*` kết thúc nào do adapter phát), AT-08, CI-01 | đã viết |
| AN-02 | Daemon chạy thẳng AI task | **04** §2; 02 §3; 10 CI-01, AT-05 | đã viết |
| AN-03 | State workflow trong bộ nhớ backend | **05** §1, §10; 10 AT-10 | đã viết |
| AN-04 | WebSocket là transport duy nhất | **06** §6, §13; 02 §6.3; ADR-0002, ADR-0019; 10 CI-05 | đã viết (P0 chỉ có gRPC stream; đường lùi Poll/Report bỏ khỏi P0 theo ĐX-63, PM duyệt) |
| AN-05 | Microservices quá sớm | **02** §1, §3; 01 §3; 10 CI-01 | đã viết |
| AN-06 | Trừu tượng hoá mọi framework trước khi có cái thật | **03** §12; 10 §3 (cổng G2), SP-05 | đã viết |
| AN-07 | Agent tool access không giới hạn | **08** §3, §5; 03 §6; 10 AT-12, AT-06 | đã viết |
| AN-08 | Lẫn Agent Execution với Test Execution | **02** §8.2, §9; 07 §3.5; 10 CI-01, CI-06 (a) | đã viết |

## 5. Entity (goal §6) và bảng hỗ trợ (G-08)

| Entity hoặc bảng | Mục (định nghĩa bảng; mục dùng) | Trạng thái |
|---|---|---|
| Organization | **07** §3.1; 02 §6.2, 08 §2 | đã viết |
| Workspace | **07** §3.1; 02 §6.2, 08 §2 | đã viết |
| Project | **07** §3.1; 02 §6.2, §10 | đã viết |
| ExecutionNode | **07** §3.2; 04 §6, §7; 08 §10 | đã viết |
| NodeCapability | **07** §3.2; 04 §7.2; 05 §10 | đã viết |
| AgentDefinition | **07** §3.3; 03 §3.1 | đã viết |
| AgentFramework | **07** §3.3; 03 §11.4 | đã viết |
| WorkflowDefinition | **07** §3.4; 05 §2.1, §6.1 | đã viết |
| WorkflowRun | **07** §3.4; 05 §2 | đã viết |
| WorkflowTask | **07** §3.4; 05 §3 | đã viết |
| AgentExecution | **07** §3.5; 03 §5, §7; 05 §4 | đã viết |
| WorkerInstance | **07** §3.5; 04 §11 | đã viết |
| PlatformEvent | **07** §3.6; 06 §2 đến §5 | đã viết |
| EvidenceArtifact | **07** §3.7, §8; 04 §13; 09 §11 | đã viết |
| `app_user`, `membership`, `user_session` (bảng hỗ trợ) | **07** §3.1; 08 §2, §11; ADR-0010 | đã viết |
| `enrollment_token`, `pki_ca`, `node_project_consent` (bảng hỗ trợ) | **07** §3.2; 08 §10; 04 §16 | đã viết |
| `workflow_timer`, `approval` (bảng hỗ trợ) | **07** §3.4; 05 §7, §10 | đã viết |
| `execution_policy_snapshot` (bảng hỗ trợ) | **07** §3.5; 08 §3 | đã viết |
| `event_stream`, `command` (bảng hỗ trợ) | **07** §3.6; 06 §3, §7; ADR-0008 | đã viết |
| `secret_ref`, `secret_fetch`, `audit_record` (bảng hỗ trợ) | **07** §3.7; 08 §9, §12; ADR-0010, ADR-0011, ADR-0016 | đã viết |

## 6. Workstream

| ID | Workstream | Mục thiết kế | Trạng thái |
|---|---|---|---|
| WS-01 | Core Domain và API | **02**, 07, 08 §11; 10 §2, §5 | đã viết |
| WS-02 | Agent Runtime Abstraction | **03**; 10 §2, SP-02, SP-05 | đã viết |
| WS-03 | Workflow Orchestration | **05**; 10 §2, SP-06 | đã viết |
| WS-04 | Execution Node và Daemon | **04**, 01; 10 §2 | đã viết |
| WS-05 | Ephemeral Worker Runtime | **04**, 08 §6; 10 §2, SP-01, SP-08 | đã viết |
| WS-06 | Event Protocol và Communication | **06**, 07 §3.6; 10 §2 | đã viết |
| WS-07 | Security và Permission | **08**; ADR-0010, 0011, 0014; 10 §2, §12 | đã viết |
| WS-08 | Observability và Evidence | **09**, 07 §8; 10 §2, §7 | đã viết |

Mục 10 §2 ánh xạ mỗi workstream vào crate; §5 vào mốc.

## 7. Kết quả mong đợi của kịch bản tham chiếu (`source-details.md` §5)

| Kết quả | Mục | Trạng thái |
|---|---|---|
| Workflow Run ID, Task ID, Agent Execution ID, Node ID, Worker ID | **07** §3; 06 §2; 09 §12; 10 AT-16 | đã viết |
| Thời lượng, thông tin framework, resource usage | **03** §10, §11.3; 09 §12; 10 AT-16 | đã viết (usage theo subagent chờ SP-02, ĐX-49) |
| Output cuối, evidence artifact | **03** §3.2, §8a; 07 §8; 10 AT-16 | đã viết |
| Structured log | **09** §6; 10 AT-14 | đã viết |
| Toàn bộ lịch sử event | **06** §3, §4; 07 §3.6; 10 AT-16 | đã viết |
| Workflow state cuối | **05** §2, §12.1; 10 AT-16 | đã viết |
| Đường lỗi: phát hiện thoát bất thường, event thất bại, retry policy, attempt mới trên node phù hợp nếu an toàn, workflow tiếp tục hoặc kết thúc theo policy | **05** §6, §12.2; 04 §14.3; 09 §3.2; 10 AT-11 | đã viết |

## 8. Definition of Done

DoD có 13 mục theo văn bản gốc, chép ở `source-details.md` §7 (G-25 đã đóng, review F-10). Mục 10 §10 chỉ test cho từng mục; phạm vi Linux `process` và `container` theo ĐX-62 (PM duyệt 2026-12-14).

| # | Mục DoD | Test (mục 10) | Trạng thái |
|---|---|---|---|
| 1 | User submit AI task từ Workbench | AT-16 | đã viết |
| 2 | Platform tạo durable workflow | AT-10, AT-17 | đã viết |
| 3 | Platform chọn execution node | AT-04 | đã viết |
| 4 | Daemon nhận và xác nhận task | AT-02, AT-04, AT-03 (e) | đã viết |
| 5 | Daemon tạo isolated worker | AT-05, AT-12 | đã viết (macOS `process` sau DoD, ĐX-62) |
| 6 | Worker chạy agent qua framework adapter | AT-06, AT-07 | đã viết |
| 7 | Agent dùng được authorized tools | AT-06, AT-17 | đã viết |
| 8 | Agent làm được subagent delegation cơ bản | AT-08 | một phần: đường `api-key` chờ SP-02; câu 4 trượt thì áp ĐX-10 (PM duyệt có điều kiện) |
| 9 | Execution events được ghi nhận | AT-09, AT-16 | đã viết |
| 10 | Output và evidence được lưu | AT-16, AT-13 | đã viết |
| 11 | Workflow recover được sau gián đoạn | AT-03, AT-10, AT-11 | đã viết |
| 12 | Permissions được thực thi lúc chạy | AT-12, AT-06, AT-17 | đã viết |
| 13 | Có automated tests cho đường thành công và thất bại | AT-16, AT-11 trong CI-13 | đã viết |
