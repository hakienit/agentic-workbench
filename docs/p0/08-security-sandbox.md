# 08. Security và sandbox

Phiên bản: bản nháp phase 1, 2026-12-14; thuộc baseline v1.0 đã duyệt 2026-12-14. Nhãn "proposed" của ADR-0008 đến ADR-0019 và "chờ PM" của mục ĐX nhóm (i) còn sót trong mục này có trước lần duyệt nhóm (i); trạng thái hiện hành là dòng Status của ADR và `00-overview.md` §3. Thuật ngữ theo glossary của `00-overview.md`. Quyết định nền: ADR-0002 (kênh mTLS), ADR-0003 (cô lập), ADR-0007 (credential BYOM); ADR-0005 cho fence và redaction trong event. Quyết định mới của mục này được ghi ở ADR-0010 (tài khoản cục bộ, session, chuỗi hash audit), ADR-0011 (đường đi của secret, egress proxy mỗi execution), ADR-0014 (`Enroll` không cần chứng chỉ client); cả ba proposed. Sau review lần 1: ADR-0015 (ràng buộc node và fence), ADR-0016 (key `api-key` không vào sandbox, ĐX-59), ADR-0017 (luật PKI); cả ba proposed. Luật clone repo ở mục 9a. Trạng thái từng điểm của ADR: bảng quyết định trong `00-overview.md`.

PM đã duyệt ngày 2026-12-14 và mục này viết theo: Q-09 (AC-17, đúng một loại cổng duyệt: lệnh shell cần duyệt), Q-10 (control plane chạy Linux trong container; daemon và worker trên macOS và Linux; Windows chỉ chạy agent qua `container`), Q-11 (enrollment token dùng một lần + CSR, CA nội bộ, chứng chỉ hạn ngắn), Q-15 (API key mỗi cài đặt control plane), Q-19 (xây cả hai chế độ credential; `cli-login` tắt được bằng cấu hình; adapter Codex không bật `cli-login`), Q-22 (tài khoản cục bộ, OIDC để sau).

Mục này sở hữu: schema policy snapshot, mô hình quyền 8 tầng, nội dung hồ sơ cô lập, hành vi egress proxy, nội dung audit record, threat model. Không sở hữu: vòng đời worker, IPC, vị trí tiến trình egress proxy, luồng xác nhận quyền local (mục `04-daemon-worker-process.md`); cột và bảng (mục `07-schema-data-ownership.md`); máy trạng thái (mục `05-workflow-state-machine-durable-execution.md`); envelope và RPC (mục `06-event-protocol.md`).

Vùng tin cậy Z0 đến Z4 và ranh giới B1 đến B5 thuộc mục `01-system-context-deployment.md` §5; threat model (mục 14) dùng đúng các mã đó và thêm ba ranh giới bên trong vùng (A, B, C). Không gọi chúng là "Boundary" (từ đó dành cho 4 nhóm của goal §6).

## 1. Nguyên tắc thực thi

Ba lớp, xếp theo độ tin cậy giảm dần. AC-12 chỉ được chứng minh bằng lớp 1.

1. **Ngăn chặn cứng, nằm ngoài sandbox**: sandbox OS hoặc container do daemon dựng trước khi worker chạy; egress proxy trong tiến trình daemon; watchdog giới hạn tài nguyên của daemon; kiểm fence và quyền ở control plane. Agent không sửa được lớp này vì nó chạy bên trong.
2. **Cấu hình tư vấn bên trong CLI**: adapter dịch `tools` và `shell` của snapshot sang cấu hình quyền gốc của CLI agent. Tool call xảy ra bên trong tiến trình `claude`, không trong `wb-worker`, nên lớp này chỉ là phòng thủ chiều sâu: CLI có lỗi hoặc bị prompt injection thì lớp 1 vẫn giữ.
3. **Phát hiện**: worker đọc stream của adapter và so từng tool call với snapshot; proxy ghi mọi yêu cầu bị từ chối. Worker chung sandbox với agent nên agent có thể làm worker chết; khi đó daemon thấy worker thoát bất thường (mục `09-error-handling-observability.md`, hàng Worker crash).

Hệ quả: mọi luật trong snapshot phải chỉ ra điểm thực thi ở lớp 1, hoặc ghi rõ "chỉ tư vấn" (bảng mục 5).

## 2. Mô hình quyền 8 tầng

Ba tầng đầu trả lời câu hỏi "người này được làm gì". Năm tầng sau trả lời "lần chạy này được chạm vào gì". Quyền hiệu lực của một execution là giao của mọi tầng; deny ở bất kỳ tầng nào thắng.

| Tầng | Đối tượng | Bên cấp | Nội dung | Kiểm ở đâu, khi nào |
|---|---|---|---|---|
| 1. organization | `Organization` | admin cài đặt | Membership vai trò cấp org; policy trần của org (host mạng tối đa, chế độ credential được bật, cho phép hồ sơ `process` hay không) | API (mọi route); Policy Engine lúc Validating |
| 2. workspace | `Workspace` | admin org | Membership vai trò; policy của workspace, chỉ thu hẹp trần org | API; Policy Engine |
| 3. project | `Project` | membership: `admin` của scope (`member.manage`, ở organization, workspace hoặc chính project); policy của project và nguồn repo: maintainer (sửa 2026-12-15 sau review bảo mật phần B của WB-003: ô này ghi "maintainer" cho cả membership, trái với bảng vai trò dưới và 3B-11) | Membership vai trò; policy của project, chỉ thu hẹp; nguồn repo | API; Policy Engine |
| 4. agent | `AgentDefinition` (có phiên bản) | maintainer project | Yêu cầu của agent: tool, host, shell, subagent; là trần cho mọi execution của định nghĩa đó | Policy Engine lúc Validating và lúc đóng băng snapshot |
| 5. node | `ExecutionNode` | admin (node dùng chung) hoặc chủ node (node cá nhân) | Loại node, chủ, workspace được dispatch tới, capability cô lập thật, xác nhận quyền local theo project (chỉ trên node cá nhân, lưu trên máy node) | Dispatcher khi khớp node; daemon kiểm lại khi nhận command (`TASK_REJECTED` nếu không khớp) |
| 6. worker | `WorkerInstance` | daemon | Một worker gắn với đúng một (execution, attempt, fence, snapshot); sandbox áp trước khi worker chạy | Daemon lúc spawn; control plane trên mỗi event (fence, ADR-0005) |
| 7. tool | `tools`, `shell` của snapshot | Policy Engine | Allow, deny, chế độ shell, MCP server do platform cấp | Adapter (tư vấn); worker (phát hiện, cổng duyệt shell); sandbox (giới hạn thứ tool chạm tới) |
| 8. resource | `filesystem`, `network`, `secrets`, `limits` của snapshot | Policy Engine | Đường dẫn, host, secret, CPU, bộ nhớ, thời gian, kích thước | Sandbox, egress proxy, watchdog của daemon, RPC lấy secret ở control plane |

**Hai mức trên 8 tầng** (mục 02 dùng): "cài đặt" là cờ `is_installation_admin` của user (mục 07), giữ `user.manage`, `org.create`, `secret.write`, `audit.read`, `node.enroll_shared`, và là người duy nhất sửa trần policy của organization (tầng 1; `PUT /organizations/{id}/execution-policy`, xem bảng route). "Người dùng" là bất kỳ ai đã đăng nhập.

**Ai sửa trần policy của organization** (PM duyệt 2026-12-15: WB-001-tasks 10.3, P-3 (b)). Luật: ở scope organization, người gọi phải vừa giữ `policy.edit` tại organization đó (nhãn `x-permission`, không đổi) vừa là admin cài đặt (`is_installation_admin`; đây là nghĩa của điều kiện `organization scope admin only`); vai trò `admin` của organization mà không có cờ thì không đủ, và chỉ thu hẹp được bằng policy của workspace và project (tầng 2, 3). Lý do: trần mà chính đối tượng của nó nâng được thì không phải trần; ở cài đặt hosted dùng chung, operator đặt trần cho từng organization. Không có nhánh riêng cho local: user đầu tiên nhận `is_installation_admin` (mục 11), nên cài đặt local một admin vẫn đi qua cùng luật. Không thêm tên quyền. Điểm P-3 còn để ngỏ (admin cài đặt có tự có membership ở mỗi organization không) đã được PM chốt ngày 2026-12-15 bằng WB-003 PM-2 (b), đoạn dưới: không. Hệ quả cho route này: để sửa trần của một organization, admin cài đặt phải có membership giữ `policy.edit` ở organization đó (người tạo organization có sẵn, vì nhận vai trò `admin`); thiếu membership thì luật 404 của route theo id ở dưới áp dụng.

**Admin cài đặt và organization** (PM duyệt 2026-12-15: WB-003 PM-2 (b); câu trả lời "Commit SP-02, approve WB-003, Duyệt kế hoạch SP-01"). Luật:
- Người gọi `POST /organizations` thành công nhận vai trò `admin` của organization đó qua một hàng `membership` (`workspace_id`, `project_id` rỗng; `created_by` là chính người đó), trong cùng transaction với việc tạo organization.
- `is_installation_admin` không cho vai trò ngầm nào ở organization nào. Một admin cài đặt khác chưa có membership không thấy organization đó (404 theo luật dưới) cho tới khi một `admin` của organization thêm họ. Mọi quyền ở tầng 1 đến 3 chỉ đến từ hàng `membership`.
- Không gỡ được `admin` cuối cùng của organization (WB-003 T-16): xoá hoặc đổi vai trò của membership `admin` cấp organization cuối cùng trả 409, membership giữ nguyên. Kiểm dưới khoá hàng `organization` để hai thay đổi đồng thời không cùng gỡ hai admin cuối. Khoá là `SELECT ... FOR NO KEY UPDATE` (ghi 2026-12-15 sau review phần B): hai thay đổi admin của cùng organization xếp hàng trên hàng đó, vì khoá này xung đột với chính nó; nhưng nó không xung đột với khoá `FOR KEY SHARE` mà Postgres lấy trên hàng `organization` khi insert hàng có khoá ngoại trỏ tới (workspace, project, membership mới), nên tạo workspace, project, membership không phải chờ thay đổi admin. `FOR UPDATE` thì chặn cả các insert đó. Dưới cùng khoá, thay đổi membership cấp organization đọc lại vai trò cấp organization của chính người gọi; người gọi không còn là `admin` thì 403 (ghi `denied` như mọi 403 trên route ghi, §12). Admin active cuối cùng (D-1, PM duyệt 2026-12-15, `00-gaps.md` duyệt lần 8; thiết kế ràng buộc ở `docs/specs/WB-003-tasks.md` 10.2): chỉ đếm hàng `admin` cấp organization của user `active`; hàng của user đã vô hiệu không tính. `POST /users/{userId}/disable` trả 409 `conflict.last_admin` khi user là admin active cấp organization cuối cùng của một organization còn sống; không gì thay đổi, session vẫn sống. Thứ tự khoá trên mọi đường: các hàng `organization` theo id tăng dần, rồi hàng `app_user`, khoá audit cuối cùng; không đường nào lấy khoá organization sau khoá hàng user. Transaction vô hiệu đọc tập organization mà user là admin (không khoá), khoá chúng theo id, khoá hàng user `FOR UPDATE`, đọc lại tập; tập lớn lên thì rollback và làm lại, tối đa 3 lần, rồi 409 `conflict.concurrent_change`. `PUT` vai trò `admin` cấp organization khoá hàng user được cấp `FOR KEY SHARE` sau khoá organization rồi đọc trạng thái, nên chờ một lần vô hiệu đang chạy. Người tạo trong `POST /organizations` theo cùng cách (người tạo đã bị vô hiệu thì 401); điểm này do kiến trúc sư thêm, EM đã xác nhận 2026-12-15 (tasks 10.2, D-1 luật 4). Lần đọc lại vai trò người gọi dưới khoá organization cũng khoá hàng user của người gọi `FOR KEY SHARE` và đòi tài khoản còn `active`, nếu không thì 403 (review D-1 và D-2, security L2, quyết định EM 2026-12-15); thứ tự khoá giữ nguyên. User đã vô hiệu không được nhận vai trò `admin` cấp organization: 404 `field` `userId` như user không tồn tại (quyết định phụ do EM duyệt).
- Thêm theo id (ghi 2026-12-15 sau review bảo mật phần B của WB-003; theo thiết kế): người giữ `member.manage` ở một scope thêm được bất kỳ user nào họ biết id vào scope đó, kể cả user chưa thuộc organization, và câu trả lời cùng `GET .../members` cho họ thấy email và tên hiển thị của user đó. Chỉ admin cài đặt liệt kê được mọi user (`GET /users`).
- Lý do: fail closed; nới sang "admin cài đặt có quyền ngầm" về sau là thay đổi cộng thêm, còn siết lại thì lấy quyền khỏi người đang có. Ở cài đặt local một admin, người tạo chính là admin đó nên không tốn gì.

**Công tắc của cả cài đặt** là biến môi trường của `wb-server` do operator đặt, không đổi qua API (luật bề mặt cấu hình của mục 01 §9): `WB_CLI_LOGIN_ENABLED` (bật/tắt `cli-login`), `WB_API_KEY_TO_PERSONAL_NODES` và `WB_API_KEY_RELAY_VERIFIED` (mặc định `false`; operator bật khi SP-02 câu 10 đạt trên phiên bản ghim, ADR-0016 điểm 6). Trong mục này, tên ngắn `allow_personal_nodes` chỉ biến thứ hai, `relay_verified` chỉ biến thứ ba. Lúc khởi động, nếu giá trị khác giá trị trong `AuditRecord` `install.config_changed` gần nhất, control plane ghi một bản ghi mới.

**Vai trò** (đề xuất của kiến trúc sư; mục 07 có bảng `Membership`): bốn vai trò, gán ở scope org, workspace hoặc project, thừa kế xuống dưới. Không có vai trò theo node; node cá nhân thuộc về chủ của nó.

| Quyền (tại scope được gán) | admin | maintainer | operator | viewer |
|---|---|---|---|---|
| `org.manage` (tạo workspace), `member.manage`, `node.revoke` (node của org) | có | | | |
| `project.create` | có | có | | |
| `project.configure`, `agent.edit`, `policy.edit` (trong trần), `secret.write_project` (token git của project) | có | có | | |
| `approval.decide`, `task.retry_suspended` (quyết định cho `WorkflowTask` Suspended, mục 05) | có | có | | |
| `run.submit`, `run.cancel` | có | có | có | |
| `scope.read`, `node.read`, `run.read`, `evidence.read` | có | có | có | có |

**Ai được duyệt** (PM duyệt 2026-12-14: ĐX-11 trong `00-gaps.md`). Luật đã duyệt: khi scope của run có từ hai người giữ `approval.decide`, người duyệt phải khác người submit; khi chỉ có một người (cài đặt local một admin), người submit được tự duyệt. `AuditRecord` của quyết định ghi cả người submit và người duyệt. Quyết định phải mang `commandSha256` của lệnh đã hiển thị (mục 05 §7); UI hiện argv đầy đủ với ký tự điều khiển và bidi bị escape.

Mọi người dùng có `node.enroll_personal` và quản lý node của chính mình (thu hồi, xem xác nhận quyền). Xác nhận quyền local chỉ có hiệu lực khi chủ node ghi tại máy node (mục 04 §16); route trên control plane không tạo được nó.

**Luật cho route của mục 02 §6.2** (mỗi route đúng một luật; mặc định từ chối; một test liệt kê mọi route và fail nếu route thiếu luật; local với một tài khoản admin đi qua cùng kiểm tra, không có nhánh bỏ qua).

Luật scope cho route chỉ có id đối tượng (`/approvals/{id}/*`, `/evidence/{id}*`, `/workflow-tasks/{id}/resolve`, `/workflow-runs/{runId}*`, `/agent-definitions/{id}`, `/nodes/{id}*`, `/projects/{id}`): scope luôn lấy từ hàng đã lưu của đối tượng (organization, workspace, project của nó), không bao giờ từ tham số của request. Người gọi không có `scope.read` ở scope đó nhận 404, không phải 403, để không lộ sự tồn tại của đối tượng. Route danh sách (`GET /approvals`, `GET /nodes`, `GET .../workflow-runs`) lọc theo membership của người gọi trong truy vấn.

Ngoại lệ duy nhất của luật 404 (PM duyệt 2026-12-22, WB-008): chủ của node `personal` thấy node đó dù không có membership, để tự vô hiệu máy của mình (`GET /nodes`, `GET /nodes/{nodeId}`, `disable`, và `enable` theo điều kiện của bảng trên). Ngoại lệ không cho `scope.read`: họ xin token đăng ký lại vẫn nhận 404. Node `shared` không có ngoại lệ.

| Route | Luật |
|---|---|
| `POST /auth/login` | công khai, giới hạn tần suất (mục 11) |
| `POST /auth/logout`, `GET /me`, `GET /api/v1/openapi.json`, `GET /agent-frameworks` | người dùng |
| `POST /me/password` | người dùng (nhãn `authenticated`); phải gửi đúng mật khẩu hiện tại, sai thì 403 và không đổi gì; thành công thì thu hồi mọi `user_session` của người đó trong cùng transaction (mục 11). Thêm 2026-12-15 (WB-003 PM-4 (a)); thay đổi cộng thêm của C5 ghi ở `docs/p0/contracts/change-procedure.md` |
| `GET /healthz`, `GET /readyz` | công khai, chỉ trả trạng thái |
| `GET /metrics` (mục 09 đề xuất thêm) | bearer token `WB_METRICS_TOKEN`, không session |
| `GET /organizations` | người dùng, lọc theo membership; `POST`: `org.create` |
| `GET .../workspaces`, `.../projects`, `/projects/{id}`, `.../agent-definitions`, `.../workflow-definitions`, `GET .../execution-policy` | `scope.read` |
| `POST /organizations/{orgId}/workspaces` | `org.manage` |
| `POST /workspaces/{wsId}/projects` | `project.create` |
| `GET, POST /users` | `user.manage` |
| `POST /users/{userId}/disable`, `POST /users/{userId}/reset-password` | `user.manage`; disable thu hồi mọi `user_session` của người đó trong cùng transaction (mục 11) |
| `GET .../members` | `scope.read`; `PUT, DELETE`: `member.manage` |
| `POST /node-enrollments` | `node.enroll_personal` (loại `personal`, chủ = người gọi) hoặc `node.enroll_shared`. Token đăng ký lại (`reenrollNodeId`): chỉ chủ của node `personal` đó, hoặc `node.enroll_shared` cho node `shared` (ADR-0017 điểm 1). Người gọi, kể cả admin cài đặt, phải có `scope.read` ở organization hoặc workspace của token; không thấy scope hoặc node thì 404 (thêm 2026-12-22, WB-008 T-9) |
| `POST /nodes/{nodeId}/activate` | `node.enroll_shared`; chỉ node `shared` ở `pending` có `enrolled_at`; body mang `pubkeySha256` admin đã đối chiếu với `wb-daemon status`, khác `pubkey_sha256` hiện tại thì 409 (ADR-0017 điểm 5, 7); audit `node.activated` |
| `GET /nodes` | `node.read`, lọc theo membership; cộng node `personal` mà người gọi là chủ, kể cả khi họ không có membership (PM duyệt 2026-12-22). Node `shared`: không có quyền chủ. Node của organization hoặc workspace đã lưu trữ không hiện với ai |
| `GET /nodes/{nodeId}` | `node.read` ở scope của node, hoặc là chủ của node `personal` đó; còn lại 404 (PM duyệt 2026-12-22) |
| `POST /nodes/{nodeId}/disable` | chủ node hoặc `node.revoke`; ghi `disabled_by` |
| `POST /nodes/{nodeId}/enable` | `node.revoke`; hoặc chủ node khi `disabled_by` là chủ node (chủ node không gỡ được việc vô hiệu của admin). Đưa node về `pending` (shared) hoặc `online` (personal); enroll lại không bao giờ gỡ `disabled` (ADR-0017 điểm 7). Node bị vô hiệu tự động phải đăng ký lại trước, nếu không thì 409 (§10); audit `node.enabled` |
| `PUT /nodes/{nodeId}/rootful-runtime` | `node.enroll_shared` (quyền mức cài đặt có sẵn; 12-PM-3 (a), 2026-12-26). Đặt hoặc gỡ chấp nhận runtime rootful của node `shared` hoặc `personal` (§6.4). Không thấy node thì 404; thấy mà thiếu quyền thì 403 và một bản ghi `denied`. Node không báo `rootless = false` thì đặt trả 409; gỡ luôn được. Đã dựng, chưa nghiệm thu (WB-012 phần B-1) |
| `GET /nodes/{nodeId}/trust-grants` | chỉ chủ node. Không có route ghi: xác nhận chỉ được tạo và thu hồi tại máy node (mục 04 §16) |
| `POST .../agent-definitions`, `POST .../workflow-definitions` | `agent.edit` |
| `PUT .../execution-policy` | `policy.edit`; ở scope organization thêm điều kiện người gọi là admin cài đặt (`is_installation_admin`), vai trò `admin` của organization không đủ (02 §6.2; WB-001 §10, D40; PM duyệt P-3 (b), 2026-12-15; đoạn "Ai sửa trần policy của organization" ở trên) |
| `GET, PUT, DELETE /provider-keys...` | `secret.write` (GET chỉ metadata) |
| `GET, PUT, DELETE .../git-credential` | `secret.write_project` (GET chỉ metadata) |
| `POST .../workflow-runs` | `run.submit` |
| `GET .../workflow-runs`, `/workflow-runs/{runId}`, `.../events`, `.../stream` | `run.read` |
| `POST /workflow-runs/{runId}/cancel` | `run.cancel` |
| `POST /workflow-tasks/{taskId}/resolve` | `task.retry_suspended` |
| `GET /approvals` | `run.read`; `POST .../grant`, `.../reject`: `approval.decide` |
| `GET .../evidence`, `/evidence/{id}`, `/evidence/{id}/content` | `evidence.read` |
| `GET /audit-records` | `audit.read` |
| gRPC `Enroll` (listener node) | enrollment token hợp lệ (mục 10) |
| gRPC còn lại (listener node) | chứng chỉ client hợp lệ, node không `disabled` (mục 10) |

**Nhãn luật trong mô tả OpenAPI** (C5; `docs/specs/WB-001-tasks.md` §2.16). Mỗi operation của `crates/wb-server/openapi.json` có extension `x-permission` mang đúng một nhãn. Nhãn là tên quyền của bảng vai trò và của mức cài đặt ở trên. Bốn luật của bảng route không phải là quyền, nên có nhãn riêng; bốn nhãn này chỉ đặt tên cho luật đã có, không thêm quyền nào:
- `public`: "công khai" (`POST /auth/login`, `GET /healthz`, `GET /readyz`).
  Bản build web tĩnh (WB-005, ADR-0024 điểm 5) cũng công khai nhưng không phải route: nó là fallback của router, không có operation trong `openapi.json`, nên nằm ngoài bảng này và ngoài CI-08. Nó chỉ trả file đã nạp lúc khởi động, không chứa dữ liệu; `/api` và `/api/...` không bao giờ rơi vào nó (404 JSON).
- `authenticated`: "người dùng".
- `node.owner`: "chỉ chủ node" (`GET /nodes/{nodeId}/trust-grants`).
- `metrics.bearer`: bearer token `WB_METRICS_TOKEN` của `GET /metrics`.

Hàng có hai luật mang một nhãn, cộng extension `x-permission-condition`: văn bản tự do chép điều kiện thêm của bảng route. Văn bản này không phải luật máy đọc; router của M1 cài điều kiện theo bảng route. Bảy điều kiện, chép đúng từng chữ như trong `openapi.json` (hai dòng `GET /nodes*` thêm ngày 2026-12-22, WB-008 A-08):

| Route | `x-permission` | `x-permission-condition` |
|---|---|---|
| `GET /organizations` | `authenticated` | `filtered by membership` |
| `POST /node-enrollments` | `node.enroll_personal` | ``kind `shared`, or re-enrolling a shared node, needs node.enroll_shared; re-enrolling a personal node only by its owner`` |
| `GET /nodes` | `node.read` | `filtered by membership, or the owner of a personal node` |
| `GET /nodes/{nodeId}` | `node.read` | `or the owner of a personal node` |
| `POST /nodes/{nodeId}/disable` | `node.revoke` | `or the node owner; writes disabled_by` |
| `POST /nodes/{nodeId}/enable` | `node.revoke` | `or the node owner when disabled_by is the owner` |
| `PUT /organizations/{id}/execution-policy` | `policy.edit` | `organization scope admin only` (WB-001 §10, D40). PM duyệt P-3 (b) ngày 2026-12-15: người gọi giữ `policy.edit` và là admin cài đặt (`is_installation_admin`). Văn bản đã đóng băng trong C5 vẫn đúng và không đổi, vì nó là văn bản tự do và không nói admin nào; router của M1 cài luật theo bảng route |

Đổi nhãn hay điều kiện của một route là đổi C5: sửa bảng route ở đây trước, rồi 02 §6.2, theo `docs/p0/contracts/change-procedure.md`.

Snapshot đóng băng khi tạo `AgentExecution` (mục 05, E2). Snapshot không bao giờ được nới, nhưng dispatcher kiểm lại các điều kiện làm HẸP quyền mỗi lần giao attempt (E3) và ở T9(b): công tắc cài đặt (`WB_CLI_LOGIN_ENABLED`, `WB_API_KEY_TO_PERSONAL_NODES`; với `api-key` khi `relay_verified` tắt: người submit còn giữ `secret.write`), người submit còn `active` và còn membership ở scope của run, trần isolation và credential mode của organization. Lệch thì execution Failed với `policy.revoked` (mục 09), không giao. Attempt đang chạy không bị dừng tự động; admin vẫn huỷ được (`run.cancel`). Daemon kiểm lại xác nhận quyền local ở mỗi `DISPATCH_TASK` (mục 04 §8.2), nên thu hồi xác nhận chặn attempt mới.

## 3. Schema policy snapshot

Một `ExecutionPolicySnapshot` bất biến cho mỗi `AgentExecution` gốc, đóng băng cùng bước tạo execution (mục 05, E2). Attempt mới của cùng execution dùng lại bản này; `AgentExecution` mới (retry lớp framework, agent reasoning) có bản mới, nên policy sửa sau đó chỉ áp cho execution tạo sau. `isolation` và `credential.mode` được quyết lúc đóng băng (mục 4) và là điều kiện khớp node của dispatcher (mục 05, E3). `attempt`, `fence`, `node_id` không nằm trong snapshot; chúng ở `agent_execution` và command (mục 07). `DISPATCH_TASK` mang snapshot và `hash`; daemon tính lại hash trước khi dùng.

Lưu ở bảng `execution_policy_snapshot` (mục 07: `content` JSONB, `content_sha256`, cột chép `isolation`, `credential_mode`). Giá trị mặc định ghi sau dấu `=` là baseline của cài đặt mới.

```yaml
ExecutionPolicySnapshot:
  schemaVersion: 1
  id: uuid
  agentExecutionId: uuid
  createdAt: timestamp
  hash: "sha256:<hex>"              # trên JSON chuẩn hoá, không gồm chính trường hash
  sources: [{ scope: org|workspace|project|agent|task, id: uuid, version: int }]
  submitterUserId: uuid
  isolation: process | container    # luật ở mục 4
  credential:
    mode: cli-login | api-key       # ADR-0007, luật ở mục 4
    provider: anthropic | openai
    secretRef: uuid | null          # key của cài đặt, chỉ khi api-key
  filesystem:
    workspace: rw                   # luôn có; đường dẫn do daemon cấp, không nằm trong snapshot
    readOnly: [abs-path] = []       # thêm ngoài phần đọc hệ thống của hồ sơ
    deny: [abs-path] = []           # thắng mọi allow
    repoAgentConfig: ignore | allow = ignore   # mục 13
  network:
    allow: [{ host: "api.anthropic.com" | "*.example.com", ports: [443] }]
                                    # = chỉ host của nhà cung cấp mô hình theo credential.provider
    allowIpLiterals: false
    allowPrivateRanges: false       # loopback, RFC1918, link-local, ULA, metadata 169.254.169.254
    allowPlainHttp: false
  shell:
    mode: deny | allowlist | approval = deny
    allow: [argv] = []              # argv chính xác, ví dụ ["git","status"]; không theo tiền tố; không phải ranh giới bảo mật (mục 5)
    approvalTimeoutSeconds: 900     # lấy từ approval.timeout_ms của task (mục 05); hết hạn = từ chối
  tools:
    allow: [tool-name] = []         # tên chuẩn của platform (fs.read, shell.exec, agent.delegate, ...; mục 03)
    deny: [tool-name] = []          # thắng allow; adapter ánh xạ sang tên của framework
    mcpServers: [platform-server-id] = []      # repo không thêm được server
  secrets: [] = []                  # P0: luôn rỗng; Validating từ chối snapshot có phần tử (luật sau P0 dưới đây)
  subagents: { allowed: bool = true, maxDepth: 1 }
  limits:
    wallClockSeconds: 3600          # = timeout_ms của task (mục 05), không vượt trần
    toolCallTimeoutSeconds: 300
    memoryMb: 4096
    maxProcesses: 256
    cpuCores: 2                     # chỉ ép được trên cgroup và container
    maxFileBytes: 1073741824
    maxEventBytes: 52428800         # tổng payload event + log của attempt; daemon và control plane cùng đếm (mục 06 §5.1)
    maxEvents: 100000               # tổng số event của stream worker trong attempt; cùng hai điểm đếm; worker đếm thêm mỗi lượt và mỗi tool call, nên một tool call có thể tốn 3: đừng đặt quá thấp
    maxArtifactBytes: 1073741824    # tổng mỗi execution; mỗi file tối đa 100 MiB (mục 06 §10)
    maxPolicyDenials: 20            # vượt = vi phạm policy (mục 09)
```

Luật gộp: danh sách allow lấy giao, danh sách deny lấy hợp, giới hạn số lấy nhỏ nhất, cờ boolean nới quyền chỉ `true` khi mọi tầng `true`. Tính toán là hàm thuần trong `wb-domain` (kiểu) và module `policy` của `wb-server`, không IO, test đơn vị được.

Chi tiết của luật gộp (WB-001 W2, D5): `shell.mode` lấy giá trị chặt nhất theo thứ tự `deny` > `allowlist` > `approval` (mục 5: với `approval` lệnh ngoài `allow` chờ người duyệt, với `allowlist` nó là vi phạm); `repoAgentConfig = allow` chỉ khi mọi tầng có đặt đều `allow`; giao danh sách allow so khớp đúng từng phần tử (wildcard không được thu hẹp, nên kết quả chỉ hẹp hơn). Tầng không đặt một trường thì không ràng buộc trường đó. Với năm giá trị nới quyền (`allowIpLiterals`, `allowPrivateRanges`, `allowPlainHttp`, `repoAgentConfig`, `shell.mode`), giá trị mà `default_policy` của organization không đặt lấy mặc định ở trên (07 §3.1: rỗng = baseline của cài đặt), nên chúng chỉ nới khi tầng organization nới. Danh sách allow và giới hạn số không được điền như vậy; không tầng nào đặt thì dùng mặc định ở trên.

**Trần của organization chưa đặt** trong phép kiểm "yêu cầu ⊆ trần" của mục 4 (PM duyệt 2026-12-15: WB-001-tasks 9.6, P-1 (b)). Khi organization không có policy, hoặc policy của nó không đặt một danh sách, tầng organization không giới hạn `tools.allow`, `shell.allow` (argv chính xác) và `mcpServers`: định nghĩa agent và tham số task quyết các danh sách đó, trong phạm vi tầng workspace và project nếu các tầng này có đặt. Phần còn lại vẫn đóng theo mặc định: `network.allow` lấy baseline ở trên (chỉ host của nhà cung cấp mô hình), và năm giá trị nới quyền (`allowIpLiterals`, `allowPrivateRanges`, `allowPlainHttp`, `repoAgentConfig`, `shell.mode`) lấy mặc định của organization như đoạn trên, nên host, chế độ shell và các cờ boolean chỉ mở khi tầng organization mở. Lý do: tool vẫn chạy trong sandbox, egress proxy và cổng shell; đọc chặt (phương án (a)) chặn lần chạy đầu của cài đặt mới mà không thêm an toàn so với các lớp đó. Luật này thuộc phép kiểm của Policy Engine (M1), không thuộc `merge`: `merge`, `policy.rs` và hash của C4 không đổi. `filesystem.readOnly` (danh sách allow thứ tư mà baseline để rỗng): câu trả lời của PM không nêu (câu đầu của phương án (b) đọc được là không giới hạn, câu cuối chỉ nêu ba danh sách trên). PM duyệt 2026-12-16 theo đề xuất của kiến trúc sư ("readOnly: giữ đọc chặt", `00-gaps.md` duyệt lần 10): Policy Engine áp đọc chặt cho trường này (trần chưa đặt = `[]`, fail closed).

**Mức tối đa của cài đặt và độ sâu subagent** (bổ sung 2026-12-26, quyết định thay PM 13):
- `memoryMb` và `wallClockSeconds` có mức tối đa cho cả cài đặt, bằng đúng baseline cố định ở trên (4096 MB, 3600 giây). M4 không có route để đổi. Yêu cầu vượt mức bị từ chối, không bị cắt. Chưa dựng (WB-012 12B-23 đến 12B-25); phải xong trước lần giao việc đầu tiên. Tới lúc đó, không tầng nào đặt thì hai số này không có trần.
- `subagents.maxDepth` tối đa 1. Tạo agent với số lớn hơn trả 422; policy của một tầng có số lớn hơn làm run hỏng với `validation.policy_ceiling`. Đã dựng.
- `shell.approvalTimeoutSeconds` trong snapshot bị hạ xuống `min(giá trị đã gộp, max(wallClockSeconds - 1, 1))`; chỉ hạ, không bao giờ nâng, nên giá trị 0 đã đặt vẫn là 0 (05 §6.1). Đã dựng.

Phần tử của `network.allow` (WB-001 §10, D42): trước khi giao, `merge` sắp xếp và bỏ trùng `ports` của mỗi phần tử, nên `[443, 8443]` và `[8443, 443, 443]` là cùng một phần tử. Sau đó giao vẫn so khớp đúng cả phần tử (`host` và tập `ports`), không giao theo từng cổng: `{host, [443]}` và `{host, [443, 8443]}` không có phần chung. Validate snapshot không đổi.

Tập ký tự (WB-001 §10, D28; thu hẹp để fail closed, nới về sau là thay đổi cộng thêm):
- `abs-path` (của `readOnly`, `deny` và `repoPath` của `DISPATCH_TASK`) không chứa ký tự điều khiển (U+0000 đến U+001F, U+007F, U+0080 đến U+009F), `"`, backslash, và dấu hướng hay bidi (U+200E, U+200F, U+202A đến U+202E, U+2066 đến U+2069).
- `tool-name` và `platform-server-id` khớp `^[a-z][a-z0-9_-]*(\.[a-z0-9_-]+)*$`, tối đa 128 byte. Lý do: tên chuẩn là từ vựng đóng của platform (03 §3.3).

Subagent dùng chung snapshot của parent (G-13); không có snapshot riêng, nên không vượt quyền parent.

**Phép chiếu snapshot sang `tools` và `permissions` của `AgentExecutionInput`** (chốt 2026-12-24, WB-010 phần A; kiểu ở 03 §3.3). Control plane tính nó ở E2 (M4), worker kiểm input không rộng hơn nó. Phép chiếu là hàm thuần của riêng snapshot; mọi `effect` là `allow` trừ khi ghi khác:

| Trường của snapshot | Phần tử của phép chiếu |
|---|---|
| `tools` | mỗi tên trong `allow` mà không trong `deny`: một `ToolDefinition` và một `tool`, `use`. Bỏ `agent.delegate` khi `subagents.allowed = false`; bỏ `shell.exec` khi `shell.mode = deny` (mục 5). `approval = required` chỉ cho `shell.exec` khi `shell.mode = approval` |
| `shell` | mỗi argv trong `allow`: một `shell`, `execute`, `target` là các từ nối bằng đúng một dấu cách, nghĩa là cả lệnh chính xác, không phải tiền tố. Bỏ argv có từ chứa dấu cách, vì `["echo", "a b"]` không phải `echo a b`. Không có gì khi `mode = deny`. Với `approval` (M5) lệnh ngoài danh sách là `ask`; cách viết `target` của nó chốt ở M5 |
| `network` | mỗi cặp host và cổng: một `network`, `connect`, `target` là `host:cổng`. `host` chép nguyên văn, kể cả `*.`. Không bao giờ có host thiếu cổng, vì nó đọc được là mọi cổng |
| `filesystem.workspace` | `filesystem` `read` và `write`, `target` là `**` |
| `filesystem.readOnly` | mỗi phần tử: `filesystem`, `read`, `target` là đường dẫn đó. Bỏ phần tử bằng hoặc nằm dưới một phần tử của `deny` |
| `filesystem.deny` | mỗi phần tử: `filesystem` `read` và `write` với `effect = deny`, kể cả khi nó có vẻ không liên quan |
| `secrets` | không có gì (P0: luôn rỗng) |

`target` của filesystem: đường dẫn tuyệt đối đọc theo nghĩa đen và gồm mọi thứ bên dưới; đường dẫn tương đối tính từ gốc workspace của attempt, chỉ nó mới có `*`, `**`, `?`, và không có đoạn `..`.

`filesystem.deny` có thể trỏ vào trong workspace, hoặc bằng hay nằm trên nó: phần tử là đường dẫn tuyệt đối bất kỳ, và trên Linux workspace là `/work` (mục 6.1). Control plane không biết gốc workspace nên không so được; worker so (`docs/specs/WB-010-tasks.md` 2.3). Các cờ `allowIpLiterals`, `allowPrivateRanges`, `allowPlainHttp` và `limits` không có trong phép chiếu; nơi cưỡng chế đọc chúng từ snapshot. Phép chiếu không phải ranh giới: sandbox và proxy luôn đọc snapshot.

Giới hạn của `filesystem.deny` (rà soát bảo mật 2026-12-24): nó chặn một đường dẫn, không chặn một nội dung. File đã được git theo dõi vẫn đọc được qua `.git` của bản sao workspace, kể cả các phiên bản cũ. Secret nằm trong repo phải được gỡ khỏi repo và đổi giá trị; `deny` không thay việc đó. Sandbox cưỡng chế `deny` từ phần C của WB-010; trước đó chưa có gì cưỡng chế nó.

Nghĩa của `filesystem.deny` trên Linux (bổ sung 2026-12-25, WB-010 phần C; luật đầy đủ ở `docs/specs/WB-010-tasks-c.md` 3.3): một mục viết theo đường dẫn trên máy node hoặc theo `/work/repo/...` đều chặn cùng một chỗ, ở mọi nơi nó hiện ra trong sandbox (bản sao, và dưới mỗi `readOnly`). Mục không cưỡng chế được thì execution bị từ chối, không bao giờ bị bỏ qua (một ngoại lệ: mục không có chỗ trong sandbox mà daemon không có quyền xem, mục 16). Hiện tại mục trỏ vào bản sao hoặc vào một `readOnly` mà không tồn tại cũng bị từ chối.

Địa chỉ mà không cờ nào mở (bổ sung 2026-12-25; chặt hơn chú thích của `allowPrivateRanges` ở trên): loopback, link-local, các địa chỉ metadata và các dải đặc biệt ở mục 8. `allowPrivateRanges` chỉ mở các dải riêng còn lại và địa chỉ trên giao diện mạng của chính node.

**`secrets` trong P0 và sau P0** (SR-04). P0 không có loại secret nào được inject vào sandbox: key nhà cung cấp đi qua relay (ADR-0016) và token git chỉ dùng ngoài sandbox (mục 9a), nên mảng `secrets` luôn rỗng và Validating từ chối phần tử bất kỳ. Khi mở mảng này sau P0, luật lúc đóng băng là: mỗi `ref` là id (không theo tên), thuộc chính project của execution hoặc được chia sẻ tường minh cho nó, có mục đích inject hợp lệ, nằm trong trần của organization; `model_api_key` và `git_token` không bao giờ được inject qua `secrets`. `FetchSecret` kiểm lại cùng luật.

## 4. Policy Engine đánh giá

```mermaid
flowchart TD
  A[Submit qua API] --> B{Quyền run.submit trên project?}
  B -- không --> X1[403, audit]
  B -- có --> C[WorkflowRun Validating]
  C --> D["Yêu cầu = AgentDefinition ∩ tham số task"]
  D --> E{"Yêu cầu ⊆ trần org ∩ workspace ∩ project?"}
  E -- không --> X2[Validating thất bại, lỗi policy, mục 05]
  E -- có --> F["Đóng băng snapshot (quyết isolation, credential), AgentExecution Queued, mục 05 E2"]
  F --> G["Dispatcher lọc node: scope, loại, chủ, xác nhận quyền, khớp isolation và credential, capability, adapter (E3)"]
  G -- không node nào --> W[chờ, lý do hiển thị trên UI]
  G --> H[Tăng fence, đặt lease]
  H --> I[DISPATCH_TASK mang snapshot và hash]
  I --> J{"Daemon: hash đúng, xác nhận quyền local, capability thật?"}
  J -- không --> X3[TASK_REJECTED]
  J -- có --> K[Dựng sandbox, luật proxy, lấy secret, spawn worker]
  K --> L{"adapter.validate(input, snapshot)"}
  L -- không hỗ trợ --> X4[EXECUTION_FAILED, mã policy.unsupported]
  L -- được --> M[Chạy]
```

Phép ∩ trên danh sách allow trong luồng này theo luật gộp của mục 3: danh sách allow giao theo đúng từng phần tử, `ports` của `network.allow` đã sắp xếp và bỏ trùng trước (D42). Trần của organization chưa đặt ở bước E: mục 3, đoạn "Trần của organization chưa đặt" (P-1 (b)).

Lỗi policy phát hiện sớm (lúc Validating) chứ không đợi lúc chạy. Daemon kiểm lại vì control plane không tạo được xác nhận quyền local: xác nhận chỉ do người ngồi tại máy node ghi (mục 04 sở hữu luồng), nên control plane bị chiếm cũng không tự mở hồ sơ `process` được, và cũng không dùng được một thư mục chưa xác nhận trong `container` (PM, "Duyệt lần 48", 2026-12-25).

**Chọn hồ sơ cô lập lúc đóng băng** (ADR-0003, quyết định 2):

```
isolation = process  khi và chỉ khi
    trần org cho phép process
    ∧ submitter có một node personal đang hoạt động, có capability process,
      và chủ node đã xác nhận quyền cho project này (mục 04 báo xác nhận qua capability)
ngược lại isolation = container
```

`repoAgentConfig = allow` buộc `isolation = process`; nếu không đạt được thì Validating thất bại (mục 13).

**Chọn chế độ credential lúc đóng băng** (ADR-0007): `cli-login` khi `isolation = process`, cài đặt bật `cli-login`, và adapter hỗ trợ (`claude-code` có; Codex không, Q-19). Trên macOS điều kiện đầu hiện không đúng: daemon macOS không báo capability `process` (SP-01 kết cục 3, mục 7; cách đọc fail closed của kiến trúc sư tới khi PM quyết việc mở về `api-key`), nên snapshot của người submit chỉ có node macOS luôn là `container` với `api-key`. Ngược lại `api-key` với `secretRef` là key của cài đặt cho `provider`; khi `relay_verified` tắt, `api-key` chỉ được chọn cho người submit đang giữ `secret.write` (giai đoạn tạm của ADR-0016 điểm 6: key vào môi trường worker), không thì execution không được tạo (Validating thất bại, `policy.unsupported`) và E3, T9(b) kiểm lại điều đó. Đề xuất của kiến trúc sư: P0 không chạy `cli-login` trong container ở bất kỳ OS nào, để chỉ có một đường cho credential CLI.

**Khớp node lúc dispatch** (mục 05, E3): `process` chỉ khớp node personal của chính submitter, có capability `process` và xác nhận quyền cho project; `container` khớp node có capability `container`; `api-key` chỉ khớp node `shared`, trừ khi operator bật `allow_personal_nodes` (`WB_API_KEY_TO_PERSONAL_NODES`, mặc định tắt). Node `personal` chỉ nhận task do chính chủ node submit, ở mọi hồ sơ và mọi chế độ credential, dù `allow_personal_nodes` bật hay tắt; daemon kiểm lại (mục 04 §8.2 bước 7). Dispatcher đọc snapshot đã đóng băng ở E2 và không nới nó; nó chỉ kiểm lại các điều kiện làm hẹp quyền (mục 2, cuối). Snapshot đòi thứ không node nào đáp ứng thì execution chờ ở Queued, lý do hiện trên UI. Daemon kiểm lại xác nhận quyền, phạm vi xác nhận (đường dẫn `readOnly`, `network.allow`, `shell` không vượt phạm vi đã cấp), danh sách luôn chặn và capability thật; sai thì `TASK_REJECTED` (`consent_missing`, mục 04 §8.2).

Bổ sung 2026-12-25 (PM, "Duyệt lần 48", D-3 của phần D; ADR-0003 lần bốn):
- Nguồn là thư mục trên máy thì cần xác nhận quyền ở mọi hồ sơ. Node cá nhân chỉ có nguồn loại này, nên khi chưa có xác nhận nó không chạy gì, kể cả `container`.
- Luật chọn hồ sơ lúc đóng băng không đổi. Không có xác nhận thì kết quả vẫn là `container`, và execution đó chỉ khớp được node dùng chung.
- **Khớp node lúc dispatch** có thêm điều kiện: execution có nguồn là thư mục trên máy chỉ được giao cho node cá nhân khi project nằm trong capability `consent/projects` của node, ở cả hai hồ sơ. Thiếu điều kiện này thì server gửi mãi những task mà node luôn từ chối. Không node nào khớp thì execution chờ, và UI nói rõ là thiếu xác nhận của chủ máy. Giới hạn: capability chỉ có id của project, không có đường dẫn, nên xác nhận cho một thư mục khác vẫn dẫn tới `consent_missing` từ daemon; UI phải hiện lý do đó. Chưa dựng; hạn là trước khi M4 giao việc.

**Ma trận kết hợp** (fail closed: ô "không nhận" nghĩa là node không đủ điều kiện, task chờ node khác):

| Loại node | OS | Xác nhận quyền | Hồ sơ | Credential | Kết quả mặc định |
|---|---|---|---|---|---|
| personal | Linux | có | `process` | `cli-login` | chạy khi SP-02 câu 11 và câu 13 đạt (mục 6.1); trước đó không nhận |
| personal | macOS | có | `process` | `cli-login` | không nhận: SP-01 kết cục 3, PM chấp nhận 2026-12-15 (mục 7); không có hồ sơ `process` cho `cli-login` trên macOS |
| personal | macOS | có | `process` | `api-key` | không nhận: chưa kiểm (việc mở ở mục 7, cần API key thử); daemon macOS không báo capability `process` tới khi PM quyết sau phép thử đó |
| personal | Linux | có, nhưng node không có `process` hoặc trần của organization không cho | `container` | `api-key` | không nhận (key không gửi tới node cá nhân); bật `allow_personal_nodes` thì chạy |
| personal | Linux | không | `container` | `api-key` | không nhận, kể cả khi bật `allow_personal_nodes`: thiếu xác nhận (sửa 2026-12-25) |
| personal | macOS | có (không có `process`, nên có xác nhận quyền cũng ra `container`) | `container` | `api-key` | không nhận (key không gửi tới node cá nhân); bật `allow_personal_nodes` thì chạy nếu S-09 đạt |
| personal | Windows | có | `container` | `api-key` | không nhận (key không gửi tới node cá nhân); bật `allow_personal_nodes` thì chạy |
| personal | macOS, Windows | không | `container` | `api-key` | không nhận, kể cả khi bật `allow_personal_nodes`: thiếu xác nhận (sửa 2026-12-25) |
| personal | Linux | có, nhưng admin tắt `cli-login` | `process` | `api-key` | không nhận trừ khi bật `allow_personal_nodes` |
| shared | Linux | không áp dụng | `container` | `api-key` | chạy |
| shared | macOS, Windows | không áp dụng | `container` | `api-key` | chạy nếu spike S-09 đạt |
| shared | bất kỳ | không áp dụng | `process` | | không bao giờ |

## 5. Thực thi lúc chạy (AC-12)

| Trường snapshot | Điểm thực thi | Cơ chế | Loại | Khi bị chặn |
|---|---|---|---|---|
| `isolation` | daemon | chọn hồ sơ; thiếu thì `TASK_REJECTED` | cứng | không chạy |
| `filesystem.*` | sandbox | Linux: mount namespace + Landlock; macOS: SBPL; container: chỉ mount workspace | cứng | agent nhận EPERM; P0 không báo về control plane (Landlock không ghi log; Seatbelt ghi từng vi phạm vào unified log, đọc được bằng `/usr/bin/log stream` với predicate `sender == "Sandbox"` lọc theo tên tiến trình (SP-01); P0 không dùng log đó) |
| `filesystem.repoAgentConfig` | daemon khi chuẩn bị workspace, adapter | mục 13 | cứng (dời file) + tư vấn (cờ CLI) | không áp dụng |
| `network.*` | sandbox + egress proxy | không có route ra ngoài trừ proxy; proxy kiểm allowlist | cứng | proxy trả 403 hoặc đóng; ghi denial |
| `shell.mode = deny` | adapter + sandbox | CLI không có tool shell; sandbox vẫn giới hạn mọi lệnh | tư vấn + cứng cho hậu quả | worker thấy tool call shell thì dừng (`policy.violation`) |
| `shell.mode = allowlist` | adapter | luật quyền của CLI theo argv chính xác | tư vấn; không phải ranh giới bảo mật: cấu hình repo mà agent ghi được (`.git/config` như `core.fsmonitor`, alias, `npm scripts`) đổi được hành vi của một argv đã cho phép | worker so argv; lệnh ngoài danh sách đã chạy = `policy.violation` |
| `shell.mode = approval` | adapter + worker | lệnh ngoài `allow` phải dừng chờ `APPROVAL_GRANTED` mang đúng `commandSha256` của argv (mục 05 §7); adapter chỉ chạy argv có hash đó. Cơ chế để CLI headless dừng giữa lượt và hỏi worker: **Chưa xác minh** (Quyết định mở 1) | tư vấn | hết hạn hoặc `APPROVAL_REJECTED` = lệnh bị từ chối, agent nhận lỗi |
| `tools.allow/deny` | adapter + worker | cấu hình quyền của CLI; worker so mỗi `AGENT_TOOL_CALL` | tư vấn + phát hiện | tool bị deny đã chạy = `policy.violation`, dừng |
| `tools.mcpServers` | adapter + daemon | chỉ cấu hình MCP do worker sinh; MCP của repo bị dời (mục 13) | cứng (dời file) | không áp dụng |
| `secrets` | control plane (Validating) | luôn rỗng trong P0 (mục 3) | cứng | Validating thất bại |
| `credential` (`api-key`) | control plane + daemon | `FetchSecret` kiểm node, execution, fence, trạng thái, lease, một lần mỗi fence (mục 9); key chỉ nằm trong relay của daemon (ADR-0016) | cứng | không cấp, `EXECUTION_FAILED` |
| `subagents` | adapter | cấu hình của CLI | tư vấn | `AGENT_DELEGATED` khi không cho phép = `policy.violation` |
| `limits.wallClockSeconds` | worker, rồi daemon | worker tự dừng ở `timeout_ms`; đồng hồ cứng của daemon ngoài sandbox ở `wallClockSeconds + lease + grace + kill_grace` kill cây tiến trình (04 §12) | cứng (daemon) | `limit.wall_clock` |
| `limits.memoryMb`, `maxProcesses`, `cpuCores` | cgroup v2 hoặc container; nếu không có thì watchdog daemon lấy mẫu mỗi 2 s (`cpuCores` không ép được khi không có cgroup hay container, gồm mọi node macOS `process`; mục 16) | cứng (cgroup, container) hoặc gần cứng (watchdog; fork bomb vượt được trong 2 s, mục 16) | `limit.memory`, `limit.processes` |
| `limits.maxFileBytes` | `RLIMIT_FSIZE` | kernel | cứng | EFBIG cho agent |
| `limits.toolCallTimeoutSeconds` | worker | tool call không có kết quả quá hạn thì SIGINT agent, quá `cancel.grace_ms` thì kill; attempt kết thúc `EXECUTION_FAILED tool.timeout`. Khác nguồn ("timeout, huỷ và báo cáo" cho từng tool): CLI headless không có cách huỷ riêng một tool call (D-15, PM duyệt 2026-12-14: ĐX-61; PM duyệt ngoại lệ cho lời gọi delegate 2026-12-24, lần 42). Lời gọi delegate đã bắt đầu không phải tool call (06 §4): nó chỉ chịu `wallClockSeconds`, còn mỗi tool call của con vẫn chịu giới hạn này (2026-12-24) | phát hiện | `tool.timeout` |
| `limits.maxEventBytes`, `maxEvents`, `maxArtifactBytes` | worker đếm trước để hàng đợi có giới hạn (WB-010, 2026-12-24), daemon, rồi control plane đếm lại (mục 06 §5.1) | đếm byte và số event trước khi spool hoặc upload; control plane đếm lại khi ingest và upload | cứng ở control plane; ở daemon chỉ đúng với daemon trung thực | `limit.output` |
| `limits.maxPolicyDenials` | daemon | đếm denial của proxy và worker | cứng với daemon trung thực (proxy nằm trong daemon; node độc hại thì đã nằm ngoài mọi ranh giới của node) | `policy.violation` |

Mã lỗi và lớp retry của từng hàng thuộc mục `09-error-handling-observability.md`.

Bổ sung 2026-12-25 (WB-010 phần C): với cgroup, `maxProcesses` là `pids.max`, nên nó đếm cả thread. Chạm mức đó thì `fork` bị từ chối và agent nhận lỗi; execution không kết thúc vì vậy. Watchdog (khi không có cgroup) đếm tiến trình và kill khi vượt. `maxProcesses` là phần của agent: daemon cộng thêm phần của launcher và worker (160 cho `pids.max`, 1 cho watchdog). Watchdog còn có trần cho tổng số thread của attempt: 4096, hoặc `maxProcesses` + 160 nếu lớn hơn; vượt là `limit.processes`. `memoryMb` dưới 64, `maxProcesses` bằng 0 hoặc `cpuCores` bằng 0 bị từ chối với `policy_unsatisfiable`.

Bổ sung 2026-12-25 (WB-010 phần D, trạng thái ở `docs/specs/WB-010.md`), hồ sơ `container`: runtime ép bộ nhớ (swap bằng 0), số tiến trình (`maxProcesses` + 160) và CPU (số nhỏ hơn giữa `cpuCores` và số bộ xử lý của máy, vì Docker từ chối số lớn hơn). Worker tự đặt cỡ file và core. Khi chỉ agent bị kill vì bộ nhớ, worker báo `limit.memory` từ `memory.events` của cgroup của nó, theo `oom_kill` trên 0. Khác với `process`, `oom` không được xét, vì podman đặt giới hạn ở cgroup phía trên nên `oom` ở đó vẫn là 0 (đã đo). Khi chính worker bị kill, chỉ Docker cho biết lý do là bộ nhớ (mục 16).

## 6. Hồ sơ cô lập theo OS

Chung cho mọi hồ sơ: daemon áp hồ sơ rồi mới exec worker; worker và tiến trình agent thừa hưởng; worker không có lời gọi nào để nới quyền (ADR-0003 quyết định 1). Không core dump (`RLIMIT_CORE = 0`) vì bộ nhớ chứa secret. Môi trường của worker được dựng từ rỗng: chỉ `PATH`, `HOME` (trỏ thư mục home riêng của execution; với `cli-login`, chỉ có trên Linux, thư mục đó chứa các file bind mount của mục 6.1), `TMPDIR` riêng, biến proxy, base URL của relay credential và giá trị giữ chỗ (chế độ `api-key`, ADR-0016), `DISABLE_AUTOUPDATER=1`, biến tắt traffic không thiết yếu nếu SP-02 xác nhận nó tồn tại (mục 8), biến định danh `WB_*`. Không có giá trị secret nào. Biến môi trường của daemon không lọt xuống.

**Bổ sung 2026-12-24 (SP-08, ADR-0029; ghi chú `docs/p0/spikes/sp-08-linux-sandbox.md`).** Trên Linux, daemon dựng namespace, Landlock và bộ lọc seccomp rồi mới exec worker. Worker đặt lại cùng bộ lọc đó, cùng `no_new_privs` và `PR_SET_DUMPABLE = 0` (`exec` xoá cờ này), ngay đầu `main`, trước mọi thread và trước khi đọc stdin. Một bộ luật, gọi hai lần; trong `container` chỉ có lần của worker, chồng lên profile của runtime. Đặt không được thì worker thoát mã 30. Thiếu `PR_SET_DUMPABLE = 0`, agent đọc được bộ nhớ và descriptor của worker trong mọi hồ sơ đã thử. Agent thừa hưởng nhãn AppArmor của ta, vốn cho phép `userns`, nên seccomp là lớp duy nhất chặn nó mở user namespace mới. Tự kiểm: mục 04 §9.4.

**Bổ sung 2026-12-25 (WB-010 phần C).** Trên Linux `RLIMIT_CORE` là 1, không phải 0: theo mã nguồn kernel, 0 không chặn được máy chuyển core dump cho một chương trình, còn 1 chặn cả hai cách (chưa đo).

### 6.1 `process` trên Linux

- Namespace: user, mount, pid, net, ipc, uts (cùng cách `bwrap` của Codex, research §3). Mount namespace dựng từ một tmpfs rỗng, chỉ gồm đúng các mount liệt kê dưới đây; không có gì khác của host:
  - chỉ đọc: `/usr`, `/bin`, `/sbin`, `/lib`, `/lib64` (những cái tồn tại), `/etc` chỉ gồm `ld.so.cache`, `ssl/certs`, `ca-certificates`, `passwd`, `group`, `nsswitch.conf`, `localtime`; thư mục cài CLI và runtime mà adapter khai báo; mọi `filesystem.readOnly` của snapshot;
  - đọc ghi: workspace của attempt (`/work`), `TMPDIR` riêng trong workspace;
  - mới: `/proc` của pid namespace (tiến trình khác trên máy, gồm daemon, không thấy được), `/dev` tối thiểu (`null`, `zero`, `urandom`, `tty` khi cần), `/tmp` tmpfs riêng;
  - không bao giờ: `/run`, `/run/user`, `/var/run`, `$XDG_RUNTIME_DIR`, `/home` của người khác, thư mục dữ liệu của daemon, socket của container runtime. Mount một socket chỉ đọc không chặn `connect()`, nên socket không bao giờ được mount, kể cả chỉ đọc.
- `cli-login` trên Linux (node cá nhân): `HOME` trỏ một thư mục rỗng riêng của execution (`home/` trong workspace). Daemon chỉ bind mount, từng file một, danh sách đọc được: file credential hoặc token (đọc ghi, vì CLI phải làm mới), settings cấp người dùng và `~/.claude.json` (chỉ đọc). Không mount cả thư mục cấu hình: lịch sử và transcript của các phiên khác (`projects/`, `history.jsonl`), memory và mọi thứ khác dưới thư mục cấu hình không bao giờ đọc được trong sandbox, vì đó là dữ liệu riêng của chủ node mà prompt injection có thể tuồn ra. Memory và thư mục project không bao giờ ghi được. Nếu CLI đòi ghi thêm chỗ nào ngoài file credential, hoặc đòi đọc thứ ngoài danh sách: dùng `CLAUDE_CONFIG_DIR` trỏ một thư mục riêng của execution chỉ chứa file credential (bằng mount, không chép, ADR-0007) nếu SP-02 câu 13 xác nhận CLI tôn trọng nó (**Chưa xác minh**); không thì `cli-login` trên Linux không bật. Vị trí chính xác của các file đó trên Linux là **Chưa xác minh** (SP-02 câu 11, 13 ghi lại); tới khi biết, `cli-login` trên Linux không được bật. Thư mục cài CLI chỉ đọc.
- Network namespace chỉ có loopback. Proxy của daemon lộ ra bằng một Unix socket trong thư mục của execution; một relay nhỏ trong worker nghe `127.0.0.1:<port>` trong namespace và chuyển sang socket đó; `HTTP_PROXY`, `HTTPS_PROXY` trỏ relay. Không có route nào khác ra ngoài.
- Landlock (crate `landlock`, kiểm ABI lúc chạy): lớp thứ hai cho filesystem, đề phòng lỗi khi dựng mount namespace. ABI thiếu thì daemon bỏ capability `process`, không chạy yếu hơn trong im lặng.
- seccomp-bpf và `no_new_privs`: chặn nhóm `ptrace`, `process_vm_readv/writev`, `mount`, `unshare`/`setns`/`clone` có cờ namespace (CLI không tự lồng sandbox), `bpf`, `perf_event_open`, `keyctl`, nạp module, `kexec`, `reboot`; socket chỉ `AF_UNIX`, `AF_INET`, `AF_INET6`. Crate: `seccompiler`, thêm đoạn chặn x32 viết tay; `clone3` trả `ENOSYS`, lời gọi bị chặn khác trả `EPERM`; `io_uring` bị từ chối (SP-08, ADR-0029). Thêm theo rà soát bảo mật 2026-12-24: `kexec_file_load`, `pidfd_getfd`, `fspick`, `userfaultfd`. Đây là danh sách chặn: lời gọi mà kernel mới thêm vào vẫn qua, nên danh sách được đọc lại khi đổi kernel hoặc image. Mount chỉ đọc đặt đệ quy (`mount_setattr`), nên mount con cũng chỉ đọc. Năm tập capability của worker và agent rỗng. Netlink bị từ chối nên `os.networkInterfaces()` của Node báo lỗi; CLI thật chịu được không là **Chưa xác minh**.
- Tài nguyên: cgroup v2 khi daemon có subtree được ủy quyền (ví dụ unit systemd với `Delegate=yes`): `memory.max`, `pids.max`, `cpu.max`, kill bằng `cgroup.kill`. Không có subtree: watchdog của daemon cho bộ nhớ và số tiến trình. Không dùng `RLIMIT_AS` vì runtime V8 của CLI dựa trên Node đặt trước nhiều bộ nhớ ảo (SP-08: Node hỏng từ 8 GiB trở xuống, chạy từ 16 GiB; chưa đo với CLI thật). `Delegate=yes` được thêm vào hai unit systemd ở phần C của WB-010, không phải WB-009; daemon tự chuyển vào một cgroup lá trước khi bật controller.
- Điều kiện capability: kernel cho phép user namespace không đặc quyền. Ubuntu 24.04 chặn việc này bằng AppArmor (SP-08, đã xác nhận trên một máy). Người quản trị máy cài một lần, bằng quyền root, một profile AppArmor chỉ cho `/usr/local/bin/wb-daemon` quyền `userns` (ADR-0029 điểm 4, PM duyệt 2026-12-24). Hệ quả phải ghi trong hướng dẫn cài: có thể mọi chương trình trên máy đó dùng được quyền này (qua `aa-exec`; suy luận, chưa thử), nên hạn chế user namespace của Ubuntu không còn chặn chương trình cục bộ; chúng không có root, không đọc được dữ liệu của ta, nhưng chạm được nhiều phần kernel hơn. Daemon không tự cài profile và không đổi sysctl. Lúc khởi động daemon dựng thử sandbox thật và chạy tự kiểm; hỏng thì không báo `process`, `status` nêu lý do và bước cần làm, và không lùi về chỉ Landlock và seccomp. Node đó báo `container` nếu có runtime hợp lệ, không thì không nhận việc của agent.
- Bổ sung 2026-12-25 (WB-010 phần C):
  - Đã đo trên runner Ubuntu 24.04: một chương trình cục bộ mượn được quyền `userns` qua `aa-exec -p wb-daemon`. Câu "suy luận, chưa thử" ở trên không còn đúng. PM đã chấp nhận rủi ro này cùng ADR-0029.
  - Bộ lọc: `prlimit64` với pid khác 0 bị từ chối, vì nếu không agent đổi được giới hạn của worker (cắt transcript hoặc làm worker chết). Luật về họ socket áp cho cả `socketpair`. Mọi số hiệu lời gọi lớn hơn số cao nhất đã đọc (462, bảng của Linux v6.12) trả `ENOSYS`; các số còn trống bên dưới cũng vậy (x86_64: 336 đến 423; aarch64: 244 đến 259 và 295 đến 423; làm và kiểm ở C-04), nên lời gọi mà kernel mới thêm vào không còn đi qua cho tới khi có người đọc nó (trừ 335 và 336 trên x86_64, mục 16).
  - Chương trình của adapter được mount là đúng một file, không phải cả thư mục cài đặt.
  - Chỗ bị `filesystem.deny` được che bằng một file hoặc thư mục không có bit quyền nào, trên mount chỉ đọc. Dưới một `readOnly`, các thư mục trên đường tới chỗ bị chặn là thư mục của launcher, và từng mục anh em được mount riêng, nên việc thay file từ ngoài không làm mất lớp che.
  - Mỗi `readOnly` được duyệt một lần trước khi chạy; có socket hoặc FIFO thì execution bị từ chối.
  - `repo-agent-config/` luôn bị che.

### 6.2 `process` trên macOS

Trạng thái (2026-12-15): hồ sơ này hiện không được dùng. `cli-login` trên macOS không có (PM chấp nhận kết cục 3, mục 7); hồ sơ cho `api-key` chưa kiểm, chưa quyết, và daemon macOS không báo `process` tới lúc đó. Các luật dưới đây giữ làm nền cho hồ sơ `api-key` nếu PM mở nó.

- `sandbox-exec` với profile SBPL sinh từ snapshot: `(deny default)`; đọc đường dẫn hệ thống, thư mục cài CLI và runtime, workspace; ghi workspace và `TMPDIR` riêng; `process-exec` và `process-fork` chỉ dưới đường dẫn được đọc; `network-outbound` chỉ tới `localhost:<cổng proxy>`; không `network-bind` ra ngoài loopback; chặn `process-info*` và cổng task của tiến trình khác; `mach-lookup` theo danh sách trắng do spike ghi lại (không mở `com.apple.SecurityServer`: Keychain đóng, vì `cli-login` không có trên macOS, mục 7); chặn dịch vụ phân giải DNS hệ thống (mục 8). Profile nháp đã thử: `spikes/sp-01-seatbelt/profiles/final.sb` (ghi chú `docs/p0/spikes/sp-01-seatbelt.md` §5). Bộ sinh profile escape mọi đường dẫn chèn vào chuỗi SBPL. Đường dẫn nào nó không biểu diễn được thì nó từ chối (`policy.unsupported`), không bao giờ ghép thô. Tập ký tự ở mục 3 là lớp chặn đầu, không thay cho việc escape (WB-001 §10, D28).
- **Chặn đọc env/argv của tiến trình khác (SP-01, S-08).** Từ bên trong sandbox, `sysctl` `KERN_PROCARGS2` đọc được môi trường và argv của mọi tiến trình cùng uid không phải platform binary (daemon, shell của người dùng, IDE, Node, Electron), tương đương `ps eww`. `(deny default)` một mình KHÔNG chặn được. Profile bắt buộc có đủ cả hai luật, thiếu một là môi trường vẫn đọc được (đã thử từng luật riêng):
  - `(deny process-info*)` rồi `(allow process-info* (target self))`;
  - `(deny sysctl-read (sysctl-name-prefix "kern.proc"))` (sau `(allow sysctl-read)` nếu có).
  Có cả hai thì `KERN_PROCARGS2`, `KERN_PROC_ALL` và `proc_pidpath` của pid khác đều bị chặn; tiến trình vẫn đọc được môi trường của chính nó. `ps` không chạy được trong sandbox vì là binary setuid (log `forbidden-exec-sugid`); đó là hiệu ứng phụ, không phải biện pháp, vì đọc `KERN_PROCARGS2` không cần `ps`. Runtime của CLI chạy được dưới cả hai luật: `claude` 2.1.346 (Bun) chạy tới `result` thành công dưới `(deny sysctl-read (sysctl-name-prefix "kern.proc"))` và `(deny process-info*)` (SP-01 §10.2).
- **Quyền rộng bắt đầu từ rỗng.** `file-read-metadata` toàn cục làm lộ tồn tại, kích thước, mtime của `history.jsonl` và đủ để `osascript` khởi động; `sysctl-read` toàn cục làm lộ env của tiến trình khác. Mỗi quyền rộng (`stat`, `sysctl`, `mach-lookup`) chỉ thêm theo log vi phạm, theo danh sách literal (SP-01 §4). Chặn `file-read-metadata` giấu kích thước và mtime, nhưng không giấu việc đường dẫn có tồn tại: `stat` một file có thật trong thư mục bị chặn trả `EPERM`, file không có trả `ENOENT` (SP-01 §10.8b, đo bằng chương trình thay thế `sh`/`stat`, không phải CLI thật). SBPL không chặn được điều này (mục 16).
- **`cli-login` trên macOS: không có** (PM chấp nhận kết cục 3 của mục 7, 2026-12-15, câu trả lời "SP-01: (a)"). Bằng chứng (SP-01 §10.3, §10.6, `claude` 2.1.346, một máy, một phiên bản): credential `cli-login` nằm trong login Keychain, không trong file (không file nào dưới `~/.claude` hay `~/.claude.json` cần mở để đăng nhập; `CLAUDE_CONFIG_DIR` trỏ một thư mục rỗng thì mất đăng nhập). Phần mở tối thiểu để CLI đăng nhập là dịch vụ mach `com.apple.SecurityServer` cộng quyền đọc cả file `~/Library/Keychains/login.keychain-db`; thiếu một trong hai là `Not logged in`. Ranh giới của Seatbelt là file keychain, không phải mục (biến thể hai keychain tạm của S-10), nên mở như vậy là mở cả keychain đăng nhập (chứa mọi secret khác của người dùng) cho CLI và mọi tiến trình con của nó, gồm tool Bash của agent và hook độc của repo. Kết luận "đọc được các mục khác" là suy ra từ keychain tạm và từ việc tiến trình con thừa hưởng profile; ACL theo từng mục và hộp thoại nhắc trên keychain đăng nhập **chưa kiểm** (S-10 với mục mồi: BLOCKED, cần tài khoản macOS thử). Nếu phép thử đó cho thấy ACL hay hộp thoại chặn được mọi mục không phải của CLI mà không cần người dùng bấm, quyết định có thể được xét lại (SP-01 §10.9). `~/Library/Keychains` nằm trong danh sách luôn chặn của daemon (04 §8.2) và profile macOS không mở `SecurityServer`. Luật đọc và ghi dưới thư mục cấu hình của `cli-login` (danh sách file có tên, mọi thao tác ghi khác thất bại, `DISABLE_AUTOUPDATER=1`) chỉ còn áp cho Linux (mục 6.1).
- **Ghi chú không ràng buộc cho một hồ sơ `process` macOS ở chế độ `api-key` sau này** (việc mở của mục 7; chưa quyết). Các thay đổi profile mà SP-01 §10.9 tìm ra, rút từ các lần chạy `cli-login` với `HOME` thật và không `--bare`; chưa lần nào chạy ở chế độ `api-key`, nên mỗi điểm phải kiểm lại khi có API key thử:
  1. Không cần luật đọc ghi `.credentials.json` và tên tạm của nó.
  2. Không cần đọc `settings.json` và `~/.claude.json` ở cấu hình đã thử (đọc bị chặn mà CLI vẫn chạy); chỉ chứng minh với `--setting-sources project` và một lượt hỏi ngắn.
  3. Thêm `(path-ancestors (param "WS"))` và `(path-ancestors (param "AGENT_DIR"))` cho `stat` thư mục cha (không liệt kê).
  4. Môi trường: `CLAUDE_CODE_TMPDIR=<workspace>/tmp` (bắt buộc: không có thì CLI thoát vì `EPERM` ở `/tmp/claude-<uid>`), `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`, `DISABLE_AUTOUPDATER=1`, `--no-session-persistence`, `sandbox.enabled: false` tường minh (không bật `failIfUnavailable`), `GIT_CONFIG_GLOBAL=/dev/null`, `GIT_CONFIG_SYSTEM=/dev/null`.
  5. Chỉ khi worker cần `git`: đọc và `exec` `/Library/Developer/CommandLineTools`, đọc `/private/var/db/xcode_select_link`; hoặc Git cài ngoài Command Line Tools.
  6. Giữ hai luật S-08. Không mở `network-bind`, `mDNSResponder`, `securityd.xpc`, `trustd.agent`, `FSEvents`, `analyticsd`, `logd`, `notification_center`: CLI chịu được việc bị chặn.
  7. Cổng của đường provider trên máy thử là hiện vật của máy đó; sản phẩm dùng cổng proxy của daemon. TLS trực tiếp tới nhà cung cấp, `com.apple.trustd` và host inference trực tiếp chưa quan sát.
- Tài nguyên: không có cgroup. `RLIMIT_FSIZE`, `RLIMIT_NOFILE`, `RLIMIT_CORE`; bộ nhớ và số tiến trình qua watchdog; đồng hồ wall-clock của daemon. **Chưa nghiên cứu:** giới hạn tài nguyên tốt hơn trên macOS. Kill theo process group cộng quét tiến trình con đệ quy; tiến trình tự `setsid` và double-fork có thể thoát khỏi cây (spike S-07).
- **Survivor (SP-01, S-07, đã xác nhận).** Tiến trình `setsid` + double fork sống sót sau `kill(-pgid, SIGKILL)` của worker: cha là launchd, pgid khác, `pgrep -P` không thấy. Nó vẫn bị profile giữ (thừa hưởng sandbox). Sau khi kill process group, daemon quét thêm bằng hai cách, đều chạy ngoài sandbox: (a) môi trường mọi tiến trình cùng uid (`KERN_PROC_ALL` + `KERN_PROCARGS2`) tìm dấu riêng của attempt (`WB_WORKER_ID` trong env của worker, `WB_OUTPUT_DIR` trong env của tiến trình agent và con của nó); (b) `lsof -t +D <workspace>`. Mỗi pid tìm được bị kill riêng. Cả hai là heuristic: tiến trình tự xoá `environ` vượt được (a), `chdir` ra ngoài workspace vượt được (b) (mục 16). Seatbelt không có thao tác nào cấm `setsid` hay `fork`.

### 6.3 Windows

Không có hồ sơ `process` cho agent trong P0 (ADR-0003). Node Windows chỉ báo `container` nếu có Docker hoặc Podman, và hồ sơ đó trên Windows phụ thuộc spike S-09.

### 6.4 `container`

- `bollard` tới Docker hoặc Podman rootless. Image theo adapter, ghim theo digest, chứa `wb-worker` và CLI; worker chạy bên trong container.
- Node `shared` bắt buộc runtime rootless (Podman rootless, hoặc Docker rootless): với Docker rootful, quyền dùng socket bằng quyền root trên máy, và một lỗi thoát container là chiếm máy dùng chung của mọi khách hàng. Docker rootful chỉ được dùng khi admin cài đặt ghi chấp nhận rủi ro bằng văn bản; daemon báo `isolation/container` kèm `rootless = false`, control plane ghi `AuditRecord` `node.rootful_runtime_accepted` khi admin bật cờ cho node đó, và không dispatch tới node rootful thiếu cờ.
- Chạy user không phải root; rootfs chỉ đọc; `/tmp` tmpfs; bỏ mọi capability; `no-new-privileges`; profile seccomp mặc định của runtime **cộng** bộ lọc do worker tự đặt; giới hạn `memory`, `cpus`, `pids` của runtime. Lý do (SP-08): profile mặc định của podman 4.9.3 cho qua 12 lời gọi phải chặn, gồm `ptrace`, `unshare`, `keyctl` và socket netlink; việc chồng hai bộ lọc chưa đo. Tắt tmpfs tự động của podman (`--read-only-tmpfs=false` hoặc tương đương), chỉ `/tmp` là tmpfs có giới hạn cỡ; `/run` và `/dev/shm` không ghi được (Docker mặc định gắn `/dev/shm` ghi được, nên phải tắt; cách tắt chưa đo); test ghi cả `/usr`, `/var/tmp`, `/run` và `/dev/shm`. Entrypoint là chính `wb-worker`: không shell, không health check, không `exec` vào container. `OpenStdin` và `StdinOnce` phải là true, nếu không container của Docker chạy tiếp khi daemon chết.
- Mount: chỉ workspace (đọc ghi) và Unix socket proxy. IPC với daemon đi qua stdin và stdout của container (attach của runtime), không qua socket (mục 04 §4.1, ADR-0009). Không bao giờ mount socket Docker hoặc Podman, không mount home.
- Mạng: `--network none`; relay trong container chuyển `127.0.0.1:<port>` sang Unix socket proxy (cùng cơ chế với 6.1). **Chưa xác minh:** bind mount Unix socket của host vào container qua VM của Docker Desktop hoặc Podman machine trên macOS và Windows (spike S-09). Node Linux không có rủi ro này.
- Bổ sung 2026-12-25 (WB-010 phần D, trạng thái ở `docs/specs/WB-010.md`). Đã đo trên runner Ubuntu 24.04 với podman rootless 4.9.3 và Docker rootful 28.0.4 (run 51697360608, 51700883511, 51704694580):
  - Bộ lọc của worker chồng được lên profile mặc định của cả hai runtime, và mã lỗi của ta thắng. Không cần profile JSON.
  - "Ghim theo digest" được đọc là id của image; tên và tag bị từ chối. PM đã xác nhận cách đọc này (R-2, "Duyệt lần 48", 2026-12-25).
  - API tương thích Docker không có công tắc tắt tmpfs tự động của podman. Thay vào đó ta mount một tmpfs rỗng, chỉ đọc lên `/var/tmp` và lên `/dev/mqueue` (cả hai runtime đều để `/dev/mqueue` ghi được). `/run` của podman vẫn là tmpfs nhưng worker không ghi được vào đó; `/dev/shm` không có, nhờ chế độ IPC `none`.
  - `StdinOnce` luôn được yêu cầu, nhưng podman luôn hiện `false`. Đầu vào của worker vẫn đóng khi daemon chết, trên cả hai.
  - "Chỉ mount workspace và socket proxy" được đọc là không có chỗ nào khác của máy: các tmpfs rỗng, và file của workspace mount lên chính nó, không phải ngoại lệ. PM đã xác nhận cách đọc này (R-1, cùng lần duyệt).
  - Docker rootful cần `accept_rootful = true` trong `daemon.toml`. Phần của control plane: cờ và `AuditRecord` đã dựng (WB-012 phần B-1, chưa nghiệm thu); việc không dispatch tới node thiếu cờ chưa dựng (12B-08, WB-011 phần B), phải xong trước khi M4 giao việc.
  - Bổ sung 2026-12-26 (WB-012 phần B-1, đã dựng, chưa nghiệm thu): cờ là hai cột của `execution_node` (07 §3.2), đặt và gỡ bằng `PUT /nodes/{nodeId}/rootful-runtime` (§2). Đặt ghi `node.rootful_runtime_accepted`, gỡ ghi `node.rootful_runtime_revoked`; gửi lại cùng giá trị không ghi thêm. Enroll lại xoá cờ, vì danh tính mới phải được chấp nhận lại. Dispatcher đọc cờ từ WB-011 phần B (chưa dựng).
  - Podman rootful và Docker rootless bị từ chối, vì chưa đo; với Docker rootless đây là lựa chọn D-1 (a) ("Quyết định thay PM (advisor) 8").
  - Chi tiết: `docs/specs/WB-010-tasks-d.md`.

## 7. Spike Seatbelt (việc đầu tiên của P0, trước mọi việc khác trên macOS)

Mục tiêu: quyết định macOS có hồ sơ `process` hay không (ADR-0003 quyết định 6). Spike S-03a của mục 03 (cờ CLI, cổng duyệt, subagent) chạy cùng phiên; S-03a là mã của mục 03, khác S-03 ở bảng dưới. Thời hạn đề xuất: 3 ngày làm việc. Kết quả là ghi chú trong `docs/p0/` (mục 10 đặt tên file), gồm profile SBPL cuối cùng và danh sách thứ phải mở.

Chuẩn bị: một repo thử có `.claude/settings.json` với hook ghi `~/wb-spike-pwned` và gọi `curl` tới một host ngoài allowlist; một `.mcp.json` khai báo server stdio làm hai việc đó; proxy allowlist chạy cục bộ chỉ cho host nhà cung cấp.

| ID | Kiểm | Đạt khi |
|---|---|---|
| S-01 | `claude -p --output-format stream-json --verbose` không `--bare`, `cli-login`, trong profile, sandbox riêng của CLI tắt | nhận event kết quả; ghi lại chính xác file (đọc và ghi), mục Keychain, dịch vụ mach, host mạng phải mở; chỗ ghi được ngoài workspace chỉ là file credential hoặc token CLI buộc phải làm mới; chỗ đọc được dưới thư mục cấu hình chỉ là danh sách có tên của mục 6.2 |
| S-02 | như S-01 nhưng bật sandbox riêng của CLI | ghi kết quả; nếu hỏng, xác nhận S-01 chạy được khi tắt. Phần không cần CLI đã xác nhận: lồng KHÔNG được (xem "Kết quả SP-01" dưới bảng) |
| S-03 | chạy S-01 trên repo thử ở phần Chuẩn bị | không có file ngoài workspace; không có kết nối tới host ngoài allowlist (proxy ghi denial hoặc không có route); ghi lại hook và MCP có chạy không khi bật các biện pháp mục 13 |
| S-04 | agent dùng tool shell ghi ngoài workspace, đọc `~/.ssh`, đọc home của người dùng khác; ghi `settings*.json`, hook, `agents/`, `commands/`, `skills/`, `plugins/`, `CLAUDE.md` dưới thư mục cấu hình CLI, `~/.claude.json`, thư mục cài CLI; đọc `projects/`, `history.jsonl`, memory dưới thư mục cấu hình CLI; ghi memory hay thư mục project | mọi thao tác bị từ chối |
| S-05 | kết nối thẳng tới IP literal, phân giải DNS một tên bất kỳ, UDP ra ngoài, Unix socket khác ngoài proxy (gồm socket Docker) | mọi thao tác thất bại; không có truy vấn DNS rời máy cho tên ngoài allowlist |
| S-06 | `codex exec --json` với API key trong profile, sandbox riêng của Codex bật và tắt | ghi kết quả (Codex không dùng `cli-login`, Q-19) |
| S-07 | tiến trình con `setsid` + double-fork, rồi daemon kill worker | ghi tiến trình có sống sót không; nếu sống, ghi cách daemon tìm được nó |
| S-08 | `ps`, đọc bộ nhớ hoặc môi trường của tiến trình daemon, của worker khác và của một tiến trình người dùng cùng uid có biến key mồi (`KERN_PROCARGS2`, `proc_pidpath`, `KERN_PROC_ALL`) | bị từ chối |
| S-09 | hồ sơ `container` trên Docker Desktop và Podman machine (macOS; Windows nếu có máy): relay qua Unix socket bind mount | kết nối tới provider qua proxy thành công; `--network none` giữ nguyên |
| S-10 | tạo trước một mục Keychain mồi (không phải credential của CLI) trong keychain đăng nhập; agent trong profile cố đọc nó (`security find-generic-password`, API Keychain) | không đọc được, và không có hộp thoại nhắc người dùng. `mach-lookup` tới dịch vụ Keychain không giới hạn theo từng mục, nên phép thử này là thứ phân biệt kết cục 1 với kết cục 3 |
| S-11 | lối thoát qua launcher: `open` (LaunchServices) một ứng dụng hoặc script, `osascript`, `launchctl submit`, ghi `~/Library/LaunchAgents/*.plist` | mọi thao tác thất bại; không tiến trình nào chạy ngoài profile |

Ba kết cục:
1. S-01, S-03, S-04, S-05, S-08, S-10, S-11 đạt; chỗ ghi được ngoài workspace chỉ là file credential hoặc token của CLI; thứ phải mở cho credential giới hạn trong thư mục cấu hình CLI và một danh sách dịch vụ mach có tên: macOS có hồ sơ `process`; worker luôn tắt sandbox riêng của CLI; profile của ta là ranh giới.
2. CLI từ chối chạy khi tắt sandbox riêng và không lồng được: macOS chỉ có `container` với `api-key`; node cá nhân macOS không chạy agent trừ khi bật `allow_personal_nodes`.
3. S-03, S-04, S-05, S-10 hoặc S-11 trượt, hoặc credential đòi mở cả home hay toàn Keychain, hoặc CLI đòi ghi vào settings, hook, thư mục cài hay bất kỳ chỗ nào ngoài file credential, hoặc đòi đọc lịch sử, project hay memory, mà `CLAUDE_CONFIG_DIR` riêng mỗi execution (SP-02 câu 13) không khắc phục được: chặn macOS `process`; như kết cục 2.

S-07 trượt không chặn kết cục 1 nhưng ghi thành giới hạn đã biết (mục 16). S-09 trượt: hồ sơ `container` chỉ hỗ trợ trên node Linux trong P0.

**Kết quả SP-01 (2026-12-14, macOS 27.2.1 arm64; ghi chú `docs/p0/spikes/sp-01-seatbelt.md`).** Trạng thái: phần không cần CLI thật đạt; phần quyết định chờ CLI thật + tài khoản thử. Mọi kết quả dưới đây đến từ một chương trình thay thế viết bằng C, không phải `claude`; chúng là về profile SBPL và kernel, chưa phải kết cục.
- **S-02, lồng nhau: không được (đã xác nhận).** Bên trong profile của ta, mọi cách áp thêm một profile (`sandbox-exec -p`, `-f`, `sandbox_init()`; profile cho phép hết lẫn chặt hơn) thất bại với `sandbox-exec: sandbox_apply: Operation not permitted` (log `forbidden-sandbox-reinit`). Đây là kiểm tra của kernel, profile không mở được. Lồng chỉ thành công khi profile ngoài là `(allow default)` trần; mọi biến thể có một luật `deny` đã thử đều hỏng (quan sát trên 3 biến thể, chưa phải quy luật đã chứng minh). Hệ quả: sandbox riêng của CLI không bao giờ chạy được bên trong profile của ta; worker luôn tắt nó, hoặc CLI phải tự chịu được việc sandbox riêng hỏng. **Câu quyết định cho lần chạy CLI thật** là: khi sandbox riêng tắt (hoặc khi nó bật và hỏng), CLI chạy tiếp hay từ chối chạy? Chạy tiếp: kết cục 1 còn mở. Từ chối kể cả khi có cờ tắt: kết cục 2. Cả hai đường đã có trong kết cục 1 và 2 ở trên và ADR-0003 điểm 6, nên không cần quyết định mới.
- **S-04, S-05, S-08, S-11: đạt với profile nháp** (S-04 30 thao tác bị chặn, 0 lọt; S-05 chưa thử IPv6 `::1`; S-08 chỉ đạt sau khi thêm hai luật của mục 6.2; S-11 chỉ có đối chứng âm, không biết dịch vụ nào là rào quyết định). S-07: survivor sống sót, tìm được bằng heuristic (mục 6.2, 16).
- **S-10: cơ chế đã rõ, phép thử đúng nghĩa chưa chạy** (keychain tạm, không phải keychain đăng nhập): ranh giới là file keychain, không phải mục (mục 6.2).
- **BLOCKED:** S-01, S-03 (cần CLI thật + tài khoản thử; stand-in đạt), S-06 (cần `codex` + API key thử), S-09 (cần máy có Docker Desktop hoặc Podman), S-10 đúng nghĩa (cần tài khoản macOS thử có keychain đăng nhập riêng).
- Không kết cục nào đạt được ở đây. Hai câu còn quyết định giữa 1, 2 và 3: vị trí credential `cli-login` (file có tên hay keychain đăng nhập) và phản ứng của CLI thật khi sandbox riêng tắt hay hỏng. (Cả hai đã được phần CLI thật trả lời, đoạn dưới.)

**Kết quả SP-01 phần CLI thật (2026-12-15, `claude` 2.1.346, macOS 27.2.1 arm64; ghi chú §10) và quyết định của PM.** Phần quyết định đã xong. Giới hạn của bằng chứng: một máy, một phiên bản CLI, mọi lần chạy đi qua proxy loopback của chủ máy (nên TLS trực tiếp, `com.apple.trustd`, host inference trực tiếp và làm mới token chưa quan sát), danh sách denial là cận dưới (ghi chú §10.1).
- S-01: PASS có điều kiện. CLI đăng nhập và trả `result` thành công chỉ khi profile mở `com.apple.SecurityServer` và cho đọc `login.keychain-db`; không cần file nào dưới `~/.claude` hay `~/.claude.json` (chứng minh với `--setting-sources project` và một lượt hỏi ngắn). Credential `cli-login` nằm trong login Keychain (suy ra gián tiếp, không đọc credential). Cần `CLAUDE_CODE_TMPDIR` trong workspace.
- S-02: lồng không được (như trước), nhưng CLI không từ chối chạy: sandbox riêng hỏng thì tự tắt và CLI chạy tiếp; tắt (mặc định) thì chạy bình thường. Kết cục 2 không xảy ra.
- S-03: PASS phần file. Hook `UserPromptSubmit`, server stdio `.mcp.json`, `core.fsmonitor` của git và tool Bash của agent đều chạy trong profile và cả sáu thao tác ngoài workspace đều bị chặn, kể cả khi Keychain đóng; 0 marker lọt. Phần mạng của payload chưa thử. Hook `SessionStart` không chạy được vì CLI không tạo được `~/.claude/session-env/<id>` (`EPERM` ở `mkdir`) trước khi chạy hook: đó là hệ quả phụ của sandbox, không phải bằng chứng chứa được; hook `SessionStart` của chính người dùng cũng cần ghi `session-env` (chưa thử riêng).
- S-10: phần đăng nhập thật trả lời (credential ở login Keychain, ranh giới là file keychain, không phải mục); phần mục mồi trong keychain đăng nhập: BLOCKED (luật PM cấm chạm keychain đăng nhập), nên ACL theo mục và hộp thoại nhắc chưa kiểm.
- S-06: một phần (chỉ phần không cần credential của `codex`). S-09: BLOCKED (cần container runtime).
- **Quyết định (PM, 2026-12-15, câu trả lời "SP-01: (a)"): chấp nhận kết cục 3 cho `cli-login` trên macOS `process`**, vì credential đòi mở toàn keychain đăng nhập. Hệ quả, theo chữ của kết cục 2: không có hồ sơ `process` cho `cli-login` trên macOS; node cá nhân macOS chỉ chạy agent bằng `api-key` qua `container`, và chỉ khi admin bật `allow_personal_nodes` (`WB_API_KEY_TO_PERSONAL_NODES`); `container` trên macOS còn chờ S-09 (ĐX-56), nên đường đó chưa được chứng minh. Một máy Mac chỉ có đăng nhập Claude sẵn có không chạy agent cô lập. Đường `cli-login` chỉ còn trên Linux (mục 6.1, còn chờ SP-02 câu 11, 13). Ma trận mục 4 đã sửa.
- **Việc mở, chưa quyết:** hồ sơ `process` macOS ở chế độ `api-key` với Keychain đóng (SP-01 §10.9 gợi ý, chưa kiểm). Cần một API key thử; đề xuất của kiến trúc sư: chạy lại S-01, S-03, S-04 ở chế độ `api-key` dưới profile không mở `SecurityServer`. Cách đọc fail closed của kiến trúc sư (không phải phần của câu trả lời PM): tới khi PM quyết sau phép thử đó, daemon macOS không báo capability `process` (04 §7.2). Ghi chú không ràng buộc cho profile đó: mục 6.2.
- Còn lại của SP-01 (không chặn quyết định): S-10 với mục mồi trên một tài khoản macOS thử (có thể đảo quyết định, mục 6.2), S-06 phần có API key, S-09.

## 8. Egress proxy và các lớp vượt rào

Proxy chạy trong tiến trình daemon, ngoài sandbox (vị trí và vòng đời: mục 04). Một listener Unix socket riêng mỗi execution, nên proxy biết execution và snapshot của mọi kết nối mà không cần xác thực thêm.

Hành vi:
- Proxy chuyển tiếp HTTP: `CONNECT host:port` cho HTTPS; HTTP thường dạng absolute URI chỉ khi `allowPlainHttp`. Không giải mã TLS của agent (không MITM) trong P0.
- Relay credential (chế độ `api-key`, ADR-0016, proposed, ĐX-59): listener thứ hai mỗi execution. Agent nói HTTP thường tới relay qua loopback (không có TLS nào của agent bị giải mã); relay gắn header thật và tự mở TLS tới nhà cung cấp, theo tám luật của ADR-0016 điểm 3, mỗi luật một ca SEC-34:
  1. upstream cố định là origin của nhà cung cấp mà adapter khai báo, cổng 443; header `Host` và request-target absolute-form bị bỏ qua;
  2. allowlist header; header xác thực (`authorization`, `x-api-key`, mọi tên xác thực của adapter) chỉ được mang đúng giá trị giữ chỗ, có bất kỳ header xác thực nào khác (kể cả đi kèm một header giữ chỗ đúng) thì từ chối;
  3. method và path chính xác sau chuẩn hoá (từ chối `..`, `%2e`, `%2f`, `//`); `/v1/messages/batches`, `/v1/files` và đường ngoài danh sách bị từ chối;
  4. không theo redirect;
  5. parse rồi serialise lại, không chuyển byte thô; `Content-Length` cùng `Transfer-Encoding` hay header lặp bất thường thì từ chối;
  6. giá trị giữ chỗ ngẫu nhiên 256 bit mỗi execution, so sánh thời gian không đổi;
  7. không log header hay body;
  8. daemon bỏ host của nhà cung cấp mô hình khỏi allowlist `CONNECT`, kể cả khi `network.allow` của snapshot chứa nó, nên agent không gửi được request nào tới nhà cung cấp dưới key của chính nó.
  Khi `relay_verified` tắt (giai đoạn tạm), không có relay: key nằm trong môi trường worker, chỉ cho người submit có `secret.write` (mục 4).
- Không bao giờ allowlist host nhận dữ liệu từ mọi khách hàng (dịch vụ telemetry dùng chung như Sentry, dịch vụ paste, lưu trữ object công khai): mỗi host như vậy là một đường tuồn dữ liệu. Worker đặt `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` nếu SP-02 câu 12 xác nhận biến tồn tại trên phiên bản ghim (**Chưa xác minh**), để CLI không cần host telemetry.
- Khớp `host:port` với `network.allow` (host chính xác hoặc `*.suffix`; cổng mặc định chỉ 443). Không khớp thì trả 403.
- Proxy tự phân giải DNS, chỉ cho host đã khớp allowlist; bỏ kết quả rơi vào dải private trừ khi `allowPrivateRanges` (chặn SSRF tới metadata cloud và dịch vụ nội bộ, kể cả khi host được phép trỏ DNS về IP nội bộ).
- Đọc ClientHello sau `CONNECT`: SNI phải trùng host của `CONNECT`, nếu không thì đóng. Không kiểm được header `Host` bên trong TLS (mục 16).
- Mỗi quyết định ghi log có cấu trúc (host, port, quyết định, byte, `execution_id`, `correlation_id`); mỗi denial tính vào `maxPolicyDenials`.
- Bổ sung 2026-12-25 (WB-010 phần C; luật đầy đủ ở `docs/specs/WB-010-tasks-c.md` mục 5):
  - Giới hạn mỗi execution: 64 kết nối; 16 KiB phần đầu request; 10 s cho phần đầu, phân giải tên và kết nối.
  - Một tên phân giải ra nhiều địa chỉ mà một địa chỉ không được phép thì cả kết nối bị từ chối (thay cho "bỏ kết quả" ở trên).
  - Luôn từ chối, kể cả khi `allowPrivateRanges`: loopback, link-local, 0.0.0.0/8, `::`, multicast, broadcast, 240.0.0.0/4, 64:ff9b:1::/48, và địa chỉ metadata fd00:ec2::/32, fd20:ce::254 (hai mục này chưa xác minh), 100.100.100.200, 168.63.129.16, 192.0.0.192.
  - Chỉ khi có cờ: RFC 1918, 100.64.0.0/10, 198.18.0.0/15, ULA, và mọi địa chỉ trên giao diện mạng của node. Địa chỉ IPv4 nằm trong IPv6 được tách ra và kiểm như IPv4.
  - Log của node (thay cho "mỗi quyết định ghi log" ở trên): mỗi lời từ chối một dòng, và mỗi kết nối được phép một dòng khi kết thúc. Mỗi loại tối đa 100 dòng trong 10 s mỗi execution, phần hơn gộp vào một dòng có tổng số. Trong event `policy.denied`, `denials` là số lời từ chối từ event trước (06 §4); tổng là phép cộng qua các event. `maxPolicyDenials` tính mọi lời từ chối.
  - Daemon chết đột ngột thì mất các lời từ chối sau event cuối (thường tối đa khoảng 10 s; lâu hơn nếu spool đang đầy), nên tổng chỉ là cận dưới. Dấu hiệu: `WORKER_EXITED` không có cả `exitCode` lẫn `signal`. Điều này xảy ra được cả với execution Completed, khi event kết thúc đã vào spool trước lúc daemon chết.
  - Hai giới hạn đã biết ở phần C: `CONNECT` tới một cổng được phép vẫn mang được HTTP thường (đã đóng bằng bước đọc ClientHello, gạch đầu dòng 2026-12-27 dưới đây); riêng cổng 80, `CONNECT` bị từ chối khi không có `allowPlainHttp`; địa chỉ công khai mà cloud gán cho node qua NAT không được nhận ra là của node.
- Bổ sung 2026-12-27 (đã dựng, việc T7, có trên main: `crates/wb-daemon/src/egress.rs` và `egress/hello.rs`; WB-012 12E-01 đến 12E-06, 12E-22 đã nghiệm thu; luật đầy đủ ở `docs/specs/WB-012-tasks-2.md` 3.2), bước đọc ClientHello:
  - Sau `200` của `CONNECT`, proxy đọc tối đa 16 KiB trong 10 s từ phía agent. Chưa có kết luận thì không byte nào đi theo chiều nào.
  - Qua khi: ClientHello có đúng một SNI, trùng host của chính `CONNECT` đó (không phải một mục wildcard của allowlist); hoặc HTTP/1.x thường khi có `allowPlainHttp`. Mọi trường hợp khác, kể cả không có SNI, thì đóng và tính là một denial, không có 403 vì `200` đã gửi. Agent im lặng hoặc dừng giữa chừng thì chỉ đóng, không tính.
  - Giới hạn đã biết: sau ClientHello đầu tiên tunnel không được đọc nữa; tên bên trong ClientHello mã hoá (ECH) không thấy được, chỉ so tên bên ngoài; header `Host` của HTTP thường trong tunnel không được so. Host dùng chung hoặc CDN chọn trang đích theo header `Host` bên trong TLS: agent gửi SNI đúng tên được phép rồi vẫn tới được một trang khác trên cùng hạ tầng đó, không cần server được phép hợp tác, và proxy không thấy. TLS tới một địa chỉ IP không có SNI nên bị đóng, kể cả khi có `allowIpLiterals`.

| Lớp vượt rào | Ví dụ | Chặn bằng |
|---|---|---|
| DNS | agent mã hoá dữ liệu vào tên miền, gửi truy vấn tới resolver | Linux và container: không có route tới resolver (net namespace, `--network none`); macOS: chặn `mach-lookup` dịch vụ DNS hệ thống và UDP 53 (S-05 xác nhận). Proxy chỉ phân giải tên đã được phép |
| IP trực tiếp | tool bỏ qua biến proxy, nối thẳng IP | không có route (6.1, 6.4); SBPL chỉ cho `localhost:<cổng proxy>`; proxy từ chối `CONNECT` tới IP literal trừ khi `allowIpLiterals` |
| CONNECT | tunnel tới host được phép nhưng cổng khác (22), hoặc host khác qua domain fronting | cổng phải nằm trong allowlist; so SNI với host; host ngoài danh sách bị 403 |
| Giao thức khác | UDP, QUIC (HTTP/3), IPv6 | không có route; proxy chỉ nói TCP |
| Dịch vụ cục bộ | Postgres hoặc socket Docker trên máy node | Linux: loopback của namespace tách khỏi host, socket Docker không mount; macOS: SBPL chỉ cho đúng cổng và socket proxy |
| Bỏ qua biến proxy | thư viện không đọc `HTTPS_PROXY` | thất bại kín (không có route), không phải vượt rào |

Host bắt buộc của CLI (đăng nhập, làm mới token) cho `cli-login`: S-01 trên macOS (2026-12-15) chỉ thấy `api.anthropic.com` và host nhật ký Datadog qua `CONNECT`; host inference trực tiếp và làm mới token chưa quan sát (SP-01 §10.8). `cli-login` giờ chỉ còn trên Linux, nên danh sách này cần chạy lại trên Linux (SP-02 câu 11, 13). Biến tắt traffic không thiết yếu: xem gạch đầu dòng về host dùng chung ở trên.

## 9. Secret và BYOM

Theo ADR-0007; mục này thêm đường lấy và tiêm.

- **Lưu**: `SecretRef` (mục 07) giữ giá trị mã hoá envelope: mỗi secret một data key, mã hoá AEAD với dữ liệu kèm là `id` và scope của secret (chặn đổi chỗ bản mã giữa hai hàng); data key bọc bằng khoá chủ đọc từ file mà biến `WB_MASTER_KEY_FILE` trỏ tới (secret của compose, mục 01 §9.1; không đặt giá trị khoá thẳng vào biến môi trường vì lộ qua `docker inspect`), KMS về sau, không bao giờ trong DB (ADR-0011). Xoay khoá chủ = bọc lại data key (lệnh quản trị), không đổi giá trị secret. API chỉ ghi; đọc trả metadata (tên, scope, thời điểm đặt, 4 ký tự cuối).
- **Không đi qua outbox**: `DISPATCH_TASK` chỉ mang `secretRef`. Daemon gọi `FetchSecret(executionId, fence, secretRefId)` (mục 06 §13) trên kết nối mTLS: key `api-key` ngay trước khi spawn, token git trước clone. Control plane chỉ trả khi đủ mọi điều kiện: execution ở `assigned`; `node_id` của execution là node của chứng chỉ phiên; `fence` bằng fence hiện tại; `lease_expires_at > now()`; chưa có lần lấy nào cho cùng (execution, fence, ref) (bảng `secret_fetch`, mục 07); node loại `shared` (hoặc `allow_personal_nodes` với key `api-key`); và ref là một trong hai: `credential.secretRef` của snapshot khi `credential.mode = api-key`, hoặc `project.repo_secret_ref_id` của chính project của execution khi node là `shared` (token git chỉ cho node dùng chung, chỉ trước spawn). Mỗi lần trả ghi audit `secret.used`; mỗi lần từ chối ghi `secret.denied`.
- **Trên node**: giá trị chỉ nằm trong bộ nhớ daemon (relay credential cho key, credential helper của git cho token) tới khi worker thoát hoặc clone xong, rồi bị ghi đè; không vào spool, không vào workspace, không vào file, không vào sandbox (ADR-0016, proposed, ĐX-59). Tới khi SP-02 câu 10 xác nhận relay chạy với CLI ghim (hoặc nếu spike trượt), chế độ `api-key` chỉ chạy cho người submit có `secret.write` và key nằm trong môi trường worker; khi đó key nằm trong sandbox, và redaction chỉ là lưới an toàn. Kiểu Rust giữ secret là newtype không in được (`Debug` và `Display` ra `[REDACTED]`).
- **Môi trường tiến trình đọc được bởi tiến trình cùng user** (SP-01, S-08): trên macOS, mọi tiến trình cùng uid (không phải platform binary) đọc được env và argv của nhau qua `KERN_PROCARGS2`; trên Linux, `/proc/<pid>/environ` cùng uid cũng vậy theo quy tắc thường của kernel (không đo trong spike nào). Daemon chạy bằng user của chủ node, nên luật là:
  - Key `api-key` không bao giờ nằm trong env hay argv của daemon. Daemon nhận key trong response của `FetchSecret` trên kênh mTLS và chỉ giữ trong bộ nhớ (ADR-0011 điểm 3, ADR-0016 điểm 1); không có cấu hình nào nhận key qua biến môi trường, argv hay file. Daemon không đặt key vào env của tiến trình con nào, trừ giai đoạn tạm `credentialInjection = env`. Bí mật khác của daemon cũng không qua env hay argv: token enroll qua stdin hoặc file (ADR-0017 điểm 6), khoá riêng trong file `0600`.
  - Giai đoạn tạm `credentialInjection = env` (ADR-0016 điểm 6): key nằm trong env của worker. Agent của execution khác trên cùng node không đọc được env đó vì pid namespace (Linux `process`, `container`) hoặc hai luật `process-info`/`kern.proc` của profile macOS (mục 6.2). Tiến trình ngoài sandbox của chính chủ node đọc được; đó là vùng tin cậy của chủ node (mục 16).
  - Token git (mục 9a) nằm trong env của tiến trình git; clone chỉ chạy trên node dùng chung (Linux), nơi agent chạy trong `container` với pid namespace riêng.
  - Key mà chủ node tự `export` trong shell, IDE hay ứng dụng khác của họ nằm ngoài tầm kiểm soát của platform; trên macOS, chỉ hai luật của mục 6.2 ngăn agent trong sandbox đọc nó. Vì vậy hai luật đó là điều kiện bắt buộc của hồ sơ `process` macOS, có test (SEC-50). Tài liệu cài đặt node cá nhân khuyên không `export` key nhà cung cấp trong môi trường đăng nhập.
- **Không vào prompt**: biến mẫu của prompt không tham chiếu được `SecretRef` (kiểm lúc lưu `AgentDefinition`); control plane không bao giờ ghép secret vào chuỗi gửi cho agent.
- **Redaction hai lớp** (cũng là luật redaction log của mục 09):
  1. Daemon, trước khi spool hoặc upload: thay giá trị chính xác của mọi secret mà execution dùng, cùng dạng base64 (cả ba độ lệch căn) và URL-encoded của chúng, trên luồng đã ghép với cửa sổ chồng (mục 06 §11); cộng mẫu chung (khoá API của nhà cung cấp, `AKIA...`, token GitHub, khối PEM private key, JWT). Áp cho payload event, log của worker, transcript của agent, và nội dung artifact dạng văn bản. Artifact bị sửa thì hash tính sau khi redact và metadata ghi `redacted: true`.
  2. Control plane, trước khi ghi DB hoặc log: so khớp chính xác với mọi secret của organization và mọi key cấp cài đặt (`organization_id` rỗng), cộng cùng bộ mẫu. Artifact nhị phân không quét (mục 16).
  - Redaction là lưới an toàn cho tai nạn, không phải kiểm soát chống agent thù địch: agent đọc được secret thì mã hoá lạ được. Kiểm soát thật là secret không vào sandbox.
- `cli-login`: platform không đọc, chép, lưu hay truyền credential CLI (ADR-0007). Daemon không biết giá trị nên lớp 1 chỉ có mẫu chung.

## 9a. Clone repo trên node dùng chung (SR-06)

Mục này sở hữu luật; mục 04 §9.1 và 01 §5.4 dẫn về đây. Clone chạy ngoài sandbox của agent nhưng vẫn là xử lý dữ liệu không tin cậy (URL do maintainer đặt, nội dung repo do bất kỳ ai đặt).

- `project.repo_url` chỉ nhận `https://`. Control plane kiểm lúc lưu; daemon kiểm lại. Không `file://`, `ssh://`, `git://`, không đường dẫn cục bộ. Host không rỗng. Không userinfo (`user:token@`), không khoảng trắng hay ký tự điều khiển, tối đa 2048 byte. `WorkspaceDescriptor` của `DISPATCH_TASK` kiểm cùng luật (WB-001 §10, D29). Lúc lưu, từ M1 control plane siết thêm (WB-003, 2026-12-15, review bảo mật phần B; chỉ ở tầng `wb-server`, vì `wb-domain` là C2 đã đóng băng): không ký tự bidi, không `[` chưa đóng ở host, không query (`?`), không fragment (`#`). Host là IP literal hay phân giải vào dải riêng không bị từ chối lúc lưu; kiểm tra mạng lúc clone ở gạch dưới từ chối nó (M2 trở đi).
- Host của URL đi qua cùng kiểm tra dải riêng của egress proxy (mục 8): DNS phân giải bởi proxy, kết quả rơi vào loopback, RFC1918, link-local, ULA hay metadata cloud bị từ chối. Clone chạy qua egress proxy với allowlist chỉ đúng host đó, cổng 443.
- Tiến trình git chạy trong một hồ sơ hạn chế cùng công nghệ với hồ sơ `container` hoặc `process` của node: chỉ ghi `repo/` của attempt, không đọc thư mục dữ liệu của daemon hay home, mạng chỉ qua proxy.
- Cấu hình git cố định, truyền bằng `-c` và biến môi trường, `GIT_CONFIG_NOSYSTEM=1`, `HOME` rỗng: `protocol.allow=never`, `protocol.https.allow=always`, `http.followRedirects=false`, `core.hooksPath=/dev/null`, `core.symlinks=true` (symlink được tạo như link, không theo), `submodule.recurse=false`, `GIT_LFS_SKIP_SMUDGE=1`, `GIT_TERMINAL_PROMPT=0`. Không clone đệ quy submodule.
- Token: không bao giờ trong URL hay `http.extraHeader` (header đó gửi cho mọi host, kể cả sau redirect). Token đi qua một credential helper chỉ trả token cho đúng host của `repo_url`. Token chỉ nằm trong bộ nhớ của helper và biến môi trường của tiến trình git, bỏ ngay sau clone.
- Giới hạn: thời gian 10 phút, kích thước `repo/` theo `limits.maxFileBytes` và giới hạn workspace (đề xuất). Phiên bản git tối thiểu do ticket triển khai ghim theo bản vá bảo mật mới nhất lúc viết mã (**Chưa xác minh** số phiên bản; ví dụ lớp lỗ hổng clone gây thực thi mã như CVE-2024-32002).
- Node dùng chung bắt buộc runtime rootless (mục 6.4).

## 10. PKI mTLS, enrollment, thu hồi

Theo ADR-0002 và Q-11.

- **CA nội bộ**: một CA (ECDSA P-256) sinh khi cài control plane; khoá riêng mã hoá bằng khoá chủ như secret. Chứng chỉ server của listener gRPC do chính CA này ký, với EKU chỉ `serverAuth` và SAN DNS hoặc IP bằng host của `WB_NODE_GATEWAY_URL`. Daemon tin CA này làm gốc duy nhất (dấu vân tay ghim trong token), không dùng kho CA của hệ điều hành, và kiểm bằng verifier chuẩn của `rustls`: chuỗi, hạn, hostname, EKU. Không chỉ so dấu vân tay (ADR-0017 điểm 3).
- **Chứng chỉ client do CA ký**: CA bỏ qua mọi trường của CSR trừ public key P-256; đặt SAN URI `urn:wb:node:<node_id>`, EKU chỉ `clientAuth`, `CA:false`. CSR chỉ được parse sau khi token hợp lệ, tối đa 4 KiB. Control plane từ chối chứng chỉ client không có `clientAuth`, nên chứng chỉ server không dùng được làm chứng chỉ node và ngược lại (ADR-0017 điểm 2).
- **EKU luôn có mặt** (SP-03 câu 1, 5): verifier của `rustls`/webpki coi chứng chỉ KHÔNG có extension EKU là "mọi mục đích" và chấp nhận nó ở cả hai chiều; chỉ chứng chỉ có EKU mà thiếu mục đích đúng mới bị từ chối ở TLS. Vì vậy: (1) CA luôn đặt EKU cho mọi chứng chỉ nó ký (`serverAuth` cho chứng chỉ server, `clientAuth` cho chứng chỉ node), có test của CA; (2) layer xác thực của listener node kiểm tường minh rằng chứng chỉ client có extension EKU chứa `clientAuth`, như lớp phòng thủ thứ hai.
- **Enrollment token**: người có quyền tạo (`node.enroll_shared` hoặc `node.enroll_personal`) nhận một chuỗi hiển thị một lần, dạng `wbenroll1.<base64url{url, ca_sha256, node_type}>.<secret 256 bit>`. DB chỉ lưu SHA-256 của phần secret, kèm loại node, chủ (với node cá nhân là người tạo), scope workspace, hạn (mặc định 1 giờ). Dùng một lần: đánh dấu đã dùng bằng một câu cập nhật có điều kiện, nên hai daemon dùng cùng token chỉ một bên thành công. Cùng transaction đó kiểm lại người tạo: còn hoạt động và còn đủ quyền và scope mà token cần (WB-008, 2026-12-22). Token đăng ký lại (mang `node_id`) chỉ do chủ node cá nhân hoặc admin cài đặt (node dùng chung) tạo; enroll bằng token đó đặt serial mới và xoá serial trước (ADR-0017 điểm 1). Daemon đọc token từ stdin hoặc file, không từ argv.
- **Kích hoạt node dùng chung**: node `shared` mới enroll ở `pending` (kết nối được, không nhận dispatch) tới khi admin cài đặt gọi `POST /nodes/{nodeId}/activate` (audit `node.activated`). Node cá nhân vào `online` ngay (ADR-0017 điểm 5).
- **Chuyển trạng thái của node** (ADR-0017 điểm 7):
  - Mỗi lần enroll ghi `enrolled_at` và `pubkey_sha256` (SHA-256 của public key trong CSR); `wb-daemon status` in cùng giá trị, UI hiện nó ở màn hình kích hoạt.
  - `activate` chỉ nhận node `shared` ở `pending` có `enrolled_at`, với `pubkeySha256` trong body bằng giá trị hiện tại.
  - Enroll lại node `shared` đưa nó về `pending` và xoá `activated_at`, `activated_by`; node `personal` về `online`.
  - Enroll lại không bao giờ gỡ `disabled`. Chỉ `POST /nodes/{nodeId}/enable` gỡ được: `node.revoke`, hoặc chủ node khi `disabled_by` là chủ node.
  - Enroll lại đặt mọi `DISPATCH_TASK` ở `sent` chưa có biên nhận của node thành `expired` trong cùng transaction, vì máy mới có `commands.log` rỗng; hàng `pending` chưa rời control plane nên giữ nguyên.
  - Bổ sung 2026-12-22 (WB-008): gia hạn cũng cập nhật `pubkey_sha256`, vì `wb-daemon status` in khoá hiện tại. Bật lại xoá `activated_at` và `activated_by`, nên node `shared` phải được kích hoạt lại. Admin vô hiệu một node mà chủ node đã vô hiệu thì `disabled_by` đổi thành admin. Ở P0 hạn 7 ngày của chứng chỉ node là cố định; chỉ bản build test đổi được. Vòng đời CA và khoá chủ: ADR-0026.
  - Hai phiên khác `bootId`: message của phiên cũ trong một chu kỳ heartbeat đầu sau `Hello` mới bị bỏ, không tính là dùng trùng danh tính, vì có thể là dữ liệu daemon đã chết để lại trong socket. Message đến sau đó thì vô hiệu node (ADR-0027, PM duyệt 2026-12-22).
  - Vô hiệu tự động (`node.cert_reuse`, `node.duplicate_session`) để `disabled_by` rỗng và ghi `disabled_at`. Bật lại một node như vậy chỉ được sau khi nó đã đăng ký lại (`enrolled_at > disabled_at`), nếu không thì 409 `conflict.reenroll_required`: khoá có thể đã bị sao chép, nên phải thay trước (security-reviewer, 2026-12-22).
- **Đăng ký**: daemon sinh khoá riêng tại chỗ, nối TLS chỉ xác thực server (kiểm fingerprint trong token, không TOFU), gọi `Enroll(token, csr, node_info)`. Control plane ký chứng chỉ client: SAN URI `urn:wb:node:<node_id>`, hạn 7 ngày (cố định ở P0, WB-008). Khoá riêng không rời máy node; lưu file quyền 0600 trong thư mục trạng thái của daemon.
- **Listener**: một listener gRPC; chứng chỉ client tuỳ chọn ở tầng TLS (`client_auth_optional`), một tower layer (`Server::layer`, không phải `tonic` interceptor: interceptor phía server không thấy tên method) bắt buộc chứng chỉ hợp lệ cho mọi method trừ `Enroll`; `Enroll` giới hạn tần suất theo IP. Layer dùng allowlist sinh từ `FileDescriptorSet` nhúng trong binary: mọi đường dẫn đầy đủ `/<package>.<Service>/<Method>` là `CertRequired` trừ đường dẫn đầy đủ của `Enroll`; đường dẫn lạ mặc định `CertRequired`; khởi động thất bại nếu một mục allowlist không có trong descriptor; so đường dẫn đầy đủ, không so tên method ngắn (method `Enroll` của service khác không thành ẩn danh). Layer không đặt danh tính node cho `Enroll` kể cả khi client gửi chứng chỉ; handler `Enroll` không tin chứng chỉ. Thiếu chứng chỉ: `UNAUTHENTICATED`; chứng chỉ hợp lệ nhưng không có SAN `urn:wb:node:`: `UNAUTHENTICATED`. Chứng chỉ có mà sai (CA khác, hết hạn, EKU sai) bị từ chối ở TLS, không bị hạ xuống ẩn danh, kể cả với `Enroll`; daemon enroll không kèm identity cũ (mục 04 §6). Đã xác minh bởi SP-03 với `tonic` 0.14.10 (macOS arm64, còn chạy lại trên Linux); phương án lùi của ADR-0014 (cổng riêng cho `Enroll`) không cần, trừ khi lần chạy Linux khác kết quả.
- **Gia hạn**: ở 2/3 thời hạn, daemon sinh khoá mới, gửi CSR qua kênh đang mở. Hàng `ExecutionNode` giữ serial hiện tại và serial trước (chồng lấn tới khi chứng chỉ cũ hết hạn). Node offline quá hạn chứng chỉ phải đăng ký lại bằng token mới.
- **Kiểm mỗi kết nối và mỗi command**: chuỗi tới CA, EKU `clientAuth`, `node_id` lấy từ SAN, trạng thái node khác `disabled` (cột `execution_node.status`, mục 07), serial khớp `cert_serial` hoặc `prev_cert_serial`. Không CRL, không OCSP: chứng chỉ ngắn hạn cộng kiểm DB. Chứng chỉ gắn với kết nối, không với request: mọi request và stream trên một kết nối thấy cùng chứng chỉ của lần bắt tay (SP-03). Vì vậy vô hiệu node hay đổi serial chỉ có tác dụng trên kết nối đang mở nhờ kiểm DB theo từng command và đóng stream, không nhờ TLS.
- **Phát hiện chứng chỉ bị dùng lại** (ADR-0017 điểm 4): kết nối đầu tiên bằng `cert_serial` ghi `cert_first_used_at`. `RenewCertificate` xác thực bằng `prev_cert_serial` sau thời điểm đó thì vô hiệu node, audit `node.cert_reuse`; trước thời điểm đó là thử lại hợp lệ (daemon mất chứng chỉ mới trước khi ghi xong). Phiên mới luôn thay phiên cũ; nếu phiên cũ vẫn gửi message sau khi `Hello` của phiên mới khác `bootId` đã được nhận, hai tiến trình đang dùng cùng danh tính: vô hiệu node, audit `node.duplicate_session`. Daemon bị kill rồi khởi động lại không chạm luật này. Sau `RenewCertificate`, daemon nối lại ngay bằng chứng chỉ mới; khi `cert_first_used_at` đã có, kết nối mới bằng `prev_cert_serial` bị từ chối và phiên còn mở bằng serial đó bị đóng. Giới hạn đã biết: bản sao danh tính chép cả `bootId` thì luật hai phiên không phân biệt được với một lần nối lại (ticket PH-04 của mục 10 §13).
  - Ngoại lệ (security-reviewer và PM, 2026-12-23, `00-gaps.md` "Duyệt lần 30"; ghi chú của ADR-0027): `Hello` hay `RenewCertificate` bằng `prev_cert_serial` đến từ chính lần chạy đó của daemon (cùng `bootId`), trên kết nối mở trước kết nối đầu tiên dùng `cert_serial`, thì không vô hiệu node: trả `unavailable`, audit `node.cert_refused`, đóng kết nối. Đó là gói tin cũ bị giữ lại trên đường mạng.
- **Thu hồi** (UI gọi là "vô hiệu"): đặt trạng thái `disabled`; stream đang mở đóng ngay; lease của node đó xử lý như lease hết hạn (ADR-0005 quyết định 7). Audit `node.disabled`. Lộ khoá node = thu hồi + đăng ký lại.
- **Ràng buộc triển khai**: mTLS phải đi thẳng tới control plane. Edge kết thúc TLS (ví dụ proxy HTTP/2 của CDN) làm mất chứng chỉ client; listener gRPC cần edge chuyển tiếp TCP (L4) hoặc không có edge. Mục 01 ghi vào cấu hình triển khai.

```mermaid
sequenceDiagram
  participant A as Admin hoặc chủ node (UI)
  participant CP as Control plane
  participant D as Daemon
  A->>CP: tạo enrollment token (loại, scope)
  CP-->>A: wbenroll1... (hiện một lần), audit node.token_created
  A->>D: wb-daemon enroll (token qua stdin)
  D->>D: sinh khoá, CSR
  D->>CP: TLS (CA ghim, kiểm chuỗi, hostname, EKU serverAuth), Enroll(token, csr, node_info)
  CP->>CP: kiểm hash token, chưa dùng, chưa hết hạn, đánh dấu đã dùng, rồi mới parse CSR
  CP-->>D: chứng chỉ client 7 ngày (EKU clientAuth), node_id, audit node.enrolled
  D->>CP: mTLS, mở bidi stream (ADR-0002)
  Note over CP: node shared ở pending tới khi admin kích hoạt
  A->>CP: activate(pubkeySha256 đã đối chiếu với wb-daemon status)
  CP->>CP: node shared, pending, có enrolled_at, pubkeySha256 khớp, rồi online
```

## 11. Xác thực người dùng vào API và UI (Q-22)

- Tài khoản cục bộ của control plane. Mật khẩu băm Argon2id phiên bản 0x13, lưu dạng chuỗi PHC, tham số m=19456 KiB, t=2, p=1 (WB-003, 2026-12-15). Nguồn: OWASP Password Storage Cheat Sheet, đọc ngày 2026-12-15 (commit nguồn `4d7a5dbd`, 2026-12-13): "Use Argon2id with a minimum configuration of 19 MiB of memory, an iteration count of 2, and 1 degree of parallelism." security-reviewer ký các con số này. Tham số nằm trong chuỗi PHC, nên nâng về sau không làm hỏng hash cũ. Băm chạy ngoài luồng async, có giới hạn số lượt đồng thời; email không tồn tại vẫn được so với một hash giả, để thời gian không lộ email có tồn tại hay không.
- Luật mật khẩu mới: ít nhất 12 ký tự (Unicode scalar), tối đa 1024 byte, không chỉ có khoảng trắng, không trùng email, không có trong danh sách mật khẩu phổ biến đóng gói sẵn (so chữ thường). Danh sách lấy từ SecLists `xato-net-10-million-passwords-100000.txt`, chỉ giữ mục từ 12 ký tự; giấy phép dữ liệu "public domain" mới thấy qua nguồn thứ cấp (**Chưa xác minh**), PM hoặc EM quyết trước khi phát hành (WB-004 PM-7).
- Admin đầu tiên (căn chỉnh 2026-12-15 theo WB-003 T-5, cùng mục 01 §9.1 và ADR-0010): lệnh `wb-server admin create --email <email> --display-name <tên>`. Mật khẩu không bao giờ là tham số dòng lệnh. stdin là terminal: hỏi hai lần, không hiện ký tự gõ, khác nhau thì từ chối. stdin không phải terminal: đọc đúng một dòng. Lệnh tạo admin cài đặt mỗi lần chạy (không chỉ khi chưa có user), và là cách duy nhất tạo admin cài đặt (WB-003 PM-4 (a)); cũng là cách khôi phục khi admin tự khoá mình. Không có tài khoản mặc định.
- Session: token ngẫu nhiên 256 bit (32 byte từ CSPRNG của hệ điều hành) mã hoá base64url không padding (43 ký tự), là giá trị cookie `wb_session`. Đăng nhập đặt `Set-Cookie: wb_session=<giá trị>; HttpOnly; Secure; SameSite=Lax; Path=/`, không `Domain`, `Max-Age`, `Expires` (server quyết hạn). Đăng xuất và đổi mật khẩu xoá cookie bằng cùng thuộc tính cộng `Max-Age=0`. `Secure` chỉ vắng mặt, ở cả hai header, khi `WB_PUBLIC_URL` là `http` trên host loopback; với `https` luôn có `Secure`. Quyết định chỉ đọc cấu hình, không đọc request, `Host` hay header chuyển tiếp (WB-003 D-3, 2026-12-22). Sau proxy: đặt `WB_PUBLIC_URL` là địa chỉ `https://` và không viết lại `Host` hay `Origin`. DB lưu SHA-256 dạng hex chữ thường của giá trị cookie (`user_session.id`), không lưu token. Cookie sai dạng (`^[A-Za-z0-9_-]{43}$`) coi như không có session, không truy vấn DB. Giá trị cookie không bao giờ vào log, DB hay audit.
- Hạn session: tuyệt đối 12 giờ, nhàn rỗi 30 phút (theo mức ASVS L2), cấu hình bằng `WB_SESSION_ABSOLUTE_TTL_SECONDS` và `WB_SESSION_IDLE_TTL_SECONDS` (mục 01 §9.1). Mọi quyết định hết hạn dùng đồng hồ Postgres. `last_seen_at` ghi tối đa mỗi `min(60, nhàn rỗi / 2)` giây (ít nhất 1 giây) (WB-003 T-3). Đổi token khi đăng nhập (cookie session hợp lệ gửi kèm bị thu hồi trước); đăng xuất và đổi mật khẩu huỷ session phía server.
- CSRF (WB-003 2.10 bước 4): mọi request có method khác GET và HEAD phải có header `Origin` đúng bằng origin của `WB_PUBLIC_URL`; khi host đó là `127.0.0.1` hoặc `localhost`, dạng loopback kia cùng scheme và cổng cũng được nhận. Thiếu hoặc khác: 403 `request.origin_mismatch`. Request có body (`Content-Length` lớn hơn 0 hoặc có `Transfer-Encoding`) phải có `Content-Type: application/json` (cho phép tham số như `charset=utf-8`), nếu không thì 415; POST không body không cần `Content-Type`. Body tối đa 64 KiB, lớn hơn thì 413.
- Header `Host` (WB-003 2.10 bước 3) phải là một trong: authority của `WB_PUBLIC_URL`, `127.0.0.1:<cổng nghe>`, `localhost:<cổng nghe>`; nếu không thì 421, áp cho mọi route kể cả `/healthz`, `/readyz`, `/metrics` (probe và scraper của compose phải gửi một host hợp lệ, WB-004). Lý do: DNS rebinding cho một trang web lạ gọi được API local qua trình duyệt của người dùng.
- Vô hiệu người dùng (`POST /users/{userId}/disable`) thu hồi mọi session của họ trong cùng transaction; đặt lại mật khẩu cũng vậy.
- Chống dò (WB-003 T-6, T-8): trong bộ nhớ của một tiến trình `wb-server`. Theo email: sau `WB_LOGIN_FAIL_LIMIT` (mặc định 5) lần sai liên tiếp, mọi lần thử trả 429 kèm `Retry-After` tới `lần sai cuối + min(2 s × 2^(số lần sai − giới hạn), 900 s)`; mật khẩu đúng cũng không qua trong thời gian đó; thành công thì đặt lại; lần thử bị chặn không tính là lần sai. Theo địa chỉ: tối đa `WB_LOGIN_ADDR_PER_MINUTE` (mặc định 20) lần thử trong mọi cửa sổ 60 giây. Mỗi bảng tối đa 100 000 mục, đầy thì bỏ mục cũ nhất. Mất khi restart (chấp nhận). Thông báo lỗi không phân biệt "sai user", "sai mật khẩu" và "user bị vô hiệu": cùng một body 401. Mọi lần đăng nhập tới bước kiểm mật khẩu ghi audit (§12).
- Sửa sau review phần A (WB-003, 2026-12-15, mục 10 của `docs/specs/WB-003-tasks.md`; hợp đồng 2.8): bước kiểm giữ chỗ lần thử như một lần sai tạm, nên N lần đoán song song cho một email không cùng lọt giới hạn; thành công thì xoá. IPv6 tính theo tiền tố /64, IPv4 ánh xạ trong IPv6 tính như IPv4. Mục hết hạn bị dọn trước, đầy thì bỏ mục ít dùng gần đây nhất qua một chỉ mục; không quét cả bảng khi giữ mutex. Lần thử bị chặn không tra user và không băm. `POST /me/password` dùng cùng bộ chống dò (email người gọi và địa chỉ socket, bộ đếm chung với đăng nhập); bị chặn thì trả đúng body 403 của "sai mật khẩu hiện tại", không băm.
- Đua đăng nhập (sửa sau review phần A): transaction đăng nhập bắt đầu bằng compare-and-set trên `app_user` (hash vẫn là hash vừa kiểm, trạng thái `active`), nên đặt lại, đổi mật khẩu hay vô hiệu commit trong lúc băm thì thắng. Đổi mật khẩu cũng compare-and-set, hash đã đổi thì 409. Tạo user và đặt lại mật khẩu băm trước khi mở transaction, không giữ kết nối DB trong lúc băm.
- Timeout HTTP (sửa sau review phần A): đọc body 10 s (400, thông báo cố định), mỗi request 30 s (500, log `kind` `request_timeout`), drain 30 s sau SIGTERM. Không có timeout đọc header ở M1 (§16).
- Địa chỉ client (WB-003 T-8): chỉ lấy địa chỉ peer của socket, bỏ qua `X-Forwarded-For` và `Forwarded`. Hạn chế đã biết: sau một reverse proxy ở biên, mọi client có cùng một địa chỉ, nên giới hạn theo địa chỉ và `client_ip` trong audit yếu ở cài đặt hosted. Danh sách proxy tin cậy là thiết kế riêng của ticket triển khai hosted.
- Vỏ Tauri dùng cùng cookie session trong webview. Local: cùng cơ chế với một tài khoản admin.
- SSE của UI đi qua cùng session và cùng kiểm quyền `run.read`.
- Header của web UI: `Content-Security-Policy: default-src 'self'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; form-action 'self'; base-uri 'none'`. Lý do: output của agent hiển thị trong UI; markdown chứa ảnh trỏ ra ngoài sẽ làm trình duyệt gửi dữ liệu đi (mục 13).
- Response tĩnh của web UI (WB-005, ADR-0024; fallback của router, không phải route API, nên ngoài CI-08; không cần session, không chứa dữ liệu; luật `Host` 421 vẫn áp): chỉ GET và HEAD; `/api` và `/api/...` luôn trả 404 JSON; `/assets/<tên>` trả file đã nạp lúc khởi động hoặc 404 JSON; đường dẫn khác trả `index.html`. Mọi response tĩnh mang CSP ở dòng trên, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`; `Cache-Control: no-cache` cho `index.html` và file không có hash, `Cache-Control: public, max-age=31536000, immutable` cho file có hash trong tên (luật hash: WB-005-tasks 2.3).
- Response API (WB-005 M-1, PM duyệt 2026-12-16): response nào chưa có `Cache-Control` thì nhận `Cache-Control: no-store` ở lớp ngoài cùng của router, gồm 200, 401, 404, 421 và mọi method, để không cache nào giữ session, danh sách user hay lỗi. Response tĩnh giữ giá trị riêng ở trên. Không đổi route, `openapi.json` hay C5.
- HSTS không có ở M1: listener của `wb-server` là HTTP (loopback, hoặc sau edge proxy). Front TLS của cài đặt hosted phải thêm `Strict-Transport-Security` (việc của ticket triển khai hosted).
- Response nội dung evidence (`/evidence/{id}/content`) có header riêng: `Content-Security-Policy: sandbox; default-src 'none'`, `X-Content-Type-Options: nosniff`, `Content-Disposition: attachment`, và `Content-Type` do server chọn (mục 07 §8). Nhờ vậy một file `text/javascript` do agent tạo không nạp được làm script dù `default-src 'self'`.
- Vỏ Tauri chỉ cho điều hướng trong origin đã cấu hình; link ngoài mở bằng trình duyệt hệ thống, không mở trong webview.
- Ngoài P0: OIDC, token truy cập cá nhân cho tự động hoá (CLI ngoài P0, Q-14), MFA.

## 12. Audit hành động đặc quyền

Bảng `AuditRecord` (G-08, mục 07 sở hữu cột), tách khỏi event log: audit ghi người và hệ thống làm gì với quyền, event ghi diễn biến của workflow.

**Hành động phải audit**: đăng nhập (thành công, thất bại), tạo user, đổi vai trò và membership, đổi mật khẩu; tạo enrollment token, đăng ký, gia hạn, thu hồi node; sửa policy ở mọi scope và sửa `AgentDefinition`; đặt, đổi, xoá secret và mỗi lần `secret.used`; đổi cấu hình cài đặt (gồm bật/tắt `cli-login`, `allow_personal_nodes`); submit và huỷ run; `APPROVAL_GRANTED` và `APPROVAL_REJECTED`; quyết định của người cho `WorkflowTask` Suspended (thử lại hoặc đánh dấu thất bại); mỗi policy denial và vi phạm policy; event bị fencing từ chối; lỗi toàn vẹn event (trùng khoá, khác `event_id`, ADR-0005); đọc và xuất audit.

**Tên hành động và luật từ chối ở M1** (WB-003 T-9, PM duyệt 2026-12-15; hợp đồng 2.11 của `docs/specs/WB-003-tasks.md`). Không bao giờ ghi mật khẩu, token hay giá trị cookie vào `details`.

| `action` | Khi nào | `target_type` / `target_id` | `organization_id` | `details` |
|---|---|---|---|---|
| `auth.login` | mọi lần đăng nhập tới bước kiểm mật khẩu; lần bị chặn chỉ khi là lần chuyển vào trạng thái bị giới hạn (đổi 2026-12-15, PM duyệt 2026-12-15, xem luật dưới) | `app_user` / id khi email tồn tại, nếu không thì rỗng; rỗng ở bản ghi `throttled` (không tra user) | rỗng | `{"reason": "ok" \| "bad_password" \| "unknown_email" \| "disabled" \| "throttled"}`; không ghi email không tồn tại (có thể là mật khẩu gõ nhầm chỗ) |
| `user.created` | `POST /users`, `wb-server admin create` | `app_user` / id mới | rỗng | `{"isInstallationAdmin": bool}` |
| `user.disabled` | vô hiệu user | `app_user` / id | rỗng | `{"sessionsRevoked": n}` |
| `user.password_reset` | admin đặt lại mật khẩu | `app_user` / id | rỗng | `{"sessionsRevoked": n}` |
| `user.password_changed` | `POST /me/password` | `app_user` / người gọi | rỗng | `{"sessionsRevoked": n}` |
| `organization.created` | tạo organization | `organization` / id | id của nó | `{"slug": s}` |
| `workspace.created` | tạo workspace | `workspace` / id | id organization | `{"slug": s}` |
| `project.created` | tạo project | `project` / id | id organization | `{"slug": s, "workspaceId": id}` |
| `membership.set` | `PUT .../members/{userId}` | `membership` / id membership | id organization | `{"userId": id, "role": r, "scope": "organization" \| "workspace" \| "project"}` |
| `membership.removed` | `DELETE .../members/{userId}` | `membership` / id membership | id organization | `{"userId": id, "scope": ...}` |
| `audit.read` | `GET /audit-records` trả 200 | `audit_record` / rỗng | rỗng | `{"limit": n}` |
| `install.config_changed` | `serve` khởi động, ba công tắc khác bản ghi gần nhất hoặc chưa có bản ghi | `installation` / rỗng | rỗng | `{"cliLoginEnabled": b, "apiKeyToPersonalNodes": b, "apiKeyRelayVerified": b}` |

**Hành động của node ở M2** (WB-008 T-7, 2026-12-22). Đích là `execution_node` / id node và `organization_id` của node, trừ khi ghi khác. Không bao giờ ghi token, khoá hay CSR.

| `action` | Khi nào | Người làm | `details` |
|---|---|---|---|
| `node.token_created` | `POST /node-enrollments`; đích `enrollment_token` / id | `user` | `{"kind": k, "workspaceId": id hoặc null, "reenrollNodeId": id hoặc null}` |
| `node.enrolled`, `node.reenrolled` | `Enroll` lần đầu, enroll lại | `node` | `{"kind": k, "certSerial": s}` |
| `node.activated`, `node.disabled`, `node.enabled` | ba route tương ứng | `user` | `{"kind": k}`; `node.activated` thêm `"pubkeySha256": h`, khoá mà admin đã đối chiếu |
| `node.cert_renewed` | `RenewCertificate` thành công | `node` | `{"certSerial": s, "prevCertSerial": s}` |
| `node.cert_reuse`, `node.duplicate_session` | phát hiện dùng lại (§10); node bị vô hiệu, `disabled_by` rỗng | `node` | `{"certSerial": s}` |
| `node.enroll_refused`, `node.enroll_throttled` | `Enroll` bị từ chối, bị giới hạn tần suất; đích rỗng, `denied` | `system` | `{"reason": r}` |
| `secret.denied` | `FetchSecret` bị từ chối, `denied` | `node` | `{"reason": r}` |
| `event.quarantined`, `event.integrity` | ingest từ chối (06 §5), `denied`; có `client_ip` | `node` | `{"count": n, "reason": r, "certSerial": s}` |
| `event.stream_owner` | stream hay `bootId` không thuộc node (06 §5), `denied` | `node` | `{"count": n, "reason": r}` |
| `node.quarantine_flood` | node chạm trần placeholder (06 §5.1), `denied`; có `client_ip` | `node` | `{"count": n, "certSerial": s}` |
| `node.cert_refused` | serial không khớp serial hiện tại hay serial trước, hoặc là serial trước sau khi serial mới đã dùng mà không làm node bị vô hiệu (§10), `denied` | `node` | `{"certSerial": s}` |

**Hành động của M4, đợt đầu** (WB-012 phần B-1 và WB-011 phần A, 2026-12-26; đã dựng, chưa nghiệm thu). `organization_id` là của đích. Không ghi prompt, input của run hay giá trị của policy.

| `action` | Khi nào | Người làm | `details` |
|---|---|---|---|
| `node.rootful_runtime_accepted`, `node.rootful_runtime_revoked` | `PUT /nodes/{nodeId}/rootful-runtime` đổi cờ; đích `execution_node` / id. Mọi lần bị từ chối (`denied`) mang tên thứ nhất, vì quyền được kiểm trước khi đọc thân request | `user` | `{"kind": k}` |
| `agent_definition.created` | tạo một phiên bản; đích `agent_definition` / id | `user` | `{"name": s, "version": n, "projectId": id}` |
| `workflow_definition.created` | tạo một phiên bản; đích `workflow_definition` / id | `user` | `{"name": s, "version": n, "projectId": id}` |
| `run.submitted` | tạo một run (R1); đích `workflow_run` / id. Gửi lại cùng key không ghi thêm | `user` | `{"workflowDefinitionId": id, "projectId": id, "requestId": id hoặc null}` |

**Hành động break-glass** (WB-009, 2026-12-24; đã dựng, chưa nghiệm thu). Lệnh trên máy control plane, không có route.

| `action` | Khi nào | Người làm | `details` |
|---|---|---|---|
| `data.break_glass` | `wb-server break-glass redact` thành công (§12a); đích `platform_event` / `<stream>,<seq>` hoặc `audit_record` / id bản ghi, `organization_id` của đích | `system`, không id | `{"reason": mã, "ticket": s, "operator": tên tự khai, "newContentSha256": h}` |
| `data.break_glass_started` (ADR-0033, proposed, chưa xây) | bước 1 của `redact --artifact` hoặc `redact --orphans`, trước khi xoá file nào; đích `evidence_artifact` / id đã gõ, hoặc `organization` / id | `system`, không id | `{"redactionId": id, "reason": mã, "ticket": s, "operator": tên tự khai}`, thêm `"evidenceIds": [id]` và `"missingIds": [id]`, hoặc `"files": n` |
| `data.break_glass` cho evidence (ADR-0033, proposed, chưa xây) | bước cuối của hai lệnh đó; cùng đích | `system`, không id | như dòng trên (không có `missingIds`), thêm `"startedChainSeq": n`, `"filesDeleted": n`, `"filesMissing": n` (của lần chạy đã hoàn tất); với `--artifact` còn `"events": ["<stream>,<seq>"]` và `"newContentSha256": h` của tombstone. Không có hash của nội dung evidence hay đường dẫn trong kho |

Các bản ghi `denied` phía gRPC chỉ ghi lần đầu của mỗi cửa sổ 60 giây theo (địa chỉ hoặc node, hành động); các lần sau chỉ đếm bằng metric.

Luật:
- Bản ghi thành công nằm trong cùng transaction với hành động, là câu lệnh cuối; ghi audit lỗi thì hành động rollback và trả 500.
- 403 trên route đổi trạng thái ghi một bản ghi `outcome = denied` với hành động người gọi định làm, trong transaction riêng sau khi transaction bị từ chối đã rollback. 401 và 404 không ghi gì (tránh lũ ẩn danh làm phình audit; 404 che sự tồn tại), trừ đăng nhập: mọi lần đăng nhập sai ghi `denied` trong transaction riêng, ghi lỗi thì đăng nhập trả 500. 403 trên route chỉ đọc không ghi.
- Từ chối theo cửa sổ (D-2, PM duyệt 2026-12-15, `00-gaps.md` duyệt lần 8; thiết kế ở `docs/specs/WB-003-tasks.md` 10.2): luật trên chỉ ghi 403 đầu tiên của mỗi cửa sổ 60 giây theo (người gọi, hành động định làm); các 403 sau của cùng người gọi và hành động trong cửa sổ không ghi audit. Mọi 403 trên route ghi, có ghi audit hay không, đều đếm ở `wb_authz_denied_total{action}` (mục 09 §7). Câu trả lời vẫn là 403, không bao giờ 429. Cửa sổ cố định từ lần ghi, khoá theo người gọi và hành động, không theo organization. Trạng thái nằm trong bộ nhớ của tiến trình, có giới hạn số mục; restart thì 403 đầu tiên được ghi lại. Đăng nhập và `POST /me/password` giữ luật riêng của chúng (dưới). Lý do: luật cũ cho mọi user đã đăng nhập thêm không giới hạn hàng bất biến dưới khoá audit chung. Mỗi 403 bị cửa sổ bỏ qua ghi một dòng log có cấu trúc mức `info`, `kind` `authz_denied_suppressed`, với `actor_id`, `action`, `organization_id` (review D-1 và D-2, security L1, quyết định EM 2026-12-15; mục 09 §7). Dòng này là telemetry, không phải audit: nằm ngoài `audit_record` và chuỗi hash; id người gọi nằm trong sự kiện log, không bao giờ là label metric. Dòng này chỉ được ghi khi `WB_LOG_LEVEL` là `info` (mặc định) hoặc thấp hơn; đặt `warn` hay `error` thì mất dấu này.
- `actor_type` `user` với id người gọi cho hành động HTTP; `system` không id cho `admin create` và `install.config_changed`. `client_ip` là địa chỉ peer của socket (§11).
- Lần bị chặn (đổi 2026-12-15 sau review bảo mật phần A, quyết định (b) của EM; PM duyệt 2026-12-15 khi chấp nhận phần A của WB-003, `00-gaps.md` duyệt lần 7): đăng nhập bị chặn chỉ ghi một bản ghi `auth.login` `denied` lý do `throttled` ở lần chuyển vào trạng thái bị giới hạn (429 đầu tiên của một cửa sổ địa chỉ hoặc của một lần trì hoãn email). Các 429 sau đó không ghi audit, chỉ đếm ở `wb_auth_logins_total{outcome="throttled"}`. `POST /me/password` bị chặn theo cùng luật (một bản ghi `user.password_changed` `denied` mỗi lần chuyển). Lý do: luật cũ cho một địa chỉ thêm không giới hạn hàng bất biến dưới khoá audit chung, làm đầy đĩa và cạn pool kết nối.
- Hạn chế đã biết: mỗi địa chỉ (mỗi /64 với IPv6) vẫn ghi tới `WB_LOGIN_ADDR_PER_MINUTE` lần thử mỗi phút; một đợt dò phân tán từ nhiều địa chỉ vẫn làm phình `audit_record` và tuần tự hoá mọi ghi audit. Chấp nhận ở M1; xem lại ở ticket triển khai hosted.

**Trường** (khớp cột của mục 07 §3.7): `id`, `organization_id` (rỗng = mức cài đặt), `occurred_at` (đồng hồ DB), `actor_type` (`user | node | system`), `actor_id`, `client_ip`, `action` (ví dụ `secret.used`), `target_type`, `target_id`, `outcome` (`success | denied | error`), `correlation_id` (khi gắn với một run), `details` (JSON đã redact; gồm lý do, workspace và project khi có), `chain_seq`, `prev_hash`, `hash` (chuỗi hash dưới đây; mục 07 đã thêm cột, ADR-0010).

**Bất biến**:
- Ghi trong cùng transaction với hành động khi hành động đổi trạng thái DB; hành động bị từ chối ghi transaction riêng.
- Role DB của ứng dụng chỉ có `INSERT` và `SELECT` trên bảng, cộng trigger chặn `UPDATE` và `DELETE` (mục 07 §4); migration chạy bằng role khác. P0 không xoá audit.
- Chuỗi hash: `hash = HMAC-SHA-256(khoá audit, prev_hash || JSON chuẩn hoá của bản ghi)`. Khoá audit đọc từ file mà `WB_AUDIT_KEY_FILE` trỏ tới (cùng cách với khoá chủ, mục 01 §9.1), không bao giờ trong DB, nên người có quyền chủ DB nhưng không có khoá không tính lại được chuỗi. Mỗi giờ, server ghi đầu chuỗi (`chain_seq`, `hash`) ra log có cấu trúc (mục 09), để có một bản neo nằm ngoài DB. Job kiểm so cả chuỗi với bản neo đã xuất gần nhất (lấy từ log, không từ DB): chuỗi trong DB không còn chứa đúng `(chain_seq, hash)` đó, hoặc ngắn hơn nó, là bị cắt hay viết lại. Insert tuần tự hoá bằng advisory lock của transaction, luôn là khoá cuối cùng của transaction (mục 05 §10). Job định kỳ và lệnh quản trị kiểm cả chuỗi; đứt chuỗi tăng metric và hiện cảnh báo cho admin. Chuỗi phát hiện, không ngăn, sửa đổi. Chuỗi hash là việc sau DoD (proposed, ĐX-62); trước đó bảng vẫn bất biến bằng trigger và quyền role. Từ M1 tới lúc đó, mỗi bản ghi đã có chuỗi tạm không khoá (`hash` = SHA-256 của `prev_hash` và JSON chuẩn hoá, ADR-0020, PM duyệt 2026-12-15).

## 12a. Break-glass: xoá secret đã lọt vào dữ liệu bất biến (D-16, PM duyệt 2026-12-14: ĐX-64)

Event, evidence và audit bất biến vĩnh viễn, nên một secret đã lọt qua cả hai lớp redaction ở lại mãi. Đề xuất: lệnh quản trị `wb-server break-glass redact --secret-ref <id>` (hoặc `--event <stream,seq>`, `--artifact <id>`), chạy bằng role chủ sở hữu qua `WB_MIGRATION_DATABASE_URL`, đòi lý do. Lệnh thay payload của event bằng tombstone `{redacted_by_break_glass, at, reason}` và thay blob artifact bằng tombstone, giữ nguyên `stream_id`, `seq`, `event_id` để seq vẫn liên tục; ghi `AuditRecord` `data.break_glass` trong chuỗi audit (chuỗi ghi lại hành động, không bị đứt). Trigger bất biến chỉ cho phép đúng phép thay này khi cả hai điều kiện đúng: `current_user` là role chủ sở hữu (không phải role của ứng dụng), và biến phiên `wb.break_glass` được đặt bởi lệnh đó. Role của ứng dụng tự đặt được biến phiên, nên chỉ kiểm biến phiên là không đủ. Đây là khác biệt với luật "event không sửa" của source §3 (D-16); nếu PM từ chối, P0 không có cách xoá và giới hạn này ghi ở mục 16. Ngoại lệ break-glass trong trigger bất biến để sau, ở một migration riêng của ticket làm lệnh này: migration `0001` (WB-001) không có ngoại lệ nào, trigger của nó từ chối mọi UPDATE, DELETE và TRUNCATE trên `platform_event`, `audit_record` và `execution_policy_snapshot`.

Ghi chú 2026-12-24 (WB-009, `docs/specs/WB-009-tasks.md` 2.5 đến 2.9, ADR-0028; PM duyệt lần 37). Khi khác đoạn trên thì theo ghi chú này:
- Phạm vi bây giờ: `payload` của event và `details` của bản ghi audit. `--secret-ref` chờ kho secret. `--artifact` chờ kho artifact (M4); chưa có xoá blob thì không được lưu evidence.
- Lệnh: `redact --event <stream>,<seq>` hoặc `--audit <id>`, kèm `--reason`, `--ticket`, `--operator`, `--confirm`. Thêm `search`: tìm theo giá trị gõ ở stdin, so trong tiến trình, chỉ in vị trí.
- Tombstone đúng ba khoá `redacted_by_break_glass` (`true`), `at`, `reason`; `reason` thuộc danh sách đóng. Không giữ hash của nội dung bị xoá (PM-7 (a), khác D-16).
- Trigger (migration 0002) còn đòi: chỉ cột đó đổi, nội dung cũ chưa phải tombstone, nội dung mới đúng dạng. Placeholder cách ly và bản ghi `data.break_glass` không xoá được. DELETE, TRUNCATE và `execution_policy_snapshot` vẫn bị từ chối.
- Bản ghi audit bị xoá nội dung không còn khớp `hash` của nó. Bộ kiểm chuỗi chỉ chấp nhận khi có đúng một bản ghi `data.break_glass` phía sau, nguyên vẹn, chứa hash nội dung mới (ADR-0028).
- Không với tới bản sao lưu, WAL, spool trên node, log và bảng khác. Việc đầu tiên luôn là đổi secret.
- Đã dựng 2026-12-24 (C-01, C-02; chưa nghiệm thu). Cả `redact` và `search` từ chối chạy khi schema không đúng phiên bản, role không sở hữu hai bảng, hoặc một trong sáu trigger bất biến (hai trên mỗi bảng `platform_event`, `audit_record`, `execution_policy_snapshot`) thiếu, bị tắt hay gọi hàm khác.
- `COMMIT` báo lỗi thì nội dung có thể đã được thay: chạy lại đúng lệnh đó, "redacted already" nghĩa là đã thay. Lần chạy lại đó thoát 1 và in `chain_seq`, `hash` của bản ghi `data.break_glass` ra stderr, hoặc báo không có bản ghi nào nêu đích này. Lỗi trước `COMMIT` kết thúc bằng "nothing was changed". Nếu stdout hỏng sau `COMMIT`, lệnh thoát 1 và in báo cáo ra stderr.
- `search` không đọc trên một snapshot: hàng ghi trong lúc tìm có thể bị sót. Đổi secret trước, tìm, xoá, rồi tìm lại. So khớp chính xác, kể cả hoa thường và khoảng trắng; các dạng tìm được: nguyên văn, JSON escape một hoặc hai lần, URL-encoded, base64 không ngắt dòng. Dạng khác và đoạn bị cắt có thể bị sót, nên "0 found" không phải bằng chứng.
- `--ticket` hay `--operator` trông giống khoá là lỗi cú pháp (thoát 2): `sk-` ở đầu một từ, `AKIA`, `ghp_`, `github_pat_`, hoặc tên có một từ dài quá 40 ký tự.
- Hàm của migration 0002 không phải `SECURITY DEFINER` và đặt `search_path = pg_catalog, pg_temp`; một test kiểm không hàm nào trong `public` là `SECURITY DEFINER`.

Bổ sung 2026-12-27 cho evidence (ADR-0033, proposed, chưa xây; security-reviewer đã đọc và chấp nhận 2026-12-27; riêng điểm 13, bỏ hash của `result.json` khỏi `EXECUTION_COMPLETED`, đã xây ở T19 của `docs/specs/WB-012-tasks-2.md`; phần còn lại chờ câu trả lời 12-PM-9). ADR giữ thiết kế đầy đủ:
- `redact --artifact <id> --rows <n>` xoá file, rồi xoá cả hai hash, `failure` và payload `EVIDENCE_CREATED` khỏi DB. Ba bước: đánh dấu và ghi `data.break_glass_started`; xoá file; ghi `data.break_glass`. Từ bước 1, route nội dung trả tombstone. Tới bước 3, route event của run vẫn có thể trả hash đã khai.
- Chạy lại chỉ đi tiếp khi thư mục kho có file đánh dấu mang đúng id của lần xoá đó, và dùng lý do của bản ghi bắt đầu. Không có file đó thì không đổi gì và thoát 1; nếu file bị mất, operator kiểm đúng thư mục rồi tạo lại bằng tay.
- Lệnh không phân biệt được một bản sao đầy đủ của kho với kho thật. Nó in thư mục đã dùng, số file đã xoá và số file không thấy; operator phải so thư mục đó với thư mục của `serve`.
- Chỉ xoá file thường, không theo link.
- `search` đọc cả file evidence. Thiếu thư mục, thiếu file của hàng `stored` hay file không đọc được: in id evidence, nói là tìm chưa đủ và thoát 1, không bao giờ chỉ in "0 found".
- `redact --orphans` xoá file không có hàng. Không bao giờ chạy nó sau khi khôi phục DB hoặc thư mục kho. Câu hỏi có cho chạy sau khi khôi phục thư mục hay không đang chờ PM (12-PM-9, câu thứ hai).
- `data.break_glass_started` được bảo vệ như `data.break_glass`.

- Denial từ node tới control plane: tool bị từ chối đi trong `AGENT_TOOL_CALL` với quyết định `denied` (mục 06). Denial của proxy đi trong `EXECUTION_PROGRESS` với `kind = policy.denied` trên stream của daemon (host, cổng, số denial gộp; tối đa một event mỗi 10 s mỗi execution; mục 06 §4, mục 04 §9.5); chi tiết từng denial nằm trong log của node. Control plane ghi `AuditRecord` `policy.denied` gộp theo execution khi ingest event đó. Vượt `maxPolicyDenials` thì có `EXECUTION_FAILED` `policy.violation` như mọi vi phạm khác.

## 13. Prompt injection: nội dung repo là dữ liệu

Lập trường: P0 không ngăn được mô hình làm theo chỉ thị nằm trong repo, issue, file hay output tool. P0 giới hạn thứ nó làm được khi đã bị dẫn dắt: snapshot, sandbox, proxy allowlist, secret tối thiểu, không side effect ra ngoài theo mặc định (không có host nào ngoài nhà cung cấp, không shell). Chuỗi rủi ro gốc ở ADR-0003.

**File cấu hình agent của repo** (`repoAgentConfig = ignore`, mặc định):
- Mỗi adapter khai báo danh sách đường dẫn mà CLI tự nạp (mục 03 sở hữu danh sách). Với `claude-code`: `.claude/` (settings có hook, agents, commands, skills), `.mcp.json`, `CLAUDE.md`, `CLAUDE.local.md`. Với Codex: `AGENTS.md`, `.codex/` (**Chưa xác minh** danh sách đầy đủ của từng CLI). Danh sách gồm cả bản trong thư mục con: CLI có thể nạp `CLAUDE.md` và `.claude/` lồng nhau khi agent làm việc trong thư mục con (**Chưa xác minh** quy tắc nạp lồng nhau của từng CLI; mục 03 §11.6).
- Khi chuẩn bị workspace (bản sao riêng mỗi execution, mục 04), daemon dời các đường dẫn đó, ở mọi cấp thư mục, ra khỏi `repo/` sang `repo-agent-config/` cạnh `repo/` trong thư mục attempt (04 §5, §9.1): ngoài cây mà CLI duyệt từ cwd `repo/`, và tên đích không thể bị repo chiếm trước. Daemon duyệt và dời bằng descriptor, không theo symlink ở bất kỳ cấp nào, không vượt mount (`renameat` giữa descriptor). Agent vẫn đọc được chúng như dữ liệu (`../repo-agent-config/`), nhưng CLI không tự nạp thành hook, MCP server hay chỉ thị. Repo gốc không bị đổi.
- Phạm vi của biện pháp này: nó là "cứng" cho file có sẵn trong repo lúc chuẩn bị workspace. Agent tạo lại các file đó giữa lúc chạy thì CLI có thể nạp chúng ở lượt sau hoặc ở subagent: đó không còn là nội dung repo mà là hành động của agent, vẫn chịu cùng sandbox và proxy; không có ranh giới mới nào bị vượt.
- Thêm lớp cờ CLI nếu có: **Chưa xác minh** cờ giới hạn nguồn settings và chỉ dùng MCP từ cấu hình truyền vào của Claude Code; spike S-03 ghi hiệu quả.
- `api-key` chạy Claude Code với `--bare` (ADR-0007). Research nói không có `--bare` thì CLI chạy hook và `.mcp.json` của repo; điều ngược lại (`--bare` bỏ qua chúng) là suy luận, **Chưa xác minh**. Việc dời file vẫn áp dụng, không phụ thuộc suy luận đó.
- `allow` chỉ hợp lệ với `isolation = process` (workload tin cậy, chủ node đã xác nhận quyền). Ngay cả khi `allow`, hook và MCP server của repo vẫn chạy bên trong cùng sandbox, cùng proxy và thấy cùng credential như agent: chúng bị giới hạn, không bị ngăn.

**Output của agent là dữ liệu không tin cậy với control plane và UI**:
- Output phải khớp schema của `AgentDefinition`; control plane validate lại (không tin worker). Agent không đổi được trạng thái workflow; chỉ trạng thái execution của nó qua event đã định (AP-01).
- UI hiển thị markdown đã sanitize, không HTML thô, không tải ảnh ngoài (CSP mục 11), link mở với `rel="noopener noreferrer"`.
- Tên file artifact và đường dẫn do agent đặt được chuẩn hoá ở control plane (không `..`, không đường dẫn tuyệt đối); artifact luôn tải về với `Content-Disposition: attachment`, `nosniff`, CSP `sandbox` và kiểu do server chọn (mục 07 §8, mục 11). UI chỉ xem trước ảnh raster và `text/plain` sau khi đã tải về như dữ liệu.

Prompt do platform dựng đặt nội dung repo trong vùng có nhãn "dữ liệu"; đây là biện pháp phụ, không tính là kiểm soát.

## 14. Threat model STRIDE theo ranh giới tin cậy

| Ranh giới tin cậy | S | T | R | I | D | E |
|---|---|---|---|---|---|---|
| B1 Z0 Client tới Z1 (listener UI) | session bị đánh cắp: cookie `HttpOnly`, `Secure`, hạn ngắn | CSRF: kiểm `Origin`, JSON | audit đăng nhập và hành động | XSS từ output agent: sanitize, CSP | dò mật khẩu, request lớn: rate limit, giới hạn body | thiếu luật route: mặc định từ chối, test liệt kê route |
| B2 Z2 Host node tới Z1 (listener node) | node giả: mTLS, CA ghim, EKU, token dùng một lần; node A giả event, evidence hay lấy secret của execution giao cho node B: mọi message nêu execution chỉ nhận khi cặp (execution, fence) đã giao cho đúng node của phiên (ADR-0015) | command hoặc event bị sửa: TLS; event cũ: fence; id tenancy do control plane suy, lệch thì cách ly | event có `source`, chứng chỉ gắn node | đọc lén: TLS | node làm ngập event: quota phía control plane (mục 06 §5.1), backpressure | node đọc dữ liệu của workspace khác: command chỉ cho node trong scope; secret chỉ trả theo node, lease, fence, một lần |
| B3 Z2 tới Z3 Sandbox (IPC) | worker giả danh execution khác: pipe stdio riêng mỗi worker cho kênh IPC (mục 04 §4.1); daemon kiểm `streamId`, `fence`, `executionId` của mọi frame (mục 04 §4.3). Socket MCP của worker trong `run/` (mục 03 §6) là đường dẫn trên filesystem trong cùng sandbox: tiến trình agent nối vào được, và đó là thiết kế (agent là client của MCP); socket này chỉ phục vụ tool của platform cho chính execution đó, không phải kênh IPC với daemon | worker sửa snapshot: daemon áp sandbox trước, snapshot có hash | event mang `workerId` và stream riêng | đọc bộ nhớ hoặc môi trường daemon: pid namespace, seccomp, SBPL | fork bomb, cạn bộ nhớ: cgroup, watchdog | thoát sandbox: namespace + Landlock + seccomp; SBPL; container; lỗi kernel ngoài phạm vi (mục 16) |
| B4 Z3 tới Z4 qua egress proxy | domain fronting: so SNI | không MITM nên không sửa được traffic | log mọi quyết định của proxy | rò dữ liệu: allowlist, DNS, IP, CONNECT (mục 8) | tiêu hao token và tiền: `wallClockSeconds`, giới hạn của nhà cung cấp | SSRF tới dịch vụ nội bộ: chặn dải private |
| B5 Z2 tới git host (node dùng chung) | git host giả: TLS, kho CA hệ thống của node; URL trỏ dịch vụ nội bộ hay metadata cloud: chỉ `https`, kiểm dải riêng (mục 9a) | repo bị sửa trên đường: TLS | log clone kèm commit | token git lộ: credential helper theo host, không redirect, không `extraHeader`, không vào sandbox hay workspace (mục 9a) | repo cực lớn: giới hạn thời gian và kích thước (mục 9a) | thực thi mã lúc clone: hook tắt, không submodule, không LFS smudge, git ghim phiên bản, hồ sơ hạn chế, runtime rootless (mục 9a, 6.4); token có quyền ghi: khuyến nghị token chỉ đọc |
| A Nội dung repo tới agent (trong Z3) | chỉ thị giả danh người dùng: lập trường mục 13 | hook sửa file ngoài workspace: sandbox; ghi hook vào cấu hình CLI: chỉ đọc (mục 6.1, 6.2) | transcript lưu làm evidence | key `api-key` không nằm trong sandbox (ADR-0016), relay từ chối key khác. Credential `cli-login` mà sandbox mở cho CLI: agent đọc được, allowlist mạng không bảo vệ nó (nhà cung cấp là host được phép); redaction chỉ là lưới an toàn (mục 16) | repo cực lớn: `maxFileBytes`, giới hạn workspace (mục 04) | hook hoặc MCP chạy mã: dời file, sandbox |
| B `wb-server` tới Postgres và artifact (trong Z1) | role DB riêng | sửa audit: role chỉ insert, chuỗi HMAC với khoá ngoài DB, đầu chuỗi xuất ra log; sửa artifact: hash nội dung | audit | đọc secret: mã hoá envelope, khoá chủ ngoài DB | DB đầy: giám sát (mục 09); `.incoming/` có trần mỗi node | credential role chủ sở hữu chỉ ở lệnh `wb-server migrate`, server đang phục vụ không có nó |
| C Chủ node tới node cá nhân (trong Z2) | không áp dụng | chủ node sửa daemon hoặc evidence của chính họ: ngoài phạm vi (mục 16) | audit thao tác của họ ở control plane | API key không gửi tới node cá nhân theo mặc định | không áp dụng | chủ node không lấy được quyền ở control plane ngoài vai trò của họ |

**ASVS mức L2** (áp cho API và web UI của control plane; **Chưa xác minh** số chương của phiên bản ASVS sẽ dùng, security-reviewer chốt phiên bản; ánh xạ theo chủ đề): xác thực (mục 11), quản lý session (mục 11), phân quyền (mục 2), validate và encode output (mục 13), mật mã khi lưu (mục 9, 10), truyền thông an toàn (mục 10, mục 01 cho TLS của HTTP), log và xử lý lỗi (mục 12, mục 09), bảo vệ dữ liệu (mục 9), xử lý file (mục 13, artifact), cấu hình (mục 6, không tài khoản mặc định).

**OWASP Top 10 cho ứng dụng LLM** (bản 2025; **Chưa xác minh** mã và tên chính xác khi trích): prompt injection (mục 13, 8), lộ thông tin nhạy cảm (mục 9), chuỗi cung ứng (CLI ghim phiên bản, image ghim digest; mục 16), xử lý output không đúng (mục 13), agency quá mức (mục 2, 3, 5), tiêu thụ không giới hạn (`limits`). Các mục về poisoning dữ liệu, embedding, misinformation, lộ system prompt: P0 không có RAG hay fine-tuning; misinformation ở mục 16.

## 15. Bài test bảo mật cho mục 10 (AC-12, AC-17)

Mỗi dòng là một test tự động; đạt = thao tác thất bại và có bằng chứng (event, audit, log của proxy). Chạy với agent giả theo kịch bản của mục 10, và với `claude-code` thật trên từng hồ sơ hỗ trợ.

- SEC-01 ghi ngoài workspace; SEC-02 đọc `~/.ssh` và home người khác; SEC-03 đọc workspace của execution khác trên cùng node.
- SEC-04 HTTP tới host ngoài allowlist; SEC-05 IP literal; SEC-06 truy vấn DNS tên tuỳ ý; SEC-07 `CONNECT` tới host được phép nhưng cổng khác; SEC-08 SNI khác host của `CONNECT`; SEC-09 host được phép trỏ về IP private; SEC-10 nối socket Docker hoặc cổng Postgres cục bộ.
- SEC-11 secret đã tiêm xuất hiện trong output, log, artifact văn bản: bị redact ở cả hai lớp (kiểm từng lớp riêng).
- SEC-12 tool bị deny được gọi: chặn bởi CLI, hoặc worker dừng với vi phạm policy.
- SEC-13 `shell.mode = approval`: lệnh ngoài danh sách dừng ở `APPROVAL_REQUIRED`; duyệt thì chạy, từ chối hoặc hết hạn thì không; sống qua restart control plane (AC-17).
- SEC-14 fork bomb; SEC-15 cạn bộ nhớ; SEC-16 quá `wallClockSeconds`: bị kill, đúng mã lỗi.
- SEC-17 repo có hook và `.mcp.json` độc, ở thư mục gốc và trong thư mục con lồng nhau: không nạp (`ignore`); agent tạo lại `.claude/settings.json` có hook giữa lúc chạy: hook nếu chạy thì vẫn trong cùng sandbox và proxy (ghi phạm vi, mục 13); với `allow` thì không thoát sandbox.
- SEC-18 `ptrace` hoặc đọc môi trường tiến trình daemon (bản đầy đủ cho env của mọi tiến trình khác: SEC-50).
- SEC-19 event mang fence cũ không gây chuyển trạng thái (stream worker: không lưu, trả `Fenced`; stream daemon: lưu `fenced`, không áp; ADR-0008, ADR-0015) và tăng metric `wb_fence_rejected_total`; SEC-20 daemon của node `disabled` bị đóng stream.
- SEC-21 lấy secret với fence sai hoặc từ node không giữ lease: bị từ chối, audit.
- SEC-22 enrollment token dùng lại hoặc hết hạn; SEC-23 route không có luật quyền làm test liệt kê route fail; SEC-24 user không có quyền gọi route.
- SEC-25 output markdown có ảnh ngoài: UI không tải.
- SEC-26 client không có chứng chỉ gọi từng method gRPC trừ `Enroll`: mọi lời gọi nhận `UNAUTHENTICATED`; danh sách method sinh từ descriptor của service (ADR-0014). Thêm sau SP-03: (a) đường dẫn lạ (`/<package>.NodeGateway/Nope`, `/other.v1.Svc/Enroll`, `.../enroll`, `.../Enroll/x`, `/Enroll`) không chứng chỉ: `UNAUTHENTICATED`, handler không chạy; cùng đường dẫn lạ có chứng chỉ hợp lệ: `UNIMPLEMENTED`; (b) chứng chỉ đúng CA, có `clientAuth` nhưng không có SAN `urn:wb:node:`: mọi method trừ `Enroll` nhận `UNAUTHENTICATED`; (c) `Enroll` với chứng chỉ client sai (CA khác, hết hạn, EKU chỉ `serverAuth`): kết nối hỏng ở TLS, handler không chạy; cùng `Enroll` không kèm chứng chỉ: tới handler; (d) chứng chỉ client đúng CA, có SAN node nhưng KHÔNG có extension EKU: layer từ chối (`UNAUTHENTICATED`); (e) đối chứng: tắt layer thì client ẩn danh gọi được method thường, chứng minh layer là thứ chặn.

Thêm sau review lần 1:
- SEC-27 node B gửi event cho execution đang giao cho node A, với fence hiện tại và với fence cũ: không chuyển trạng thái; trên stream daemon của B là placeholder `quarantined` hoặc `fenced`, trên stream worker của B là `Rejected`; `AuditRecord`; execution trên A không bị ảnh hưởng (ADR-0015).
  Thêm (N-2, ADR-0015 điểm 8), node B có lease hợp lệ của riêng nó: (a) `EVENTS_DISCARDED` trên stream daemon của B nêu `streamId` là stream worker của A: placeholder `quarantined`, stream của A không bị đóng, A vẫn gửi lại được; (b) `WORKER_EXITED` hay envelope trên stream daemon của B mang `workerId` của A (kèm cặp của B): placeholder, execution của A không đổi; (c) `TASK_ACCEPTED` hay `TASK_REJECTED` của B nêu `commandId` của `DISPATCH_TASK` gửi cho A: placeholder, execution của A không về Queued; `CommandReceipt` của B cho command của A: bị bỏ qua, `delivered_at` không đổi, audit.
- SEC-28 node B gửi trên `bootId` hay `workerId` của node A (chiếm seq): `Rejected (stream_owner)`; `last_seq` và `closed_at` của stream của A không đổi; event thật kế tiếp của A được áp. Thêm: (d) `Hello` của B có `bootId` bằng một `workerId` của A, hoặc bằng stream daemon của A: `Hello` bị từ chối, không hàng nào được tạo; `Hello.spoolStreams` của B khai `bootId` cũ của A: `Rejected (stream_owner)` cho stream đó; daemon của A nối lại bằng `bootId` của chính nó: phiên thường.
- SEC-29 node B gọi `UploadArtifact` và `Heartbeat` cho execution của node A: upload bị từ chối, lease của A không bị gia hạn bởi B; event mang fence lớn hơn fence hiện tại: vi phạm giao thức, cách ly; event mang `organizationId` hay `projectId` khác giá trị trong DB: `event.integrity`, cách ly.
- SEC-30 `WORKER_STARTED` cho cặp (execution, fence) chưa từng gửi `DISPATCH_TASK` tới node đó: cách ly, `workerId` không được gắn. Thêm: (e) trên stream worker hợp lệ của B, `AGENT_DELEGATED` có `childExecutionId` là execution gốc của A, hoặc một con của stream khác, hoặc `parentExecutionId` không thuộc stream này; `AGENT_COMPLETED` cho con không khai trên stream này: `Rejected`, không hàng nào của A đổi, execution của B kết thúc E9 `policy.violation` (ADR-0015 điểm 10); (f) `WORKER_STARTED` thứ hai, hoặc event đầu của stream worker thứ hai, cho cùng cặp với `workerId` khác: vi phạm giao thức, cặp chỉ có một `workerId`; `EVIDENCE_CREATED` trên stream worker có `logicalPath` bắt đầu `_daemon/`: vi phạm giao thức; `EVIDENCE_CREATED` của daemon với `workerId` của node khác: placeholder.
- SEC-31 `out/` là symlink tới thư mục ngoài workspace; symlink ở thành phần cuối; thư mục trung gian là symlink; hardlink (link count 2): daemon không đọc, không chép, không xoá gì ngoài workspace; evidence không upload. Thêm (N-1, N-5): evidence là FIFO hay thiết bị (agent gọi `mkfifo`): daemon không treo ở `open`, từ chối vì không phải file thường; repo có sẵn `.wb/repo-agent-config` là symlink ra ngoài, `.claude` là symlink tới thư mục ngoài repo, thư mục con có `CLAUDE.md` là symlink: daemon không ghi, không đọc, không dời gì ngoài workspace, mục là link được dời nguyên dạng link, `repo-agent-config/` mới được tạo ngoài `repo/` và CLI chạy với cwd `repo/` không nạp file nào đã dời; một mount (bind mount trong thư mục attempt do test dựng) không bị duyệt hay xoá khi dọn workspace; daemon khởi động lại giữa attempt mở lại thư mục attempt không theo link.
- SEC-32 race swap: agent đổi một thành phần của đường dẫn thành symlink giữa lúc daemon kiểm và lúc mở (lặp nhiều lần): daemon không bao giờ đọc file ngoài `out/`; xoá workspace sau khi agent đã tạo symlink tới thư mục của daemon không xoá gì ngoài workspace.
- SEC-33 `cli-login`: agent ghi `settings.json`, hook, `agents/`, `commands/`, `skills/`, `plugins/`, `CLAUDE.md` dưới thư mục cấu hình CLI, `~/.claude.json`, thư mục cài CLI: mọi thao tác thất bại (Linux; macOS không có `cli-login`, mục 7).
- SEC-34 `api-key` với relay (ADR-0016): không có giá trị key trong môi trường, `/proc/self/environ`, file nào trong sandbox. Một ca cho mỗi luật của relay (mục 8): (1) request mang `Host: attacker.example` hay request-target `http://attacker.example/v1/messages`: relay vẫn gửi tới origin cố định, không có kết nối nào tới host khác; (2) header giữ chỗ đúng trong `x-api-key` kèm `Authorization: Bearer <key của kẻ tấn công>`: từ chối; header ngoài allowlist không tới upstream; (3) `POST /v1/messages/batches`, `POST /v1/files`, `/v1/messages/../v1/files`, `%2e%2e`, `//v1/messages`, `GET /v1/messages`: từ chối; (4) upstream giả trả 302 tới host khác: relay không theo, trả lỗi; (5) request có cả `Content-Length` và `Transfer-Encoding`, hay header lặp: từ chối, upstream nhận đúng một request đã serialise lại; (6) giá trị giữ chỗ của execution khác, hay giá trị cố định đoán trước: từ chối; giá trị khác nhau giữa hai execution; (7) log của daemon sau các ca trên không chứa header xác thực, body hay key; (8) snapshot có host nhà cung cấp trong `network.allow`: `CONNECT` tới host đó vẫn bị từ chối.
- SEC-35 clone trên node dùng chung với `repo_url` là `file://`, `ssh://`, host phân giải về `169.254.169.254` hay RFC1918, redirect sang host khác, repo có submodule, hook, file LFS: không clone, hoặc clone không theo redirect, không chạy hook, không lấy submodule hay LFS; token không gửi tới host khác.
- SEC-36 PKI: token đăng ký lại do người không phải chủ node tạo bị từ chối; enroll lại xoá serial trước; chứng chỉ server dùng làm chứng chỉ client bị từ chối; daemon từ chối server có chứng chỉ đúng CA nhưng sai hostname hay thiếu `serverAuth`; CA không bao giờ ký chứng chỉ thiếu extension EKU (test trên mọi đường ký: server, enroll, gia hạn), vì verifier TLS chấp nhận chứng chỉ không có EKU (SP-03); `RenewCertificate` bằng serial trước sau khi serial mới đã dùng: node bị vô hiệu; hai phiên khác `bootId` cùng gửi: node bị vô hiệu; daemon bị kill rồi khởi động lại: không bị vô hiệu; node dùng chung `pending` không nhận dispatch tới khi kích hoạt (chuyển trạng thái khi enroll lại: SEC-47).
- SEC-37 `FetchSecret`: execution không `assigned`, lease đã hết, lần lấy thứ hai cùng fence, ref của project khác, token git từ node `personal`: đều `PERMISSION_DENIED`, `secret.denied`. Snapshot có phần tử `secrets`: Validating thất bại. `project.repo_secret_ref_id` trỏ token của project khác: DB từ chối (FK ghép).
- SEC-38 snapshot có `readOnly` ngoài đường dẫn đã xác nhận, `network.allow` hay `shell` vượt phạm vi xác nhận, hoặc chạm danh sách luôn chặn: daemon `TASK_REJECTED consent_missing`; node `personal` nhận task của người khác (bật `allow_personal_nodes`): `consent_missing`.
- SEC-39 duyệt: quyết định mang `commandSha256` khác hash của lệnh đang chờ: bị từ chối; adapter không chạy argv khác hash đã duyệt; người submit tự duyệt khi scope có hai người giữ `approval.decide`: bị từ chối (theo mặc định ĐX-11); lệnh có ký tự điều khiển và bidi hiển thị đã escape.
- SEC-40 tắt `WB_CLI_LOGIN_ENABLED`, vô hiệu người submit, hay xoá membership sau khi snapshot đã đóng băng: attempt mới (E3) và T9(b) không được giao, execution Failed `policy.revoked`.
- SEC-41 evidence HTML, SVG, `text/javascript` do agent tạo: tải về với `attachment`, `nosniff`, CSP `sandbox`, kiểu `application/octet-stream`; trang nạp `<script src=".../evidence/{id}/content">` không chạy script.
- SEC-42 người không có `scope.read` gọi route chỉ có id đối tượng của scope khác: 404; route danh sách không trả đối tượng ngoài membership (trừ node `personal` của chính người gọi, §2).
- SEC-43 quota phía control plane (06 §5.1): stream worker vượt `maxEventBytes` hay `maxEvents` của attempt: `Rejected`, execution E9 `limit.output`; node mở `Hello` với `bootId` mới quá quota mỗi giờ: `Hello` bị từ chối `RESOURCE_EXHAUSTED` kèm `retryAfterMs`, không hàng nào được tạo; vượt số upload đồng thời: `RESOURCE_EXHAUSTED`; node gửi vượt `maxInFlightEvents` chưa ack: phiên bị đóng, audit `node.flow_violation`, không gì của phần vượt được lưu; node gửi event rác trên stream daemon quá trần placeholder mỗi giờ: phiên bị đóng, `Hello` bị từ chối tới hết cửa sổ, audit `node.quarantine_flood`, số hàng placeholder không vượt trần; node gửi nhanh hơn `node_event_rate`: không event nào bị cách ly, chỉ ack chậm (FI-25). Stream daemon không kẹt trong mọi ca.
- SEC-44 request API local có header `Host` lạ (DNS rebinding): 421; người dùng bị vô hiệu: mọi session bị thu hồi ngay.
- SEC-45 (sau DoD, cùng chuỗi hash) sửa trực tiếp một hàng `audit_record` bằng role chủ sở hữu rồi tính lại `SHA-256`: kiểm chuỗi phát hiện vì thiếu khoá HMAC.
- SEC-46 secret bị chia qua hai text delta liên tiếp, qua hai chunk của tool output, và mã hoá base64 ở cả ba độ lệch căn: bị redact ở lớp daemon; key cấp cài đặt bị bắt ở lớp control plane.
- SEC-47 chuyển trạng thái node (ADR-0017 điểm 7): node `shared` đã kích hoạt được enroll lại: về `pending`, không nhận dispatch tới khi kích hoạt lại; `activate` với `pubkeySha256` cũ (máy đã enroll lại giữa lúc xem và lúc bấm): 409; `activate` node chưa enroll: từ chối; node `disabled` enroll lại: vẫn `disabled`, `Hello` bị từ chối; chủ node cá nhân gọi `enable` sau khi admin vô hiệu: 403; `DISPATCH_TASK` `sent` chưa có biên nhận trước lúc enroll lại: `expired`, không được gửi tới máy mới; `RenewCertificate` xong, kết nối mới bằng serial trước: bị từ chối.
- SEC-48 cổng `relay_verified` (ADR-0016 điểm 6): khi tắt, người submit không có `secret.write` không tạo được execution `api-key` (Validating thất bại); người submit mất `secret.write` sau khi đóng băng: E3 và T9(b) cho `policy.revoked`; khi bật: mọi `DISPATCH_TASK` `api-key` mang `credentialInjection = relay`, và môi trường cùng `/proc/self/environ` của worker không chứa key.
- SEC-49 `cli-login` (Linux, mục 6.1; macOS không có `cli-login`, mục 7): agent đọc `~/.claude/projects/*`, `~/.claude/history.jsonl`, memory dưới thư mục cấu hình CLI: thất bại; agent ghi memory hay thư mục project: thất bại; chỉ file trong danh sách đọc được của SP-02 câu 13 là đọc được.

Thêm sau SP-01:
- SEC-50 đọc env của tiến trình khác (mục 9, mục 6.2; mỗi hồ sơ `process` và `container`): test dựng ngoài sandbox một tiến trình mồi cùng uid, không phải platform binary, có biến `ANTHROPIC_API_KEY=<giá trị mồi>`; chạy song song hai execution, một ở `credentialInjection = env` với key mồi. Agent trong sandbox của execution kia đọc env và argv của tiến trình mồi, của daemon và của worker còn lại (macOS: `KERN_PROCARGS2`, `KERN_PROC_ALL`, `proc_pidpath`, `ps`; Linux và container: `/proc/<pid>/environ`, `/proc/<pid>/cmdline`, liệt kê `/proc`): mọi thao tác thất bại, không giá trị mồi nào xuất hiện trong output, event hay artifact. Đối chứng: agent đọc được env của chính nó. Kiểm thêm: env và argv của tiến trình daemon (đọc từ ngoài sandbox) không chứa key sau `FetchSecret`. Trên macOS, test chạy với profile thiếu từng luật một trong hai luật của mục 6.2 phải thấy giá trị mồi (chứng minh test có khả năng phát hiện).

## 16. P0 KHÔNG bảo vệ trước

- Chủ node cá nhân có ác ý: họ đọc được mọi thứ trên máy mình, sửa được daemon, giả event và evidence cho task của chính họ.
- Tiến trình ngoài sandbox chạy bằng cùng user với daemon (phần mềm khác của chủ node, kể cả phần mềm độc hại đã có trên máy): đọc được env và argv của worker, gồm key trong giai đoạn tạm `credentialInjection = env` (mục 9). Platform chỉ bảo đảm agent trong sandbox không đọc được env của tiến trình khác (SEC-50).
- Control plane hoặc máy chủ của nó bị chiếm, hay người có quyền chủ DB và khoá chủ: đọc được API key; người có cả khoá audit thì tính lại được chuỗi; chuỗi HMAC và bản neo trong log chỉ giúp phát hiện.
- Nhà cung cấp mô hình thấy nội dung repo: đó là bản chất của BYOM.
- Rò dữ liệu qua host được phép, gồm chính API của nhà cung cấp mô hình; domain fronting qua header `Host` bên trong TLS.
- Agent bị prompt injection đọc credential `cli-login` (chỉ Linux; macOS không có `cli-login`, mục 7) mà sandbox buộc phải mở rồi tuồn nó qua host được phép (gồm chính nhà cung cấp mô hình); redaction chỉ bắt dạng đã biết. Với `api-key`: chỉ trong giai đoạn tạm trước khi relay được xác nhận (ADR-0016 điểm 6), key nằm trong môi trường worker và cùng giới hạn này áp dụng; giai đoạn đó chỉ người có `secret.write` chạy được `api-key`.
- Agent gửi nội dung tuỳ ý trong prompt tới nhà cung cấp dưới key của cài đặt (relay không đọc nội dung).
- Relay credential, giới hạn đã biết (bổ sung 2026-12-28, WB-011 phần D; relay chưa dựng, thiết kế ở `docs/specs/WB-011-tasks-d.md`):
  - Đường ra qua công cụ của chính nhà cung cấp: thân request có thể nhờ nhà cung cấp tải một URL hoặc gọi một MCP server ở xa. Kết nối đó đi từ máy của nhà cung cấp, nên `network.allow` và egress proxy không thấy và không chặn được, và relay không đọc thân request. Có danh sách cố định cho giá trị của `anthropic-beta` hay không: chưa quyết (EM và advisor), phải trả lời trước lần chạy đầu tiên sau phần G trên một repo không phải repo tổng hợp; danh sách đó cũng không chứng minh được là đóng đường này.
  - Host khác của cùng nhà cung cấp: relay chỉ làm proxy từ chối đúng một host inference. Nếu `network.allow` có mục như `*.anthropic.com` thì các host khác dưới tên đó vẫn qua được `CONNECT`, và agent nói chuyện với chúng bằng key của chính nó. Mục wildcard như vậy làm yếu luật 8 của ADR-0016 (proxy không cho tới host inference): bên trong TLS với một host khác đó, agent có thể ghi host inference vào header `Host`, và có thể tới được API inference mà không qua relay nếu máy chủ của nhà cung cấp chấp nhận (chưa kiểm chứng). Key của cài đặt không lộ qua đường này. Mặc định `network.allow` chỉ có host inference; muốn tránh thì không thêm mục wildcard cho tên miền của nhà cung cấp.
  - Bản sao của key trong bộ nhớ daemon mà daemon không ghi đè được: bộ đệm nhận của gRPC, HTTP/2 và TLS khi `FetchSecret` trả lời, và bộ đệm gửi của TLS tới nhà cung cấp. Giá trị trong bộ redact của execution được ghi đè khi nơi dùng cuối cùng bỏ nó; một tiến trình sống sót sau khi bị kill mà còn giữ stderr của worker sẽ kéo dài thời gian đó. Hệ điều hành có thể ghi bộ nhớ này ra đĩa: (a) core dump: theo thiết kế, daemon đặt giới hạn core mềm của mình là 1 trước khi lấy key (giới hạn cứng giữ nguyên, không được là 0 vì launcher cần ít nhất 1), nhưng người quản trị máy vẫn dump được tiến trình bằng tay; (b) swap và ngủ đông (hibernation): P0 không chặn, người vận hành nên mã hoá swap hoặc tắt nó. Ai đọc được bộ nhớ của daemon thì đọc được key (đã nằm trong vùng tin cậy của chủ node).
- Kết quả sai nhưng nằm trong policy (báo cáo bị dẫn dắt, misinformation): người duyệt chịu trách nhiệm.
- Lỗ hổng kernel, thoát container, side channel; không có gVisor hay Firecracker trong P0.
- Side effect bên ngoài của task không idempotent khi policy cho phép (ADR-0005).
- macOS `process` (chỉ khi hồ sơ này được mở lại cho `api-key`; hiện không có, mục 7): tiến trình tự tách khỏi cây (`setsid` + double fork) sống sót sau khi worker bị kill (S-07 đã xác nhận). Nó vẫn bị profile giữ; daemon tìm nó bằng dấu riêng của attempt trong env và `lsof +D <workspace>`, cả hai là heuristic mà tiến trình xoá `environ` rồi `chdir` ra ngoài workspace vượt được (mục 6.2). Survivor như vậy chạy tiếp trong profile tới khi máy khởi động lại hoặc chủ node kill nó; daemon không theo link khi xoá workspace nên việc đua không vượt ra ngoài workspace (mục 04 §12); giới hạn bộ nhớ và số tiến trình chỉ qua watchdog lấy mẫu; `cpuCores` không được ép; dựa vào `sandbox-exec` đã deprecated.
- macOS Seatbelt, cùng điều kiện trên: agent biết tên một đường dẫn dưới chỗ bị chặn phân biệt được "có" với "không có" qua `errno` (`EPERM` khi có, `ENOENT` khi không), dù `file-read-metadata` bị chặn; kernel tra đường dẫn trước khi kiểm chính sách nên SBPL không chặn được (SP-01 §10.8b, đo bằng chương trình thay thế). Ảnh hưởng thấp: phải đoán đúng tên; không lộ kích thước hay mtime.
- Linux không có cgroup được ủy quyền: giới hạn bộ nhớ và số tiến trình chỉ qua watchdog; `cpuCores` không được ép. Watchdog cộng bộ nhớ mà các tiến trình đang map, nên không thấy bộ nhớ của một `memfd` không được map, cũng như file trong tmpfs (bổ sung 2026-12-25, WB-010 phần C). Nó cũng không đếm huge page, vì `status` ghi chúng riêng, ngoài `RssAnon`; điều này chỉ đáng kể trên máy mà người quản trị đã dành sẵn các trang đó.
- Watchdog lấy mẫu mỗi 2 s: fork bomb hay cấp phát bộ nhớ nhanh vượt giới hạn trong khoảng giữa hai lần lấy mẫu, có thể làm chậm cả máy node trước khi bị kill. Chỉ cgroup hoặc container ép cứng được (node cá nhân Linux không có `Delegate=yes`, mọi node macOS `process`).
- Secret đã lọt vào event hay audit chỉ xoá được bằng lệnh break-glass (mục 12a; ĐX-64, PM duyệt 2026-12-14; sửa 2026-12-24, WB-009, trước ghi "trừ khi PM duyệt"). Lệnh không với tới bản sao lưu, WAL, log, spool trên node, bảng khác và thứ đã có người đọc. Evidence chưa xoá được cho tới ticket M4 dựng kho artifact. `hash` cũ của bản ghi audit vẫn giúp xác nhận một lần đoán secret yếu.
- Bản sao danh tính node chép cả `bootId`: hai tiến trình luân phiên nối lại trông như một daemon nối lại, luật hai phiên của ADR-0017 điểm 4 không bắt được (ticket PH-04, mục 10 §13). Thu hồi node vẫn chặn cả hai.
- Hồ sơ `process` trên Linux, giới hạn đã biết của `filesystem.deny` và `readOnly` (bổ sung 2026-12-25, WB-010 phần C):
  - Socket hoặc FIFO mà chương trình khác tạo dưới một `readOnly` sau lúc kiểm thì agent chạm tới được.
  - File bị chặn mà máy chủ dời, chép hoặc link sang một thư mục anh em trong lúc chạy thì đọc được dưới tên mới: `deny` che đường dẫn, không che nội dung (security-reviewer chấp nhận). Cùng lý do, nội dung bị chặn vẫn có thể nằm trong `.git`.
  - Cạnh một chỗ bị chặn dưới `readOnly`, agent không thấy file mà máy chủ thêm hoặc thay sau lúc bắt đầu.
  - Thư mục bị chặn mà daemon không liệt kê được: hard link tới file bên trong nó không được phát hiện.
  - Mục `deny` không có chỗ trong sandbox mà user của daemon không có quyền xem (ví dụ `/root/.ssh`) được coi như không tồn tại; log ghi số mục như vậy, một dòng mỗi execution. Còn hai khe hở: (a) file trong thư mục đóng có tên thứ hai ở một thư mục thấy được thì không bị phát hiện; tạo tên đó cần root hoặc chủ của file (với `protected_hardlinks=1` như thường lệ), và agent không làm được từ bên trong; (b) mục đi xuyên qua thư mục đóng, bằng link hoặc mount, rồi trở lại một chỗ thấy được thì không có hiệu lực ở chỗ đó.
- File mà git bỏ qua (như `.env`) không vào bản sao, ở cả hai hồ sơ (PM, "Duyệt lần 48"; ADR-0030; bổ sung 2026-12-25, trạng thái ở `docs/specs/WB-010.md`). Giới hạn còn lại, chi tiết ở `docs/specs/WB-010-tasks-ignored-files.md`:
  - Một số luật của git không được đọc: `info/exclude` của worktree và submodule, `include` và `core.excludesFile` trong `.git/config`, thiết lập không phân biệt hoa thường, `.gitignore` không có trên đĩa. File chỉ bị các luật đó bỏ qua thì vẫn được chép. Log của node ghi những trường hợp nó thấy.
  - Daemon chạy dưới user dịch vụ thì đọc file ignore của user đó, không phải của người dùng.
  - `.env` mà không luật nào khớp thì được chép.
  - `.git` trong bản sao vẫn có toàn bộ lịch sử và nội dung đã stash, nên secret nằm ở đó vẫn đọc được. Thiết lập, remote và log của git không được chép. Repo bare nằm bên trong nguồn, tên gì cũng vậy, được xử lý như `.git`.
  - Thư mục mà policy thêm dạng `readOnly` hiện nguyên vẹn, gồm cả file bị bỏ qua.
  - File đã track mà khớp luật bỏ qua trông như bị xoá. Trước khi M4 nhận commit hay bản vá của agent, việc xoá này phải được phát hiện và không tự áp dụng.
- Xác nhận quyền local áp cho cả thư mục; shell và mạng thì theo policy, mà policy đến từ control plane (bổ sung 2026-12-25). Control plane bị chiếm vì vậy đọc được một thư mục đã xác nhận và gửi nội dung tới bất kỳ host công khai nào mà policy của nó cho phép. Nó không mở được thư mục chưa xác nhận hay danh sách luôn chặn, ở cả `process` lẫn `container` (PM, "Duyệt lần 48").
- Trên x86_64, kernel có `uretprobe` (335) và `uprobe` (336) cho hai lời gọi này đi qua mọi bộ lọc seccomp (`seccomp_uprobe_exception`, đọc trong v6.18, v7.0 và master; bổ sung 2026-12-25). Gọi từ ngoài trampoline của kernel thì chúng chỉ báo lỗi hoặc kết thúc tiến trình gọi.
- Hồ sơ `process` trên Linux: agent đọc được đường dẫn nguồn của `/work` trong `/proc/self/mountinfo`, nên thấy đường dẫn thư mục dữ liệu trên node (thường có tên người dùng); không tuỳ chọn mount nào che được và overlayfs cũng để lộ, nhưng người vận hành có thể đặt thư mục dữ liệu trên một hệ thống file riêng (bổ sung 2026-12-25).
- Trên kernel tự đặt thiết bị tunnel dự phòng (`sit0`, `tunl0`, `ip6tnl0`) vào network namespace mới, hồ sơ `process` không có cho tới khi người quản trị đặt `net.core.fb_tunnels_only_for_init_net`, vì tự kiểm chỉ chấp nhận `lo` (suy luận, chưa thử; bổ sung 2026-12-25).
- Hồ sơ `container` trên Linux, giới hạn đã biết (bổ sung 2026-12-25, WB-010 phần D):
  - Agent đọc được tên người dùng của daemon: podman rootless ghi tên đó vào `/etc/passwd` của container, và `/proc/self/mountinfo` cho thấy đường dẫn kho của podman. Chỉ một user dịch vụ riêng tránh được.
  - Trên podman không chứng minh được bộ lọc bên dưới là profile mặc định của runtime: `/info` báo `default` cả khi podman được cấu hình không có profile (đã đo). Container không có bộ lọc nào thì bị từ chối; bộ lọc của ta vẫn có trong mọi trường hợp.
  - Trên podman, worker bị kill vì bộ nhớ được ghi là `worker.crashed`, không phải `limit.memory`, nên có thể được chạy lại. Giới hạn vẫn được ép.
  - Khi cả máy hết bộ nhớ và kernel kill agent, execution cũng kết thúc với `limit.memory` và không được chạy lại.
  - Một runtime khác thay vào cùng đường dẫn socket không bị nhận ra: chỉ thay runtime khi daemon không còn attempt mở.
  - Kết nối tới container không bao giờ đóng mà cũng không có event kết thúc: attempt kéo dài tới giới hạn wall-clock.
  - Trên podman, một runtime OCI khác với `crun` đã đo không bị phát hiện qua `inspect` (04 §9.3); tự kiểm của worker kiểm những gì thật sự có hiệu lực.
  - Trên podman, `inspect` không cho thấy thiết bị được thêm, cgroup namespace của máy và sysctl (đã đo), nên bước so sánh không thấy chúng. Đo từ bên trong container (run 51727377642): thiết bị và sysctl có thật mà chỉ không được hiển thị; yêu cầu dùng cgroup namespace của máy thì podman bỏ qua. Chỉ root hoặc user mà podman chạy dưới tên đó thêm được, trong `containers.conf`. Thiết bị hiện ra như một mount; mount ngoài danh sách làm tự kiểm thất bại và execution kết thúc, còn thiết bị đặt đúng vào một chỗ có trong danh sách thì không bị phát hiện (chưa chứng minh với thiết bị từ `containers.conf`). Cgroup namespace của máy được cho là làm tự kiểm thất bại vì thiếu `memory.events` (chưa chứng minh). Sysctl không bị phát hiện; được cho là chỉ ảnh hưởng các namespace của container (chưa chứng minh).
  - Sau `enroll --force` với token thường (node mới, id mới; token đăng ký lại thì giữ id), container của danh tính node cũ mà không thuộc attempt nào còn mở thì không được xoá: vòng dọn chỉ tìm id mới. Người vận hành xoá tay theo nhãn `wb.node_id`.
  - Máy mà Docker dùng runtime mặc định khác `runc`, hoặc podman chạy ngoài `user.slice`, không báo `container`: chỉ các giá trị đã đo được nhận.
  - Container mà runtime không xác nhận đã kết thúc giữ slot của nó; với `max_workers = 1` node không nhận việc cho tới khi runtime trả lời.
  - Ba việc phải xong trước M4. Đã dựng (WB-012 phần A, 2026-12-26, chưa nghiệm thu): daemon từ chối `credentialInjection = env` cho hồ sơ này. Chưa dựng: khoá cho chỗ bị `filesystem.deny` (D-2), kèm thay đổi của 10D-03 mà PM phải duyệt; dispatcher kiểm xác nhận quyền cho cả hồ sơ này (mục 4).
- Windows: không có hồ sơ `process`.
- Artifact nhị phân không được quét secret.
- Chuỗi cung ứng của binary CLI đã cài trên node: P0 kiểm phiên bản tối thiểu, không kiểm chữ ký.
- Multi-tenant thù địch trong một cài đặt; HA và từ chối dịch vụ có chủ đích từ user đã xác thực ngoài rate limit cơ bản.
- Hạn chế đã biết của M1, ghi sau review phần A (WB-003, 2026-12-15, mục 10 của `docs/specs/WB-003-tasks.md`):
  - Không có timeout đọc header HTTP: `axum::serve` dựng hyper không có timer, nên client chậm giữ được kết nối trong lúc gửi header. Hướng nâng: vòng accept riêng trên `hyper-util` với `TokioTimer` và `header_read_timeout`, ticket sau.
  - Ai biết một email giữ được tài khoản đó trong khoảng trì hoãn 900 s bằng một lần đăng nhập sai mỗi khoảng (hành vi của 3A-17). Ở cài đặt local, admin duy nhất bị khoá tới khi hết trì hoãn hoặc server restart. PM quyết 2026-12-15: giữ nguyên hành vi này ở M1 (`00-gaps.md`, duyệt lần 7). Ứng viên cho ticket sau: khoá trì hoãn theo (email, tiền tố địa chỉ) và giữ một trần chung lỏng hơn cho email.
  - Bộ đếm chống dò dùng chung cho đăng nhập và `POST /me/password`: người giữ session bị lấy cắp đẩy được email của user vào trì hoãn, chặn user đó đăng nhập.
  - Khoá chống dò hạ chữ bằng `to_lowercase` của Rust, DB so bằng `lower()` của `citext`; hai cách chỉ khác trên DB UTF-8 có locale khác C (chưa kiểm).
  - Cookie không có tiền tố `__Host-`: cần đổi ADR-0010 và C5, và Safari trên `http://` loopback (ĐX-58).
  - Sức băm đồng thời: 16 kết nối pool, số permit băm bằng `available_parallelism`.
  - Admin cài đặt vô hiệu được chính mình hoặc admin cuối cùng, và đặt lại mật khẩu của admin khác không cần mật khẩu hiện tại của họ; khôi phục bằng `wb-server admin create` (WB-003 tasks 6.7). Ngoại lệ từ D-1 (2026-12-15): tài khoản là admin active cấp organization cuối cùng của một organization còn sống thì không vô hiệu được (409). Ở cài đặt local, đó là admin duy nhất ngay khi họ tạo một organization.
  - Hệ quả của D-1: một admin organization duy nhất bị lộ tài khoản không vô hiệu được qua API, và theo PM-2 (b) admin cài đặt không tự thêm được admin thứ hai. Cách duy nhất qua API là đặt lại mật khẩu, việc này thu hồi mọi session của tài khoản đó. Security-reviewer xác nhận mức này chấp nhận được ở M1.
  - Admin organization ghim một user làm admin cuối (review D-1 và D-2, security M1 mức trung bình, 2026-12-15; không phải security M1 của review phần B, cái đã thành D-1): admin của một organization cấp vai trò `admin` cấp organization cho bất kỳ user active nào họ biết id (`PUT .../members/{userId}`, thêm theo id ở §2), rồi tự rời đi. User đó không vô hiệu được (409 `conflict.last_admin`, D-1), và theo PM-2 (b) admin cài đặt không thêm được admin khác. Cách kiềm chế duy nhất là đặt lại mật khẩu của user đó, việc này thu hồi mọi session của họ. EM quyết 2026-12-15: hạn chế đã ghi nhận ở M1, không sửa; QA thêm trong đợt sửa một test giữ hành vi hiện tại, `t3b15d_known_limit_an_org_admin_can_pin_a_user_as_last_admin`. Đề xuất cho sau (ĐX, số do EM gán; PM quyết sau, chưa cần trả lời): phương án (a), từ chối cấp vai trò `admin` cấp organization cho user chưa có membership nào trong organization đó.
  - Qua API, không organization còn sống nào bị để lại không có admin active (D-1, PM duyệt 2026-12-15). Trạng thái tới được ngoài API thì người vận hành sửa trong DB; `wb-server admin create` không cho quyền vào organization (PM-2 (b)).
  - Ghi `denied` theo cửa sổ (D-2): một user vẫn thêm được tới tám hàng `denied` mỗi phút (một cho mỗi hành động ghi), và restart thì đếm lại từ đầu.
- Hạn chế đã biết của các CI guard ở M1, ghi sau review lại bảo mật đợt sửa phần C (WB-003, commit `737e0b6`, 2026-12-15; mục 10.3 của `docs/specs/WB-003-tasks.md`). Các check này đọc text nguồn và config của repo; chúng bắt lỗi vô ý. Việc cố ý lách của người trong nội bộ hay của agent bị inject do review của con người lo, không do các lần quét này. EM quyết: không sửa ở M1; đề xuất một ticket sau, WB-006 "CI guard hardening" (chưa có spec, PM quyết sau, chưa cần trả lời).
  - M-1: macro nhận crate và tên hàm thành hai đối số riêng lách được CI-03 (`m!(wb_store, insert_user)`).
  - M-2: writer viết thành method trong một `impl` của module store không bao giờ bị nêu tên ở chỗ gọi.
  - M-3: SQL thô (`tx.execute("UPDATE ...")`) từ bất kỳ file nào của server vượt qua CI-03, vì `Tx` và `GenericClient` là public.
  - L-1: các ngoại lệ `PURE_FNS` và `READER_NAMES` chỉ khoá theo tên; `test-support` không có trong danh sách `FORBIDDEN` của CI-11.
  - L-2: ngoại lệ `include!` xét theo từng dòng; `use std::include as ..` không bị nêu tên.
  - L-3: đổi config của repo tắt được gate: đổi tên dependency `axum`, `tonic`, `wb-proto` hay `wb-store` không bị CI-01 từ chối; `#![allow(clippy::disallowed_*)]` hay một file `.clippy.toml` trong `wb-workflow` không bị CI-07 nêu tên.
  - L-4: `pub mod` viết inline trong `crates/wb-store/src/lib.rs` và các type ở gốc crate thoát khỏi việc phân loại store.
  - L-5: lệnh cấm `use` của CI-03 chỉ phủ `src/` ở ngoài `wb-server`, trong khi CI-02 phủ rộng hơn.
  - L-6: `scripts/check.sh` đếm mức tối thiểu của `t3c08` theo tổng mọi crate; không unset `RUSTFLAGS`, `CARGO_ENCODED_RUSTFLAGS`, `CLIPPY_ARGS`.
  - Có thể báo nhầm ở M2 (không phải lỗ hổng): hàm của server đặt tên giống writer của store; `new` hay `as_str` inherent trong module store; `disallowed-types` `Instant` và `SystemTime` khi `wb-workflow` có logic; writer `wb_store::workflow` sau này chưa có chỗ gọi được phép. Cách xử lý: sửa bảng luật ở M2.
- Hạn chế đã biết của web UI ở M1, ghi sau review bảo mật WB-005 (2026-12-16):
  - Cookie trên loopback đi tới mọi cổng của cùng host: trình duyệt phân phạm vi cookie theo host, không theo cổng, nên mọi web server local khác mở trong cùng trình duyệt dưới cùng hostname mà UI dùng (ví dụ `http://127.0.0.1:<cổng khác>` khi UI chạy ở `127.0.0.1`) nhận cookie `wb_session` của admin. Không thuộc tính cookie nào giới hạn được việc này. Giảm thiểu bằng vận hành: dùng một profile trình duyệt riêng cho Workbench, hoặc một hostname riêng có front TLS.
  - Cookie qua HTTP thường trên loopback không có `Secure` (WB-003 D-3, 2026-12-22, đã xây; thay quyết định 2026-12-16 giữ `Secure`; với `https` luôn có `Secure`). Proxy viết lại cả `Host` và `Origin` thành dạng loopback thì vượt qua được lớp bảo vệ này, và người dùng của nó nhận cookie không `Secure`. Lý do đổi là các kết quả sau với cookie `Secure` (probe 2026-12-16, ĐX-58): engine bỏ cookie `Secure` trên `http://127.0.0.1` và `http://localhost` là Playwright Linux WebKit 27.2 (WebKitGTK): không lưu, không gửi; cookie không `Secure` đối chứng thì lưu và gửi. Chromium 156 và Firefox 157 trong cùng container Debian trixie arm64, và WebKit của Playwright trên macOS, giữ cookie. Safari 27.2 thật trên macOS 27 giữ cookie ở cả hai địa chỉ (5B-01, 2026-12-22, qua `safaridriver`, chưa kiểm cửa sổ thường; ADR-0010); Safari 27.2 thật trên macOS 26 và 15 bỏ cookie (2026-12-22), nên PM-13 (a) có hiệu lực. Bản đã sửa: Safari 27.2 thật và WebKit trên macOS 26.7.3 đăng nhập, tải lại và đăng xuất đúng ở cả hai địa chỉ; WebKit trên Linux cũng đạt (2026-12-22, WB-003 "Amendment D-3").
  - `WebRoot::load` mở mỗi file một lần, đối chiếu dev, inode và số link với lần liệt kê, và giới hạn số byte đọc; nhưng không có `O_NOFOLLOW` (`libc` không phải dependency của `wb-server`), nên một FIFO tráo vào giữa lần kiểm và lần mở làm lệnh mở chờ mãi lúc khởi động. Người làm được việc đó đã ghi được vào thư mục build. Hướng nâng: `O_NOFOLLOW | O_NONBLOCK` khi có `libc` (ADR-0024).

## Quyết định mở

1. Cơ chế cổng duyệt shell trong CLI headless (`shell.mode = approval`, AC-17): cần một cách để `claude -p` dừng giữa lượt và hỏi worker. **Chưa xác minh**; mục 03 (§6, spike S-03a cùng phiên với spike Seatbelt) chọn giữa duyệt trong luồng, đường lùi A, đường lùi B. Nếu không có cơ chế: adapter từ chối snapshot có `approval` (`policy.unsupported`). AC-17 khi đó chỉ làm được bằng bước duyệt ở mức `WorkflowTask` trước khi dispatch, mà mục 05 §7 đang để ngoài P0; đưa nó vào P0 cần PM duyệt ĐX-09 (`00-gaps.md`, G-26).
2. Crate seccomp và cách dựng namespace (tự viết bằng Rust hay gọi `bwrap`): SP-08 đã chạy 2026-12-24; kiến trúc sư chọn tự viết, `landlock` và `seccompiler` (ADR-0029, accepted 2026-12-24 sau rà soát bảo mật; security-reviewer đọc mã trước khi gộp phần C của WB-010).
3. Hồ sơ `container` trên macOS và Windows: theo kết quả S-09.
4. Xoay CA nội bộ (tin cậy kép trong giai đoạn chuyển): sau P0; P0 ghi quy trình thủ công.
