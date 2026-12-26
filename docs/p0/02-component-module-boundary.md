# 02. Component và module boundary

Phiên bản: bản nháp phase 1, 2026-12-14. Thuật ngữ theo glossary của `00-overview.md`. Quyết định nền: ADR-0001 (phần Rust accepted; phần adapter proposed), ADR-0004 (điểm 5 accepted theo Q-12, còn lại proposed), ADR-0006 (điểm 2 accepted theo Q-05, còn lại proposed), G-01.

Trạng thái được ghi tại chỗ theo cùng quy ước với `01-system-context-deployment.md`. "Đề xuất của kiến trúc sư" là quyết định mới của mục này, được liệt kê lại ở mục 11. Quy ước tham chiếu: "mục 03" (hai chữ số) là file của Deep Dive; "mục 3" là phần trong file này.

Mục này sở hữu:
- ánh xạ component vào crate và module;
- luật phụ thuộc và cách kiểm luật;
- API công khai của mỗi crate;
- danh sách route API cho UI và công cụ sinh kiểu TypeScript.

Mục này không làm:
- trường dữ liệu và bảng: `07-schema-data-ownership.md`;
- message gRPC: `06-event-protocol.md`;
- thao tác của trait `WorkflowBackend`: `05-workflow-state-machine-durable-execution.md`;
- trait `AgentFrameworkAdapter`: `03-agent-runtime-adapter-spec.md`.

## 1. Nguyên tắc cắt

- **Ba binary, không có microservice.** Có đúng ba binary backend: `wb-server`, `wb-daemon`, `wb-worker`. Trong `wb-server`, các component là module gọi nhau bằng lời gọi hàm, không qua mạng nội bộ, không qua broker. Đây là cách P0 tránh anti-pattern AN-05.
- **Luật tách crate** (`00-overview.md` mục 4): chỉ tách crate khi từ hai binary trở lên dùng, hoặc khi cần biên dịch riêng.
- **Biên của crate là công cụ kiểm luật chính.** Một crate không khai báo phụ thuộc thì không biên dịch được mã gọi sang crate kia. Các luật chỉ kiểm được trong phạm vi một crate có cách kiểm riêng, ghi ở mục 4.

## 2. Ánh xạ 12 component và Artifact Storage

| # | Component (source §1) | Boundary | Nơi ở | Chi tiết ở |
|---|---|---|---|---|
| 1 | API Gateway | Control Plane | `wb-server::api` (HTTP JSON + SSE, đăng nhập, gọi `policy` để phân quyền mỗi request) | Mục 6 dưới đây; xác thực: 08 |
| 2 | Project Service | Control Plane | `wb-server::projects` (organization, workspace, project, membership). Bảng `app_user`, `user_session` do `wb-server::api::auth` ghi (07 §4) | 07 |
| 3 | Workflow Orchestrator | Control Plane | `wb-workflow::orchestrator` (hàm quyết định), `wb-workflow::executions` (máy trạng thái `AgentExecution`, ngoài trait, ghi nhóm cột trạng thái của `agent_execution`; 05 §9) | 05 |
| 4 | Task Dispatcher | Control Plane | `wb-server::dispatcher` (lấy `AgentExecution` Queued bằng `SKIP LOCKED`, khớp capability với policy snapshot đã đông cứng lúc tạo `AgentExecution` (E2 của mục 05), lease, `fence`, ghi `DISPATCH_TASK` vào outbox; quét lease hết hạn) | ADR-0005; 05 |
| 5 | Agent Registry | Control Plane | `wb-server::agent_registry` (`AgentDefinition` có phiên bản; `AgentFramework` ghi nhận từ capability của node) | 03, 07 |
| 6 | Policy Engine | Control Plane | `wb-server::policy` (quyết định phân quyền 8 tầng; tính policy snapshot). Kiểu dữ liệu ở `wb-domain::policy` | 08 |
| 7 | Workflow Backend | Durability và Communication | `wb-workflow::backend` (trait) và `wb-workflow::native` (triển khai trên Postgres) | ADR-0004; 05 |
| 8 | Event Store | Durability và Communication | `wb-store::events` (append có dedupe `(stream_id, seq)`, kiểm `fence`, đọc theo stream); điểm ingest ở `wb-server::node_gateway` | ADR-0005; 06, 07 |
| 9 | Message Transport | Durability và Communication | `wb-store::outbox` cộng `wb-server::node_gateway` (server gRPC, relay outbox) cộng `wb-daemon::session` (client). Kiểu message ở `wb-proto`. Không có broker (ADR-0005) | 06 |
| 10 | Node Daemon | Execution Node | Binary `wb-daemon` | 04 |
| 11 | Worker Runtime | Execution Node | Binary `wb-worker` (`main`, `events`, `artifacts`) | 04 |
| 12 | Framework Adapter | Extensibility | `wb-worker::adapter` (trait, `claude_code`, `acp`) | 03 |
| (không đếm, G-01) | Artifact Storage | Durability và Communication | `wb-server::artifacts` | Mục 2.1 |

Module thêm vào danh sách của `00-overview.md` mục 4 (đề xuất của kiến trúc sư):
- `wb-workflow::orchestrator`, `wb-workflow::backend`, `wb-workflow::native`, `wb-workflow::executions`;
- `wb-server::secrets`: mã hoá và giải mã API key và token git bằng khoá chủ (ADR-0007), trả giá trị cho daemon theo luật ở `01-system-context-deployment.md` mục 5.2;
- `wb-server::node_gateway::pki`: CA nội bộ, ký CSR (mục 08 chốt nội dung);
- `wb-server::api::auth`: đăng nhập, session (mục 08 chốt nội dung);
- trong `wb-store`: một module cho mỗi nhóm bảng (`events`, `outbox`, `workflow`, `executions`, `nodes`, `projects`, `audit`, ...). Mục 07 chốt danh sách bảng và bên ghi duy nhất của từng bảng.

### 2.1 Artifact Storage

`wb-server::artifacts` lưu nội dung theo hash vào `WB_ARTIFACT_DIR` (`01-system-context-deployment.md` mục 9.1). Metadata của `EvidenceArtifact` thuộc `wb-store` (mục 07).

API của module chỉ có ba hàm, theo tinh thần (chữ ký cuối do ticket triển khai viết):
- `put(stream) -> ContentHash`: kiểm hash khi ghi xong;
- `open(ContentHash) -> stream`;
- `exists(ContentHash)`.

P0 không có trait cho Artifact Storage, vì chỉ có một triển khai. Khi thêm kho object, trait được rút ra từ đúng ba hàm này; nơi gọi không đổi.

Đường upload từ worker lên: đã duyệt (Q-21, 2026-12-14). Worker ghi file vào workspace, daemon upload theo chunk trên kết nối mTLS, `node_gateway` nhận rồi gọi `artifacts::put`. Đường đi: mục 04; RPC: mục 06.

## 3. Crate và luật phụ thuộc

```mermaid
flowchart BT
  domain[wb-domain]
  proto[wb-proto] --> domain
  store[wb-store] --> domain
  workflow[wb-workflow] --> domain
  workflow --> store
  server[wb-server bin] --> domain
  server --> proto
  server --> store
  server --> workflow
  daemon[wb-daemon bin] --> domain
  daemon --> proto
  worker[wb-worker bin] --> domain
  worker --> proto
```

Crate Tauri trong `apps/desktop` không phụ thuộc crate backend nào.

Ma trận phụ thuộc. "Có" là được phép. "CẤM" là cạnh bị cấm có chủ đích. Ô trống là không cần và cũng không được thêm khi chưa sửa mục này.

| Từ \ Tới | wb-domain | wb-proto | wb-store | wb-workflow | wb-server | wb-daemon | wb-worker |
|---|---|---|---|---|---|---|---|
| wb-domain | | CẤM | CẤM | CẤM | CẤM | CẤM | CẤM |
| wb-proto | Có | | CẤM | CẤM | CẤM | CẤM | CẤM |
| wb-store | Có | CẤM | | CẤM | CẤM | CẤM | CẤM |
| wb-workflow | Có | CẤM | Có (chỉ module `native` và `executions`) | | CẤM | CẤM | CẤM |
| wb-server | Có | Có | Có | Có | | CẤM | CẤM |
| wb-daemon | Có | Có | CẤM | CẤM | CẤM | | CẤM |
| wb-worker | Có | Có | CẤM | CẤM | CẤM | CẤM | |
| Tauri (`apps/desktop`) | CẤM | CẤM | CẤM | CẤM | CẤM | CẤM | CẤM |

Lý do của các cạnh cấm:
- `wb-domain` không IO. Nó không phụ thuộc runtime async, thư viện DB hay gRPC, nên test được không cần hạ tầng.
- `wb-store` không biết `wb-proto`: kho lưu trữ độc lập với wire format. `node_gateway` chuyển message proto sang kiểu domain trước khi gọi `wb-store`.
- `wb-workflow` không biết `wb-proto`: orchestrator không biết node và transport. Nó chỉ ghi command vào outbox qua `WorkflowBackend`.
- `wb-daemon` và `wb-worker` không có `wb-store`, `wb-workflow`. Node không có quyền truy cập DB, không chứa logic workflow (AP-01, AP-10). Hệ quả vận hành: credential Postgres chỉ có trên máy control plane.
- `wb-daemon` không phụ thuộc `wb-worker`. Daemon không liên kết mã adapter, nên không thể chạy AI task trong tiến trình của mình (AN-02). Daemon spawn worker bằng đường dẫn binary (`01-system-context-deployment.md` mục 3).
- Tauri là client HTTP thuần (`01-system-context-deployment.md` mục 6.2).

Thư viện bên thứ ba có cùng luật (đề xuất của kiến trúc sư):
- Chỉ `wb-store` phụ thuộc thư viện truy cập Postgres.
- Chỉ `wb-proto`, `wb-server` và `wb-daemon` phụ thuộc `tonic`. Mã service gRPC trong `wb-proto` nằm sau cargo feature `grpc`; `wb-worker` không bật feature này, nên chỉ nhận kiểu message (prost) cho IPC, không nhận `tonic` kể cả gián tiếp.
- Chỉ `wb-server` phụ thuộc framework HTTP.
- `wb-worker` không phụ thuộc client HTTP: mọi mạng của agent do tiến trình agent tự làm, qua egress proxy.
- Bổ sung 2026-12-25 (WB-010 phần C, ADR-0029): `wb-domain` giữ bộ lọc seccomp dùng chung (`seccomp.rs`), chỉ trên Linux và sau cargo feature `seccomp`, mặc định tắt. Hàm này không IO và không gọi hệ thống; nơi gọi tự cài kết quả. Chỉ `wb-daemon` và `wb-worker` (và test) bật feature; `wb-server` không bật, nên không nhận `seccompiler`. Crate mới, chỉ cho Linux: `seccompiler` và `libc` (`wb-domain` sau feature, `wb-daemon`, `wb-worker`), `landlock` (chỉ `wb-daemon`).
- Bổ sung 2026-12-25 (WB-010 phần D, ADR-0003 điểm 4): chỉ `wb-daemon` phụ thuộc `bollard`, chỉ trên Linux, không bật TLS. Trong `wb-daemon`, chỉ module `container/` gọi runtime. Không có binary mới: launcher của container là một chế độ nội bộ của `wb-daemon`.
- Bổ sung 2026-12-25 (WB-010, file mà git bỏ qua, ADR-0030; trạng thái ở `docs/specs/WB-010.md`): chỉ `wb-daemon` phụ thuộc `gix-ignore`, ghim đúng phiên bản. Trong `wb-daemon`, chỉ module `ignored.rs` gọi crate này, và chỉ qua hai hàm; module này không khởi động chương trình nào.

## 4. Cách kiểm luật

| Luật | Kiểm bằng |
|---|---|
| Ma trận mục 3, cả crate nội bộ lẫn thư viện bên thứ ba ở cuối mục 3 | Một check CI đọc `cargo metadata` và so với danh sách cạnh được phép. Cạnh lạ thì fail. `10-implementation-plan-acceptance-tests.md` đưa check này vào bộ test |
| Trong `wb-workflow`, chỉ module `native` và `executions` dùng `wb-store` | Module `native` là `pub(crate)`, chỉ lộ ra hàm dựng trả `impl WorkflowBackend`. Module `executions` chứa máy trạng thái `AgentExecution`, nằm ngoài trait (05 §9) nên không thay khi đổi backend (tiêu chí 1 của spike Temporal vẫn giữ). Check CI: `use wb_store` chỉ được xuất hiện dưới `native/` và `executions/` |
| Trong `wb-server`, chỉ `api` nói HTTP, chỉ `node_gateway` nói gRPC | Check CI: import `axum` chỉ dưới `api/`; import `tonic` và `wb_proto` chỉ dưới `node_gateway/` |
| Chỉ orchestrator đổi trạng thái `WorkflowRun` và `WorkflowTask` | Hàm ghi các bảng đó trong `wb-store::workflow` chỉ được gọi từ `wb-workflow::native` (check CI). Bên ghi duy nhất của từng bảng: mục 07 |
| Không gì ngoài `wb-worker::adapter` rẽ nhánh theo giá trị `frameworkId` | Check CI: không có literal `frameworkId` đã biết (`"claude-code"`, `"codex"`, ...) ngoài `wb-worker/src/adapter/` và thư mục test |

Các check CI dạng grep là đề xuất của kiến trúc sư. Chúng rẻ và thô; nếu quá nhiễu thì thay bằng lint.

## 5. API công khai của từng crate

- **`wb-domain`**
  - ID dạng newtype cho mọi entity.
  - Struct của 14 entity và bảng hỗ trợ (trường: mục 07).
  - Ba máy trạng thái dưới dạng enum cộng hàm chuyển trạng thái thuần, trả `Result` (bảng chuyển: mục 05).
  - Kiểu `PlatformEvent` phía domain, kiểu `Command`.
  - Lớp lỗi (mục 09). `PolicySnapshot` (schema: mục 08).
  - Kiểu giá trị `NodeKind` (`personal | shared`), `IsolationProfile` (`process | container`), `CredentialMode` (`cli-login | api-key`).
  - `AgentFrameworkId` là newtype chuỗi đã kiểm định dạng, không phải enum đóng. Thêm framework không phải sửa `wb-domain` (mục 8.1).
- **`wb-proto`**
  - Mã sinh từ `proto/`: package kênh node (service gRPC, mục 06) và package IPC giữa daemon và worker. Nội dung IPC: mục 04.
  - `build.rs` (theo SP-03): sinh mã với `build_transport(false)`, vì RPC `Connect` va chạm với hàm `connect(dst)` mà `tonic-build` sinh khi bật transport (06 §13). Cũng xuất `FileDescriptorSet` nhúng vào binary để `node_gateway` sinh allowlist theo method (08 §10). Biên dịch proto bằng `protox` (thuần Rust, không cần `protoc`), như SP-03; WB-001 OQ-12 đã chọn `protox`.
  - Hàm chuyển đổi giữa proto và `wb-domain` là các hàm tự do của module `convert` (`event_from_proto`, `command_to_proto`, ...; hợp đồng 2.10 của `docs/specs/WB-001-tasks.md`), không phải `TryFrom`. Không có gì khác.
  - Đặt IPC ở đây vì cả `wb-daemon` lẫn `wb-worker` dùng nó (đề xuất của kiến trúc sư).
- **`wb-store`**
  - `Store` (pool kết nối) và `Tx` (một transaction). Mỗi nhóm bảng lộ hàm nhận `&mut Tx`, nên một bước chuyển trạng thái ghi được trạng thái, event của run và command trong một transaction (ADR-0004 điểm 2, ADR-0005 điểm 4).
  - `migrate()`: chạy migration đánh số, chỉ tiến, dưới advisory lock.
  - Không lộ kiểu của thư viện DB ra ngoài crate.
- **`wb-workflow`**
  - Trait `WorkflowBackend` (thao tác: mục 05).
  - `Orchestrator`, với các lối vào theo tinh thần: submit run, nhận event đã lưu, huỷ, duyệt hoặc từ chối, quyết định cho task Suspended.
  - Hàm dựng triển khai native.
  - Spike Temporal sau cargo feature `temporal-spike`: tắt mặc định, không có trong bản phát hành (ADR-0004 điểm 4).
- **`wb-server`, `wb-daemon`, `wb-worker`**: binary, không có API thư viện. Bề mặt công khai của chúng là:
  - route HTTP (mục 6) và service gRPC (mục 06);
  - dòng lệnh: `wb-server` có `serve`, `admin create`, `openapi`, `migrate`, `--version` (lệnh và cách nhập mật khẩu: 01 §9.1, WB-003 T-5) (role chủ sở hữu, `WB_MIGRATION_DATABASE_URL`, 01 §9.1); `wb-daemon` có `enroll` và `run`; `wb-worker` có `--capabilities`, các cờ khác do mục 04 chốt;
  - file cấu hình (`01-system-context-deployment.md` mục 9).

Trong `wb-server`, các module phụ thuộc nhau như sau:
- `api` gọi `projects`, `agent_registry`, `policy`, `artifacts`, `secrets`, `node_gateway` (quản lý node) và `wb_workflow::Orchestrator`. `api` không chứa SQL.
- `node_gateway` gọi `wb-store` (ingest event, relay outbox, node), `Orchestrator` (báo event đã lưu), `secrets`, `artifacts`.
- `dispatcher` gọi `wb-store` (lấy và giao `AgentExecution`, đọc policy snapshot đã đông cứng, outbox) và `Orchestrator`. Snapshot do `policy` tính khi `Orchestrator` tạo `AgentExecution` (E2), không phải lúc dispatch (mục 08 §3). Khi quét thấy lease hết hạn, `dispatcher` không tự đổi trạng thái `WorkflowTask`; nó báo `Orchestrator`, và `Orchestrator` quyết Queued lại hay Suspended (ADR-0005 điểm 7).
- Bên ghi cột của `AgentExecution` (07 §4): nhóm trạng thái do `wb-workflow::executions`; nhóm lease và `fence` do `dispatcher`.
- Không module nào giữ trạng thái workflow trong bộ nhớ. Bộ nhớ chỉ chứa cache dựng lại được từ DB và danh sách phiên stream đang mở (AN-03).

Ranh giới transaction giữa ingest event và chuyển trạng thái: mục 05 và 06 chốt.

## 6. API cho UI (mục này sở hữu)

### 6.1 Quy ước

- Prefix `/api/v1`. Thân request và response là JSON. Chỉ thêm trường, không đổi nghĩa trong cùng `v1`.
- Lỗi có dạng `{ "error": { "code": string, "message": string, "field"?: string } }`. Mã HTTP dùng: 400 (dữ liệu sai), 401 (chưa đăng nhập), 403 (không có quyền), 404 (không có hoặc không được thấy), 409 (chuyển trạng thái không hợp lệ, hoặc `Idempotency-Key` trùng mà thân request khác).
- Bổ sung từ WB-003 (T-15, PM duyệt 2026-12-15; thay đổi cộng thêm của C5 theo `docs/p0/contracts/change-procedure.md`):
  - Mã HTTP thêm: 409 cũng cho giá trị duy nhất bị trùng (slug, email) và cho luật "không gỡ `admin` cuối cùng của organization" (08 §2); 413 (thân quá giới hạn); 415 (thân không phải `application/json`; chỉ kiểm khi request có thân); 421 (`Host` không được chấp nhận, 08 §11); 429 (quá giới hạn đăng nhập, kèm `Retry-After`); 500 (lỗi bên trong, không có chi tiết); 503 (`/readyz` chưa sẵn sàng, 09 §9). Đăng nhập sai trả 401. Ma trận mã theo từng route: hợp đồng 2.9 của `docs/specs/WB-003-tasks.md`.
  - `code` của lỗi HTTP là một tập riêng, ngoài danh mục `ErrorCode` của mục 09 (danh mục đó gắn lớp retry cho lỗi tầng thực thi): `input.invalid` (400, có `field` khi biết trường), `auth.unauthenticated` (401), `auth.forbidden` (403), `request.origin_mismatch` (403 do `Origin`), `not_found` (404), `conflict.duplicate` (409, `field` là trường trùng), `conflict.last_admin` (409), `request.too_large` (413), `request.unsupported_media_type` (415), `request.misdirected` (421), `rate.limited` (429), `internal.error` (500), `service.not_ready` (503). Thêm mã là cộng thêm; đổi nghĩa một mã thì không.
  - Bổ sung 2026-12-26 (WB-011 phần A, đã dựng, chưa nghiệm thu; mục 9 của `docs/p0/contracts/change-procedure.md`): mã HTTP 422 với `code` `input.unprocessable`, có `field`, khi thân request đúng hình dạng nhưng nội dung không dùng được (định nghĩa có chu trình, `task_key` trùng, agent không có trong project). Thân sai hình dạng vẫn là 400 `input.invalid`. Chỉ khai báo cho route tạo `AgentDefinition` và `WorkflowDefinition`.
  - Bổ sung 2026-12-26 (quyết định thay PM 13), mọi route có thân request: thân phải là một đối tượng JSON; mảng hay giá trị khác ở mức ngoài cùng trả 400 `input.invalid`. Bên trong `defaultPolicy` của agent và `spec` của workflow, chỗ phải là đối tượng mà gửi mảng thì trả 422 `input.unprocessable`. `promptTemplate` tối đa 32 KiB (32768 byte), dài hơn thì trả 400 `input.invalid`.
  - `request_id` chỉ đi trong header `X-Request-Id` của mọi response, không trong body lỗi: body lỗi phải giống hệt nhau giữa các lần đăng nhập sai (WB-003 3A-15), nên không mang giá trị riêng mỗi request (09 §5 sửa theo, 2026-12-15).
- Danh sách phân trang bằng cursor: `?cursor=&limit=`, response trả `nextCursor`.
- Request ghi có thể gây trùng (submit run) bắt buộc có header `Idempotency-Key`.
- Mọi route sau đăng nhập, trừ `/auth/login` và hai route health. Phân quyền do `policy` quyết cho mỗi request.
- Route chỉ có id đối tượng: scope lấy từ hàng đã lưu của đối tượng, không từ request; người gọi không có `scope.read` ở scope đó nhận 404, không phải 403. Route danh sách lọc theo membership trong truy vấn (08 §2).
- Mọi handler HTTP nằm trong `api` (luật ở mục 4). Cột "Module" dưới đây là module mà handler gọi tới, không phải nơi đặt handler.
- Mỗi route khai báo đúng một quyền theo bảng quyền của mục 08; mặc định từ chối. Ánh xạ route sang tên quyền thuộc mục 08.
- Cột "Tầng" nêu tầng nào trong 8 tầng được kiểm. "cài đặt" (cả cài đặt control plane) và "người dùng" (bất kỳ người đã đăng nhập) nằm trên 8 tầng; mục 08 định nghĩa hai mức này, vai trò và hành động chi tiết.
- Trường của từng thân request: mục 07 và các mục sở hữu entity. Bảng dưới đây chỉ chốt route.

### 6.2 Route

Cột "Quyền" chép từ bảng luật route của `08-security-sandbox.md` §2; nếu hai bảng lệch nhau thì mục 08 thắng và bảng này được sửa theo. Test liệt kê route (SEC-23 của mục 08) đọc cột này.

Trong mô tả OpenAPI (C5, `crates/wb-server/openapi.json`; bảng route nằm trong Rust tại `crates/wb-server/src/api/routes.rs`), cột này thành extension `x-permission` với đúng một nhãn, cộng `x-permission-condition` (văn bản tự do) cho hàng có điều kiện thêm. Bốn nhãn cho luật không phải quyền: `public` ("công khai"), `authenticated` ("người dùng"), `node.owner` ("chỉ chủ node"), `metrics.bearer` (bearer token của `/metrics`). Định nghĩa và bảy điều kiện: 08 §2. Hàng có `{scope}` được tách thành ba path `organizations`, `workspaces`, `projects`, giữ `{id}`; 66 route (`docs/specs/WB-001-tasks.md` §2.16), thêm `POST /me/password` từ WB-003 (PM-4 (a), 2026-12-15) thành 67, và `PUT /nodes/{nodeId}/rootful-runtime` từ WB-012 (2026-12-26, đã dựng, chưa nghiệm thu) thành 68; thay đổi cộng thêm ghi ở `docs/p0/contracts/change-procedure.md`.

| Method và path | Module | Tầng | Quyền (08 §2) | Phục vụ |
|---|---|---|---|---|
| `POST /auth/login` | `api::auth` | không có | công khai, giới hạn tần suất | Q-22 |
| `POST /auth/logout`, `GET /me` | `api::auth` | người dùng | người dùng | Q-22 |
| `POST /me/password` | `api::auth` | người dùng | người dùng; cần mật khẩu hiện tại; thu hồi mọi session của người đó (08 §2, §11) | WB-003 PM-4 (a) |
| `GET /organizations` | `projects` | người dùng | người dùng, lọc theo membership | AC-01 |
| `POST /organizations` | `projects` | cài đặt | `org.create` | AC-01 |
| `GET /organizations/{orgId}/workspaces` | `projects` | organization | `scope.read` | AC-01 |
| `POST /organizations/{orgId}/workspaces` | `projects` | organization | `org.manage` | AC-01 |
| `GET /workspaces/{wsId}/projects`, `GET /projects/{projectId}` | `projects` | workspace, project | `scope.read` | AC-01, P-01 |
| `POST /workspaces/{wsId}/projects` | `projects` | workspace | `project.create` | AC-01, P-01 |
| `GET, POST /users` | `api::auth` | cài đặt | `user.manage` | Q-22 |
| `POST /users/{userId}/disable`, `POST /users/{userId}/reset-password` | `api::auth` | cài đặt | `user.manage` (thu hồi mọi session của người đó) | Q-22, 08 §11 |
| `GET /{scope}/{id}/members` với `scope` là `organizations`, `workspaces` hoặc `projects` | `projects` | tầng tương ứng | `scope.read` | Quyền 8 tầng |
| `PUT, DELETE /{scope}/{id}/members/{userId}` | `projects` | tầng tương ứng | `member.manage` | Quyền 8 tầng |
| `POST /node-enrollments` | `node_gateway` | người dùng (`personal`), cài đặt (`shared`) | `node.enroll_personal` (loại `personal`, chủ = người gọi) hoặc `node.enroll_shared`; token đăng ký lại chỉ chủ node hoặc admin cài đặt (ADR-0017). Luôn cần `scope.read` ở scope của token; không thấy scope hoặc node thì 404 (08 §2, WB-008) | AC-02 |
| `POST /nodes/{nodeId}/activate` | `node_gateway` | cài đặt | `node.enroll_shared` (chỉ node `shared` ở `pending` có `enrolled_at`; body `pubkeySha256` phải khớp) | AC-02, ADR-0017 |
| `GET /nodes`, `GET /nodes/{nodeId}` | `node_gateway` | organization, node | `node.read`; hoặc là chủ của node `personal` (08 §2, 2026-12-22) | AC-02, AC-03 |
| `POST /nodes/{nodeId}/disable` | `node_gateway` | node | chủ node hoặc `node.revoke` (ghi `disabled_by`) | AC-02 |
| `POST /nodes/{nodeId}/enable` | `node_gateway` | node | `node.revoke`; chủ node chỉ khi `disabled_by` là chủ node | AC-02, ADR-0017 điểm 7 |
| `PUT /nodes/{nodeId}/rootful-runtime` (WB-012; đã dựng, chưa nghiệm thu) | `node_gateway` | cài đặt | `node.enroll_shared`; đặt hoặc gỡ chấp nhận runtime rootful của node (08 §6.4) | AC-12 |
| `GET /nodes/{nodeId}/trust-grants` | `node_gateway` | node | chỉ chủ node | Bản chiếu chỉ đọc của xác nhận quyền local mà daemon báo qua capability. Tạo và thu hồi chỉ bằng `wb-daemon grant` tại máy node (mục 04 §16); control plane không có route ghi |
| `GET /agent-frameworks` | `agent_registry` | organization | người dùng | AC-07 |
| `GET /projects/{projectId}/agent-definitions`, `GET /agent-definitions/{id}` | `agent_registry` | project, agent | `scope.read` | AC-06 |
| `POST /projects/{projectId}/agent-definitions` | `agent_registry` | project, agent | `agent.edit` | AC-06 |
| `GET /{scope}/{id}/execution-policy` với `scope` là `organizations`, `workspaces` hoặc `projects` | `policy` | tầng tương ứng | `scope.read` | AC-12; trần policy tầng 1 đến 3 (mục 08 §2) |
| `PUT /{scope}/{id}/execution-policy` | `policy` | tầng tương ứng | `policy.edit` tại scope đó (organization: chỉ `admin`, nghĩa là người gọi giữ `policy.edit` và là admin cài đặt `is_installation_admin`; vai trò `admin` của organization không đủ; PM duyệt 2026-12-15, WB-001 §10, P-3 (b); luật ở 08 §2. Điều kiện `organization scope admin only` đã đóng băng trong C5 vẫn đúng, không đổi) | AC-12 |
| `GET /provider-keys`, `PUT, DELETE /provider-keys/{provider}` | `secrets` | cài đặt | `secret.write` (GET chỉ trả metadata, không bao giờ trả giá trị) | ADR-0007 |
| `GET, PUT, DELETE /projects/{projectId}/git-credential` | `secrets` | project | `secret.write_project` (GET chỉ trả metadata) | Token git cho node dùng chung clone repo (`01-system-context-deployment.md` mục 5.4) |
| `GET /projects/{projectId}/workflow-definitions` | `api` gọi `Orchestrator` | project | `scope.read` | AC-16 |
| `POST /projects/{projectId}/workflow-definitions` | `api` gọi `Orchestrator` | project | `agent.edit` | AC-16 |
| `POST /projects/{projectId}/workflow-runs` (`Idempotency-Key` bắt buộc; trả 202 với id run và `correlationId`) | `api` gọi `Orchestrator` | project | `run.submit` | AC-04, AC-16 |
| `GET /projects/{projectId}/workflow-runs`, `GET /workflow-runs/{runId}` (trạng thái run, task, execution) | `api` | project | `run.read` | AC-16 |
| `POST /workflow-runs/{runId}/cancel` | `api` gọi `Orchestrator` | project | `run.cancel` | AC-15 |
| `GET /workflow-runs/{runId}/events` (lịch sử từ event store, cursor theo từng stream) | `api` | project | `run.read` | AC-09, AC-14 |
| `GET /workflow-runs/{runId}/stream` (SSE) | `api` | project | `run.read` | Cập nhật UI |
| `POST /workflow-tasks/{taskId}/resolve` (cho `WorkflowTask` Suspended; hành động: mục 05) | `api` gọi `Orchestrator` | project | `task.retry_suspended` | ADR-0005 điểm 7 |
| `GET /approvals?state=pending` | `api` | project | `run.read` | AC-17 (Q-09) |
| `POST /approvals/{id}/grant`, `POST /approvals/{id}/reject` | `api` gọi `Orchestrator` | project | `approval.decide` | AC-17 (Q-09) |
| `GET /workflow-runs/{runId}/evidence`, `GET /evidence/{evidenceId}`, `GET /evidence/{evidenceId}/content` (response có header hash nội dung) | `artifacts` | project | `evidence.read` | AC-13 |
| `GET /audit-records` | `api` | cài đặt | `audit.read` | Audit |
| `GET /api/v1/openapi.json` | `api` | người dùng | người dùng | Sinh kiểu (mục 6.4) |
| `GET /healthz`, `GET /readyz` (ngoài prefix, không cần đăng nhập) | `api` | không có | công khai, chỉ trả trạng thái | Vận hành |
| `GET /metrics` (ngoài prefix) | `api` | không có | bearer token `WB_METRICS_TOKEN`, không session; biến trống thì 404 | Metric (mục 09 §7, §9) |

Mục nào thêm route thì báo EM để cập nhật bảng này. Bảng này là danh sách duy nhất.

### 6.3 SSE

- SSE chỉ để cập nhật UI; nguồn sự thật là event log (goal §6; AN-04).
- Mỗi message SSE là một `PlatformEvent` đã redact, thuộc bất kỳ stream nào của run.
- Không có `Last-Event-ID`, vì một run có nhiều stream (ADR-0005). Khi nối lại, client đọc lại `GET /workflow-runs/{runId}/events` từ cursor của mình, rồi mở lại SSE.
- Mất message SSE không bao giờ làm sai trạng thái UI sau một lần tải lại (đề xuất của kiến trúc sư).

### 6.4 Sinh kiểu TypeScript (đề xuất của kiến trúc sư)

| Phương án | Ưu | Nhược |
|---|---|---|
| A. Mô tả OpenAPI sinh từ mã Rust (`utoipa` trên handler và DTO), rồi sinh kiểu TS (`openapi-typescript`) | Đúng ADR-0006 điểm 4 ("sinh từ mô tả API"); mô tả gồm cả route, tham số và mã lỗi; công cụ ngoài đọc được | Phải chú thích handler; mô tả có thể lệch handler nếu chú thích sai |
| B. Sinh kiểu TS thẳng từ struct Rust (`ts-rs`) | Ít chú thích, chỉ derive | Chỉ có kiểu, không có route hay lỗi; client fetch viết tay; không có mô tả API cho bên khác |

Chọn A. Công cụ đã chốt ở WB-005 (ADR-0023, PM 2026-12-16): `openapi-typescript` sinh `apps/web/src/api/schema.d.ts` từ `crates/wb-server/openapi.json` đã commit, client là `openapi-fetch`; check `scripts/web/check-api-types.mjs` báo lỗi khi file sinh lệch file đã commit.
- `wb-server openapi` in mô tả ra stdout.
- Kiểu TS sinh ra được commit vào `apps/web`.
- CI sinh lại và fail nếu có diff.
- Framework HTTP: `axum`, cùng nền `hyper` và `tower` với `tonic` (đề xuất).
- Tên crate và gói ở đây và cả hai phương án: **Chưa xác minh** (không có trong research). Ticket khung xương ghim phiên bản.
- Đảo được: bỏ A sang B chỉ đổi bước sinh, không đổi route.

## 7. Bốn boundary và năm ranh giới trách nhiệm

### 7.1 Bốn boundary (goal §6) lúc chạy

| Boundary | Tiến trình lúc chạy | Biên tiến trình đi ra và kênh |
|---|---|---|
| Control Plane | `wb-server` (module `api`, `projects`, `dispatcher`, `agent_registry`, `policy`, `secrets`; `wb-workflow::orchestrator`) | Tới client: listener UI. Tới node: listener node |
| Durability và Communication | Cùng tiến trình `wb-server` (`node_gateway`, `artifacts`, `wb-workflow::native`, `wb-store`) cộng tiến trình Postgres | Tới Postgres: kết nối DB trong mạng nội bộ compose. Tới daemon: gRPC mTLS do daemon quay ra (B2) |
| Execution Node | `wb-daemon` (thường trực) và `wb-worker` (ephemeral) | Daemon tới worker: IPC cục bộ (B3). Sandbox ra ngoài: egress proxy (B4) |
| Extensibility | Mã trong `wb-worker::adapter`, cộng tiến trình agent con | Worker tới agent: giao thức adapter qua stdio (ADR-0001) |

Tên B1 đến B5: `01-system-context-deployment.md` mục 5.1.

Hai boundary đầu chung một tiến trình trong P0. Tách chúng ra là việc sau P0. Việc đó khả thi vì Durability và Communication chỉ được gọi qua trait `WorkflowBackend` và API của `wb-store`.

### 7.2 Năm ranh giới trách nhiệm (goal §4)

| Ranh giới trách nhiệm | Luật trong mã | Kiểm bằng |
|---|---|---|
| Platform độc lập nơi agent chạy | `wb-server` chỉ biết node qua capability (OS, hồ sơ cô lập, framework, capacity). Dispatcher khớp capability; không có nhánh mã theo OS hay loại máy | Cạnh cấm `wb-server` tới `wb-daemon` và `wb-worker` |
| Workflow engine độc lập framework | `wb-workflow` thấy `AgentFrameworkId` như chuỗi mờ; không đọc output riêng của framework | Ma trận mục 3; check literal `frameworkId` ở mục 4 |
| Framework không sở hữu workflow | Mục 9, AN-01 | Mục 9 |
| Daemon không chạy mọi workload | Mục 9, AN-02 | Mục 9 |
| Worker ephemeral không giữ state lâu | Worker không có credential DB; chỉ ghi vào workspace (bị xoá sau execution) và gửi event. Một worker chạy một attempt rồi thoát (mục 04) | Cạnh cấm tới `wb-store`; process lifecycle test (AC-05) |

## 8. Seam cho AP-04 và AP-08

### 8.1 AP-04: adapter thay được

Thêm một adapter cho framework `X` chỉ chạm những chỗ sau:
1. `crates/wb-worker/src/adapter/x.rs`: triển khai `AgentFrameworkAdapter` (trait: mục 03).
2. Một dòng đăng ký trong `crates/wb-worker/src/adapter/mod.rs`, ánh xạ `frameworkId` sang triển khai.
3. Contract test cho adapter đó, trên bản ghi giao thức đã lưu (mục 03).
4. Với hồ sơ `container`: một image chứa `wb-worker` và runtime của `X`. Image này là việc triển khai, không phải mã backend.

Không chạm `wb-domain`, `wb-proto`, `wb-store`, `wb-workflow`, `wb-server`, `wb-daemon`. Lý do:
- `AgentFrameworkId` là chuỗi, không phải enum (mục 5).
- Daemon không tự dò framework. Daemon chạy `wb-worker --capabilities`, worker gọi `healthCheck` của từng adapter đã đăng ký và trả danh sách. Với hồ sơ `container`, lệnh này chạy bên trong image.
- Daemon báo danh sách đó lên làm capability. `agent_registry` ghi nhận `AgentFramework` từ capability (đề xuất của kiến trúc sư).
- Ánh xạ `frameworkId` sang image nằm trong `daemon.toml` (bảng `container.images`), là cấu hình chứ không phải nhánh mã.

Bằng chứng cho P0: adapter `acp` được thêm theo đúng quy trình này sau `claude_code`. Diff của nó không chạm crate nào ngoài `wb-worker` (ADR-0001 điểm 5).

### 8.2 AP-08: testing engine cắm được

Đã duyệt (Q-17, 2026-12-14): trong P0, AP-08 chỉ là extension point; chứng minh thật ở P1 (Playwright). P0 không định nghĩa trait nào chưa có triển khai. P0 chỉ chốt chỗ cắm và những điều cấm:
- **Chỗ cắm ở P1**: module `wb-worker::testing`, cạnh `adapter`, cùng mẫu ngoài tiến trình. Worker spawn testing engine trong cùng sandbox; daemon và dispatcher không đổi.
- **Dữ liệu ở P1**: entity `TestExecution` riêng, máy trạng thái riêng, event type riêng. `WorkflowTask` có thêm phân loại task bằng migration cộng thêm; dispatch dùng lại Command, lease, `fence`.
- **Cấm trong P0 (AN-08)**: không thêm trường kết quả test vào `AgentExecution`. Không dùng event `AGENT_*` để chở kết quả của testing engine. Không đặt tên kiểu hay bảng nào là "test" cho thứ thật ra là `AgentExecution`. Mục 07 kiểm phần bảng.

### 8.3 Hai extension point còn lại trong P0

- **LLM Provider**: P0 không có mã adapter Rust nào. Nhà cung cấp do CLI agent tự gọi. Platform chỉ biết nhà cung cấp dưới hai dạng dữ liệu: API key theo nhà cung cấp (`secrets`) và host trong allowlist của egress proxy (`policy`).
- **Tool**: P0 dùng tool có sẵn của CLI agent. `policy` đưa danh sách allow và deny vào policy snapshot; adapter dịch danh sách đó sang cờ của CLI (mục 03, 08). Tool của platform qua MCP trong P0 chỉ có đúng một việc: cổng duyệt lệnh shell, do `wb-worker mcp` phục vụ (mục 03 §6, 04 §1, AT-17). Mở thêm tool platform khác qua MCP để sau P0.

## 9. Luật chặn anti-pattern

| Anti-pattern | Luật | Kiểm bằng |
|---|---|---|
| AN-01 Agent runtime sở hữu workflow engine | Worker và adapter chỉ phát event. `EXECUTION_COMPLETED` là một khai báo; orchestrator quyết trạng thái `WorkflowTask` và `WorkflowRun`. `AGENT_DELEGATED` chỉ tạo bản ghi `AgentExecution` con (D-07), không tạo `WorkflowTask`, không dispatch | Cạnh cấm `wb-worker` tới `wb-workflow` và `wb-store`; check bên ghi bảng workflow ở mục 4 |
| AN-02 Daemon chạy thẳng AI task | `wb-daemon` không liên kết mã adapter, không gọi mô hình. Mạng của daemon chỉ tới control plane, và tới git host trên node dùng chung | Cạnh cấm `wb-daemon` tới `wb-worker`; luật thư viện bên thứ ba ở mục 3 |
| AN-03 State workflow trong bộ nhớ backend | Mục 5, đoạn cuối | Recovery test của AC-10 (`05-workflow-state-machine-durable-execution.md`, `10-implementation-plan-acceptance-tests.md`) |
| AN-04 WebSocket là transport duy nhất | UI dùng HTTP + SSE; node dùng gRPC cộng event log bền | Mục 6.3; mục 06 |
| AN-05 Microservices quá sớm | Một tiến trình `wb-server`; module gọi nhau bằng hàm; không broker | Mục 1 |
| AN-06 Trừu tượng hoá trước khi có cái thật | Trait theo hình dạng source (D-04); hợp đồng adapter v1 chỉ đóng băng sau spike `acp` | Mục 03 |
| AN-07 Tool access không giới hạn | Worker chỉ thấy policy snapshot; mạng chỉ qua egress proxy | Mục 08 |
| AN-08 Lẫn Agent Execution và Test Execution | Mục 8.2 | Mục 8.2; mục 07 |

## 10. Đường API cho AC-01 và AC-16

AC-01 (integration test): gọi lần lượt `POST /organizations`, `POST /organizations/{orgId}/workspaces`, `POST /workspaces/{wsId}/projects` qua listener UI. Mỗi bước chạy `api` → `policy` (phân quyền) → `projects` → `wb-store` trong một transaction, có ghi audit.

AC-16 (E2E): đường đi qua module như sơ đồ dưới. Chi tiết trạng thái: mục 05. Message: mục 06.

```mermaid
sequenceDiagram
  participant UI as Web UI
  participant API as wb-server::api
  participant OR as wb-workflow::Orchestrator
  participant ST as wb-store
  participant DP as wb-server::dispatcher
  participant NG as wb-server::node_gateway
  participant DM as wb-daemon
  participant WK as wb-worker
  UI->>API: POST /projects/{id}/workflow-runs (Idempotency-Key)
  API->>OR: submit
  OR->>ST: WorkflowRun, WorkflowTask, AgentExecution Queued kèm policy snapshot đông cứng (1 tx)
  API-->>UI: 202 {runId, correlationId}
  DP->>ST: SKIP LOCKED, fence+1, lease, DISPATCH_TASK mang snapshot vào outbox (1 tx)
  NG->>DM: relay outbox: DISPATCH_TASK
  DM->>WK: spawn trong sandbox (IPC)
  WK-->>DM: event, evidence
  DM-->>NG: event (stream, seq), upload evidence
  NG->>ST: append event (dedupe, fence), artifacts::put
  NG->>OR: báo event đã lưu
  OR->>ST: chuyển trạng thái WorkflowTask, WorkflowRun
  API-->>UI: SSE (cập nhật UI)
  UI->>API: GET /workflow-runs/{runId}, /evidence
```

## 11. Đề xuất mới trong mục này (đã gộp vào `00-gaps.md`: ĐX-19 đến ĐX-23, nhóm EM chấp nhận được)

- Thêm các module ở cuối mục 2: `secrets`, `node_gateway::pki`, `api::auth`, bốn module của `wb-workflow` (gồm `executions`, ĐX-66), các module nhóm bảng của `wb-store`. IPC giữa daemon và worker nằm trong `wb-proto`.
- Ma trận phụ thuộc, các cạnh cấm (gồm thư viện bên thứ ba), và các check CI ở mục 4.
- `AgentFrameworkId` là newtype chuỗi. Capability framework do `wb-worker --capabilities` báo. Ánh xạ image nằm trong cấu hình daemon.
- Danh sách route ở mục 6.2. SSE không có `Last-Event-ID` (mục 6.3).
- Sinh kiểu TypeScript bằng OpenAPI sinh từ mã Rust; framework HTTP là `axum` (mục 6.4).

## Quyết định mở

- Check CI dạng grep (mục 4) có đủ không, hay cần lint tuỳ biến: quyết sau khi khung xương chạy được và thấy mức nhiễu. Không chặn P0.
