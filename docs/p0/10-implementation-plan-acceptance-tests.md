# 10. Kế hoạch triển khai P0 và acceptance test

Phiên bản: bản nháp phase 1, 2026-12-14. Thuật ngữ theo glossary của `00-overview.md`. Nguồn: goal §6, §7, §8; `source-details.md` §5 (kịch bản tham chiếu), §6 (loại xác minh của từng AC); mục 01 đến 09; ADR-0001 đến ADR-0019. Sửa sau review (`review-findings.md`): DoD 13 mục (§10), test cho node B, `out/` là symlink, event bị fence và bị cách ly, `DISPATCH_TASK` đã gửi chưa tới, ân hạn khởi động so với backoff 60 s.

Mục này sở hữu: thứ tự triển khai theo workstream WS-01 đến WS-08, các cổng đóng băng hợp đồng, mốc và phép kiểm cuối mỗi mốc, spike và tiêu chí đạt, check CI, một test tự động cho mỗi AC-01 đến AC-17 đúng loại xác minh của source, môi trường test và cơ chế tiêm lỗi, ánh xạ Definition of Done, ghi chú công sức và rủi ro.

Mục này không làm: thiết kế lại quyết định của mục khác. Chỗ nào test cần một quyết định chưa có, mục này ghi "phát hiện" và trỏ tới `00-gaps.md`.

Quy ước:
- Không có ngày lịch. Công sức tính bằng ngày công hoặc tuần công của một kỹ sư; mọi con số là **đề xuất, chưa đo**.
- "CP" là control plane. "Agent giả" là binary `wb-fake-agent` (mục 7.4). "Bản ghi" là bản ghi NDJSON của Claude Code (mục 7.5).
- Mã test tái dùng: C-xx (điểm crash, mục 05 §11), FI-xx (tiêm lỗi, mục 09 §13), SEC-xx (bảo mật, mục 08 §15, gồm SEC-26 theo ADR-0014, SEC-27 đến SEC-46 sau review lần 1, SEC-47 đến SEC-49 sau review lần 2, SEC-50 sau SP-01; C-19 đến C-21 và FI-24, FI-25 cũng thêm sau review lần 2). Phát hiện riêng của mục này đánh mã PH-xx, để không trùng mã F-xx của `review-findings.md`.

## 1. Nguyên tắc thứ tự

1. **Spike trước, trên đúng câu hỏi có thể đảo thiết kế.** Spike Seatbelt và S-03a chạy đầu tiên vì kết quả của chúng quyết định macOS có hồ sơ `process` không, `cli-login` có chạy trên macOS không, và AC-17 làm bằng cách nào (ADR-0003 điểm 6, ADR-0007, mục 03 §6).
2. **Đóng băng hợp đồng, rồi chạy song song.** Sau cổng G1 (mục 3), tám workstream làm song song trên các crate khác nhau; tích hợp ở các mốc.
3. **Đường thành công trước đường lỗi**, nhưng harness tiêm lỗi được dựng từ mốc M1, để mỗi tính năng có test lỗi ngay khi có đường thành công.
4. **Bộ acceptance test lái qua API và hook tiêm lỗi**, không khẳng định trên bảng nội bộ của triển khai native trừ khi AC đòi (AC-01 khoá ngoại, AC-09 bất biến). Lý do: spike Temporal phải chạy lại đúng bộ test này mà không sửa (mục 05 §13 tiêu chí 2).
5. **AC-12 chỉ tính ở lớp 1** (mục 08 §1): test bảo mật chạy trên hồ sơ cô lập thật của từng OS, không chỉ trên logic của agent giả.

## 2. Workstream: ánh xạ vào crate và mục thiết kế

| WS | Tên | Crate và module | Mục thiết kế | AC chính | Mức rủi ro khi chia task | security-reviewer |
|---|---|---|---|---|---|---|
| WS-01 | Core Domain và API | `wb-domain` (id, entity, kiểu giá trị); `wb-store` (migration, `projects`, `audit`); `wb-server::{api, api::auth, projects, agent_registry}`; sinh OpenAPI và kiểu TS; `apps/web` tối thiểu; sao chép `packages/ui` (ADR-0006) | 02, 07, 08 §11 | AC-01, AC-16 (đường API) | critical (đăng nhập, quyền) | có |
| WS-02 | Agent Runtime Abstraction | kiểu adapter trong `wb-domain`; `wb-worker::adapter` (trait, `claude_code`, spike `acp`); `wb-fake-agent`; bản ghi; bộ contract test | 03 | AC-06, AC-07, AC-08 | standard; phần spawn tiến trình là critical | có (spawn, env, redaction) |
| WS-03 | Workflow Orchestration | `wb-workflow` (hàm quyết định, `Orchestrator`, trait `WorkflowBackend`, `native`, `executions`); `wb-server::dispatcher`; timer, sweeper; spike Temporal | 05 | AC-04, AC-10, AC-15, AC-17 (trạng thái) | critical (đồng thời, migration) | có |
| WS-04 | Execution Node và Daemon | `wb-daemon` (`enroll`, `session`, `spool`, `supervisor`, `commands.log`, đối soát, `grant`, drain) | 04 | AC-02, AC-03, AC-05, AC-11 (phát hiện) | critical (spawn tiến trình, đồng thời) | có |
| WS-05 | Ephemeral Worker Runtime | `wb-worker` (`main`, IPC, `events`, `artifacts`, `ToolGate`, `mcp`, relay); `wb-daemon::sandbox` (`linux`, `macos`, `container`); chuẩn bị workspace | 04, 08 §6 | AC-05, AC-06, AC-12 | critical (cô lập) | có |
| WS-06 | Event Protocol và Communication | `proto/`; `wb-proto`; `wb-server::node_gateway` (`Connect`, ingest, relay outbox, `UploadArtifact`, `FetchSecret`); `wb-store::{events, outbox}` | 06, 07 §3.6 | AC-03, AC-09, AC-13 (truyền tải) | critical (đồng thời) | có |
| WS-07 | Security và Permission | `wb-server::{policy, secrets, node_gateway::pki}`; `wb-daemon::egress_proxy`; chuỗi hash audit; test liệt kê route; duyệt profile sandbox | 08, ADR-0010, 0011, 0014 | AC-12, AC-17 (policy), AC-02 (PKI) | critical | có |
| WS-08 | Observability và Evidence | log có cấu trúc, metric, `/metrics`, trace; `wb-server::artifacts`; vòng đời evidence; harness acceptance và tiêm lỗi (`wb-acceptance`) | 09, 07 §8 | AC-13, AC-14, AC-11 (evidence) | standard; upload là critical | có (upload) |

Việc chia task chi tiết (một chủ mỗi task, file rời nhau) làm theo skill `task-split` ở ticket triển khai, sau khi PM duyệt Deep Dive. Bảng trên chỉ chốt ranh giới workstream.

## 3. Hợp đồng và cổng đóng băng

| Mã | Hợp đồng | Mục sở hữu | Đóng băng ở |
|---|---|---|---|
| C1 | `proto/workbench/node/v1/*.proto`: service `NodeGateway`, `DaemonMessage`, `ControlMessage`, envelope, 28 payload event, 4 payload command (mục 06 §13; `UPLOAD_ARTIFACT` không có trong P0); IPC `WorkerIpc` (mục 04 §4) | 06, 04 | G1 |
| C2 | Kiểu domain trong `wb-domain`: id, 14 entity và bảng hỗ trợ, ba enum trạng thái và chữ ký hàm chuyển (mục 05), danh mục mã lỗi và bảng lớp retry (mục 09 §1), `NodeKind`, `IsolationProfile`, `CredentialMode`, `AgentFrameworkId` | 02, 05, 09 | G1 |
| C3 | Schema event: envelope, bảng trường theo loại stream, 28 loại, từ vựng đóng `TASK_REJECTED.reason`, `EXECUTION_PROGRESS.kind`, `EXECUTION_CANCELLED.confirmed` (mục 06 §2, §4) | 06 | G1 |
| C4 | Schema policy snapshot v1 và chữ ký hàm gộp (mục 08 §3) | 08 | G1 |
| C5 | Danh sách route HTTP và quyền (mục 02 §6.2, mục 08 §2); OpenAPI v1 | 02, 08 | G1 |
| C6 | Migration nền `0001` (mục 07 §3) | 07 | G1 |
| C7 | Hợp đồng adapter v1: trait `AgentFrameworkAdapter`, `AgentExecutionInput/Output`, kiểu con (mục 03 §2, §3) | 03 | G2, sau spike SP-05 |
| C8 | Trait `WorkflowBackend` (mục 05 §9) | 05 | G3, sau spike SP-06 |

Luật cổng:
- **G1** (cuối M0): C1 đến C6 đã merge; CI bảo vệ chúng (kiểm breaking của proto, drift OpenAPI, checksum migration; mục 6). Ở M0 kiểm proto là các test dựa trên descriptor của WB-001 OQ-8 (b), so với descriptor gốc đã commit; `buf lint` và `buf breaking` được đánh giá lại ở M1. Sau G1, đổi C1 đến C6 cần review của mục sở hữu và chỉ được cộng thêm (luật phiên bản của mục 06 §9, mục 07 §7). **Trạng thái: G1 đã tuyên bố ngày 2026-12-15** (PM chấp nhận phần A của WB-001, OQ-2 (b)); C1 đến C6 là `frozen` trong `docs/p0/contracts/freeze.json`; chỉ R1 đến R4 của `docs/p0/contracts/change-procedure.md` mở lại được. M0 vẫn mở tới khi WB-002 đóng (§5).
- **G2**: trước G2, C7 được đổi nhưng mọi đổi phải giữ bộ contract test xanh. Kết luận của SP-05 quyết G2 theo mục 03 §12.
- **G3**: trước G3, C8 được đổi. Kết luận của SP-06 quyết G3 theo mục 05 §13.
- C7 và C8 chưa đóng băng không chặn các workstream khác, vì chỉ `wb-worker::adapter` dùng C7 và chỉ `wb-workflow` thấy C8.

## 4. Spike

Kết quả của mỗi spike là một ghi chú trong `docs/p0/spikes/` (tên file ghi ở từng spike) cộng phần dữ liệu thu được; không phải mã giao. Spike nào chạm credential thật thì dùng tài khoản thử, không dùng tài khoản của người dùng thật.

### SP-01. Seatbelt lồng nhau (S-01 đến S-11) — đầu tiên, trên macOS

- Câu hỏi và cách làm: đúng bảng S-01..S-11 của mục 08 §7, cùng repo thử có hook và `.mcp.json` độc.
- Hộp thời gian: 3 ngày công (mục 08 §7). Ghi chú: `docs/p0/spikes/sp-01-seatbelt.md`, gồm profile SBPL cuối và danh sách thứ phải mở (file, mục Keychain, dịch vụ mach, host).
- Đạt: kết cục 1 của mục 08 §7 (S-01, S-03, S-04, S-05, S-08, S-10, S-11 đạt; thứ phải mở cho credential giới hạn trong danh sách file có tên dưới thư mục cấu hình của CLI và một danh sách dịch vụ mach có tên; không đọc được lịch sử, project hay memory của CLI).
- Trượt thì đổi gì:
  - Kết cục 2 hoặc 3: macOS không có hồ sơ `process`. Node cá nhân macOS chỉ chạy `container` với `api-key` khi bật `WB_API_KEY_TO_PERSONAL_NODES`. Điều kiện spike của ADR-0003 điểm 3 và ADR-0007 không thoả: đường `cli-login` chỉ còn trên Linux. Mục 01 §4.3, §4.4 và ma trận mục 08 §4 sửa các ô macOS thành "không nhận". AC-12 trên macOS không có hồ sơ `process` để chứng minh. DoD vẫn chạy trên Linux như ĐX-62 đã duyệt; khác biệt là macOS `process` không còn trong việc sau DoD. PM được báo (đổi trải nghiệm local trên Mac).
  - S-07 trượt: không chặn; ghi giới hạn đã biết (mục 08 §16).
  - S-09 trượt: hồ sơ `container` chỉ trên node Linux (mục 08 §7).
- **Trạng thái (2026-12-14): phần không cần CLI thật đạt; phần quyết định chờ CLI thật + tài khoản thử.** Ghi chú đã viết (`docs/p0/spikes/sp-01-seatbelt.md`, macOS 27.2.1 arm64, chương trình thay thế bằng C). S-04, S-05, S-08, S-11 đạt với profile nháp `spikes/sp-01-seatbelt/profiles/final.sb`; S-08 chỉ đạt sau hai luật bổ sung (mục 08 §6.2). S-07: survivor sống sót, tìm bằng heuristic (mục 08 §16). S-02: lồng nhau không được (đã xác nhận). BLOCKED: S-01, S-03, S-10 đúng nghĩa (cần `claude` thật với tài khoản thử, chạy trên một user macOS dùng riêng cho thử hoặc VM), S-06 (`codex` + API key thử), S-09 (máy có Docker Desktop hoặc Podman). Câu quyết định cho lần chạy CLI thật: CLI có chạy khi sandbox riêng tắt (hoặc bật mà hỏng) không, và credential `cli-login` nằm ở file có tên hay keychain đăng nhập. Phải thử thêm: runtime Node/Bun của CLI dưới luật `kern.proc`, TLS qua proxy (`com.apple.trustd`), `HTTPS_PROXY` và DNS qua proxy, IPv6 `::1` (S-05). Chưa có kết cục. Trạng thái mọi spike: `docs/p0/spikes/README.md`.
- **Trạng thái (2026-12-15): phần quyết định xong; PM chấp nhận kết cục 3 cho `cli-login` trên macOS `process`** (câu trả lời "SP-01: (a)"). Phần CLI thật (`claude` 2.1.346, ghi chú §10): S-01 PASS có điều kiện (đăng nhập cần `com.apple.SecurityServer` và đọc cả `login.keychain-db`; không cần file cấu hình nào); S-02 lồng không được nhưng CLI không từ chối chạy (kết cục 2 không xảy ra); S-03 PASS phần file (phần mạng chưa thử); S-10 phần đăng nhập: credential ở login Keychain, ranh giới theo file; S-10 mục mồi BLOCKED. Áp đường "Kết cục 2 hoặc 3" ở trên: mục 01 §4.3, §4.4 và ma trận 08 §4 đã sửa; `cli-login` chỉ còn trên Linux; node cá nhân macOS chỉ còn `container` với `api-key` khi bật `WB_API_KEY_TO_PERSONAL_NODES`, và hồ sơ đó còn chờ S-09. Đã trả lời thêm: runtime Bun của CLI chạy dưới hai luật S-08. Còn mở, không chặn quyết định: S-10 mục mồi trên tài khoản macOS thử (ACL theo mục, hộp thoại; có thể đảo quyết định), S-06 phần có API key, S-09, TLS trực tiếp và `com.apple.trustd`, làm mới token, IPv6 `::1` (S-05). **Việc mở, chưa quyết:** hồ sơ `process` macOS cho `api-key` với Keychain đóng (cần API key thử; 08 §7).

### SP-02. S-03a: sự kiện về Claude Code — cùng phiên với SP-01

- Câu hỏi: 13 câu của mục 03 §11.5, trên phiên bản `claude` sẽ ghim. Thu bộ bản ghi đầu tiên cho contract test (mục 7.5).
- Hộp thời gian: 2 ngày công. Ghi chú: `docs/p0/spikes/sp-02-claude-code.md`; bản ghi vào thư mục fixture.
- Đạt: câu 1, 2, 8, 9, 10, 11, 13 có câu trả lời và bản ghi (câu 10 quyết relay credential của ADR-0016 và công tắc `WB_API_KEY_RELAY_VERIFIED`, câu 11 và 13 quyết `cli-login` trên Linux và danh sách file đọc được); bộ dịch ở mục 03 §11.3 có thể viết mà không còn dòng "Chưa xác minh".
- Trượt thì đổi gì, theo từng câu:

| Câu (03 §11.5) | Nếu câu trả lời là "không" |
|---|---|
| 1. Hình dạng message, định danh delegate ổn định | Bộ dịch của mục 03 §11.3 viết theo hình dạng thật; nếu không có định danh delegate ổn định, `AGENT_DELEGATED` gắn theo thứ tự xuất hiện và AC-08 khẳng định yếu hơn (ghi rõ trong test) |
| 2. Cờ `--model`, `--max-turns`, cờ tool, MCP, chọn nguồn settings | Lớp cấu hình tư vấn mỏng hơn; ranh giới vẫn là sandbox (mục 08 §1); không đổi AC |
| 3. Bỏ qua settings và `.mcp.json` của project khi không `--bare` | Chỉ còn biện pháp dời file (mục 03 §11.6); SEC-17 vẫn phải đạt |
| 4. `--bare` còn subagent và project context | Không còn subagent: AC-08 chỉ chứng minh với `cli-login` trên node cá nhân (ĐX-10, PM duyệt 2026-12-14) |
| 5. Usage theo subagent | `attribution = ParentTotalOnly`; AC-08 không khẳng định usage của con |
| 6. Subagent gọi tiếp subagent | Tripwire của mục 03 §7 là biện pháp duy nhất; thêm kịch bản vào SEC-12 |
| 7. Lời gọi MCP giữ mở 15 phút | Không có cổng duyệt trong luồng: thử đường lùi A; A cũng không được thì đường lùi B, và AC-17 cần bước duyệt trước dispatch mà mục 05 §7 hiện để ngoài P0 (ĐX-09, PM duyệt 2026-12-14, chỉ khi câu 7 trượt). Đây là thay đổi phạm vi đã được duyệt có điều kiện; chỉ làm khi kết quả spike kích hoạt điều kiện |
| 8. Có `result` sau SIGINT | Adapter coi "thoát sau SIGINT không có `result`" là Cancelled hợp lệ |
| 9. File cấu hình CLI mở | Danh sách ở mục 03 §11.6 sửa theo bản theo dõi file |
| 10. CLI tôn trọng `ANTHROPIC_BASE_URL` (cả khi không `--bare`) | Relay credential của ADR-0016 không dùng được cho CLI này; giữ giai đoạn tạm của ADR-0016 điểm 6 (key trong môi trường, chỉ cho người giữ `secret.write`) và báo PM |
| 11. Tên biến tắt tự cập nhật; nơi CLI giữ credential `cli-login` trên Linux | Biến: sandbox chặn ghi thư mục cài CLI (mục 08 §6.2) là lớp duy nhất. Đường credential Linux chưa biết: `cli-login` trên Linux tắt (mục 08 §6.1) |
| 12. Biến tắt lưu lượng không thiết yếu | Allowlist không mở host telemetry nào (mục 08 §8); lưu lượng đó bị proxy chặn và ghi `EGRESS_DENIED`; không đổi AC |
| 13. `cli-login` chạy với chỉ file credential ghi được và danh sách đọc có tên; `CLAUDE_CONFIG_DIR` riêng mỗi execution | CLI đòi đọc lịch sử, project hay memory, hoặc ghi ngoài file credential, và `CLAUDE_CONFIG_DIR` không khắc phục được: `cli-login` tắt trên Linux (mục 08 §6.1), macOS là kết cục 3 (mục 08 §7); node cá nhân chỉ còn `api-key` khi bật `WB_API_KEY_TO_PERSONAL_NODES`. PM được báo (đổi trải nghiệm local) |

### SP-03. TLS của `tonic`: client auth tuỳ chọn, chứng chỉ peer theo request, giới hạn giải mã

- Câu hỏi: hai điểm **Chưa xác minh** của mục 01 §7 và 08 §10 (ADR-0014), và giới hạn giải mã mặc định của `tonic` 0.14 (mục 06 §10, Quyết định mở của 06).
- Hộp thời gian: 2 ngày công, Linux, trong M0. Ghi chú: `docs/p0/spikes/sp-03-tonic-tls.md`.
- Đạt: một server `tonic` 0.14 nhận cả client có và không có chứng chỉ trên cùng cổng; handler đọc được chứng chỉ peer; giới hạn message đặt tường minh được.
- Trượt: phương án lùi của ADR-0014 (listener thứ ba chỉ cho `Enroll`); mục 01 §5.3 thêm dòng listener; compose publish thêm một cổng.
- **Trạng thái (2026-12-14): đạt trên macOS arm64; còn chạy lại trên Linux trước khi đóng M0.** Ghi chú `docs/p0/spikes/sp-03-tonic-tls.md` (`tonic` 0.14.10, 50 check đạt, 0 trượt). Phương án lùi của ADR-0014 không dùng; chỉ quay lại nếu lần chạy Linux khác kết quả. Kết quả đã đưa vào: 01 §7, 04 §6, §7.3, 06 §10, §13, 02 (`wb-proto`), 08 §10, SEC-26, SEC-36, ADR-0014 và ADR-0017 (ghi chú Status). "Đạt" không phủ những điều spike chưa thử: nạp root từ fingerprint CA trong token (task enroll phải viết và kiểm), keepalive 60 s và idle 10 phút (spike dùng 10 s/5 s, idle 35 s), edge hay proxy giữa hai bên (SP-04), handler đọc tiếp sau lỗi decode, CRL, OCSP, CA trung gian, TLS 1.2. **Bổ sung 2026-12-22:** đã chạy lại trên Linux x86_64 (runner GitHub): 50 check đạt, 0 trượt; WB-002 B-04 đạt.

### SP-04. Connector HTTP CONNECT cho proxy công ty

- Câu hỏi: `Endpoint::connect_with_connector` qua proxy HTTP CONNECT (ADR-0002 Consequences; research §2).
- Hộp thời gian: 2 ngày công, sau M2, không chặn đường chính. Ghi chú: `docs/p0/spikes/sp-04-connect-proxy.md`.
- Đạt: daemon nối listener node qua một proxy CONNECT thử, mTLS còn nguyên, stream sống qua 10 phút im lặng.
- Trượt: P0 chỉ hỗ trợ đường ra trực tiếp; `upstream_proxy` của `daemon.toml` (mục 01 §9.2) chỉ dùng cho egress proxy; tài liệu cài đặt ghi giới hạn.

### SP-05. Adapter thứ hai `acp` — kiểm chứng abstraction

- Câu hỏi và tiêu chí: đúng 6 tiêu chí của mục 03 §12.
- Hộp thời gian: 5 ngày công, sau khi adapter `claude-code` qua contract test (cuối M3). Ghi chú: `docs/p0/spikes/sp-05-acp.md`.
- Đạt cả sáu: G2, đóng băng C7.
- Trượt: theo mục 03 §12 "Kết luận": chỉ thêm trường tuỳ chọn thì G2 có sửa; phải đổi chữ ký, thêm trường bắt buộc, event type hay bảng trạng thái thì sửa C7 trước G2, chạy lại contract test của `claude-code`, báo PM vì chạm mục 05 hoặc 06. Bằng chứng AP-04 trong P0 (mục 02 §8.1: diff của `acp` không chạm crate ngoài `wb-worker`) chỉ có khi spike này đạt.

### SP-06. Temporal Rust SDK — kiểm chứng `WorkflowBackend`

- Câu hỏi và tiêu chí: đúng 6 tiêu chí của mục 05 §13.
- Hộp thời gian: 5 ngày công, sau M5 (cần bộ acceptance test hoàn chỉnh). Ghi chú: `docs/p0/spikes/sp-06-temporal.md` (go hoặc no-go).
- Đạt: G3, đóng băng C8. Temporal vẫn không giao trong P0 (ADR-0004 điểm 4).
- Trượt tiêu chí 1 hoặc 3: sửa C8 trước G3 (mục 05 §13). Trượt tiêu chí khác: ghi no-go kèm lý do; không đổi P0.

### SP-07. Vỏ Tauri tải UI từ xa

- Câu hỏi: hai điểm **Chưa xác minh** của ADR-0012 (IPC cho URL từ xa khi capability rỗng; cookie session của WKWebView).
- Hộp thời gian: 1 ngày công, trước task dựng vỏ desktop. Ghi chú: `docs/p0/spikes/sp-07-tauri.md`.
- Đạt: trang từ xa không gọi được lệnh IPC nào; cookie `wb_session` sống qua lần mở lại ứng dụng.
- Trượt: chặn IPC tường minh bằng cấu hình; nếu không được thì phương án B của ADR-0012 (bọc bản build, CORS) và PM được báo. Vỏ desktop không thuộc AC nào, nên spike này không chặn DoD.

### SP-08. Nền sandbox Linux

- Câu hỏi: user namespace không đặc quyền trên các bản phân phối đích và trên runner CI (mục 08 §6.1, giới hạn AppArmor của Ubuntu là **Chưa xác minh**); chọn crate seccomp và cách dựng namespace (tự viết hay gọi `bwrap`; mục 08 Quyết định mở 2); hành vi `RLIMIT_AS` với CLI dựa trên Node; worker trong hồ sơ `container` có nhận EOF trên stdin khi daemon chết không (mục 04 §4.1, **Chưa xác minh**; nếu không, daemon mới dọn container theo nhãn lúc đối soát).
- Hộp thời gian: 3 ngày công, trong M0. Ghi chú: `docs/p0/spikes/sp-08-linux-sandbox.md`.
- Đạt: một tiến trình thử chạy trong namespace + Landlock + seccomp trên runner CI và trên ít nhất một bản phân phối đích; SEC-01, SEC-04, SEC-05 dạng thô đạt.
- Trượt trên runner CI: test hồ sơ `process` Linux chạy trên runner tự quản lý; CI dùng chung chỉ chạy hồ sơ `container`. Trượt trên bản phân phối đích: tài liệu cài đặt ghi bước cấp profile AppArmor, hoặc node đó chỉ báo `container` (mục 08 §6.1).
- **Trạng thái (2026-12-24): xong trên runner Ubuntu 24.04 của GitHub, tính là cả runner CI lẫn bản phân phối đích theo 10-PM-2 (a) của WB-010.** Ghi chú `docs/p0/spikes/sp-08-linux-sandbox.md` (135 đạt, 15 trượt, 2 không chạy). Máy nguyên trạng chặn user namespace; đạt sau khi cài một profile AppArmor. Quyết định: ADR-0029 (accepted 2026-12-24). Phải chạy lại trên một máy Linux thường trước khi đóng M4. CLI thật chưa chạy trong sandbox này.

## 5. Mốc

Mỗi mốc kết thúc bằng một phép kiểm chạy được, không phải bằng "code xong".

```mermaid
flowchart LR
  M0[M0 Spike + hợp đồng<br/>G1] --> M1[M1 Khung xương]
  M1 --> M2[M2 Kênh node]
  M1 --> M3[M3 Worker + adapter]
  M2 --> M4[M4 Đường thành công]
  M3 --> M4
  M4 --> M5[M5 Đường lỗi + khôi phục]
  M5 --> M6[M6 Bảo mật đầy đủ + triển khai thứ hai<br/>G2, G3]
  M3 -.-> SP05[SP-05 acp]
  M5 -.-> SP06[SP-06 Temporal]
  SP05 -.-> M6
  SP06 -.-> M6
```

| Mốc | Nội dung | Workstream | Phép kiểm cuối mốc |
|---|---|---|---|
| M0 | SP-01, SP-02 (macOS), SP-03, SP-08 (Linux); viết C1 đến C6 | mọi WS (chủ hợp đồng), WS-05, WS-07 (spike) | Ghi chú spike đã merge; test lint dựa trên descriptor (WB-001 OQ-8 (b); `buf` đánh giá lại ở M1) qua trên `proto/`; `wb-domain` biên dịch, mỗi dòng của ba bảng chuyển trạng thái (mục 05 §2, §3, §4) có một unit test của hàm chuyển; migration `0001` chạy được trên Postgres trống; G1. **Trạng thái 2026-12-15:** phần A (C1 đến C6, khung workspace, các phép kiểm M0; WB-001) PM đã chấp nhận, G1 đã tuyên bố; phần B còn mở dưới WB-002, chờ tài nguyên PM cấp: phần quyết định của SP-01, SP-02, chạy lại SP-03 trên Linux, SP-08, chạy các phép kiểm của phần A trên Linux, rồi đóng M0. **Trạng thái 2026-12-24:** SP-03 trên Linux và SP-08 xong trên runner của GitHub; phần còn mở của B-01 và B-03 PM đã chuyển sang M3 (duyệt lần 40); đối chiếu cuối đã chuẩn bị ở `docs/specs/WB-002.md`, mục "B-07, final comparison (prepared, not closed)". M0 còn mở tới khi PM quyết |
| M1 | Ba binary, CI đầy đủ, compose, đăng nhập, project | WS-01, WS-06 (khung), WS-08 (harness) | Mọi check CI ở mục 6 xanh; `compose up` local: `/healthz` và `/readyz` trả 200; `wb-server admin create` rồi đăng nhập; **AC-01 xanh**. **Trạng thái 2026-12-15:** M1 tách thành WB-003 (phần A, B, C) cùng WB-004 và WB-005 (mới đề xuất, chưa có spec). Phần A của WB-003 PM đã chấp nhận ngày 2026-12-15. Đã chứng minh trên `wb-server` native ở máy dev (macOS arm64, Postgres dùng một lần): `wb-server migrate` (3A-04), `wb-server admin create` (3A-09) rồi đăng nhập (3A-12), `/healthz` và `/readyz` trả 200 (3A-05, 3A-06). Chưa chứng minh: organization, workspace, project và AC-01 (phần B); các check CI của M1 và một lệnh `scripts/check.sh` chạy hết (phần C); `/healthz`, `/readyz` dưới `compose up` và pipeline CI hosted (WB-004); phần web, TS của CI-04, CI-15 (WB-005). M1 còn mở. **Trạng thái 2026-12-16:** WB-003 được PM chấp nhận đủ: phần B ngày 2026-12-15 tại `a727b43`, phần C ngày 2026-12-16 tại `e5c68b7` (`00-gaps.md`, duyệt lần 8, 9). `scripts/check.sh` xanh tại `e5c68b7` với 1056 test (báo cáo EM). WB-003 đã chứng minh trên server native ở máy dev: ba binary cùng phiên bản (3C-08); organization, workspace, project, vai trò và **AC-01** (AT-01, cấu hình local và hosted); WB-003 thêm CI-02, CI-03, CI-06 (c), (e), CI-07, CI-08, CI-10, CI-11. Một lệnh `scripts/check.sh` chạy chúng cùng các check của WB-001 (CI-01, CI-05 bằng test descriptor, CI-06 (a), (b), (f), (g), phần Rust của CI-12); CI-06 (d) cần bản release thứ hai. Còn mở cho M1: WB-004 (container, `compose up` với `/healthz` và `/readyz` trả 200, pipeline CI hosted trên Linux và macOS, `cargo deny`, bản build release, đánh giá lại `buf`; chưa có spec, cần máy có Docker hoặc Podman, remote và runner Linux, PM-6, PM-7, PM-8); WB-005 (web UI, TS của CI-04, JS của CI-12, CI-15, Playwright, kiểm cookie `Secure` trên Chrome, Firefox và Safari (ĐX-58); chưa có spec, PM-5, PM-8); chạy phần A đến C trên Linux; security-reviewer ký mục 12 các điểm 6, 7, 8 phần đã có. Việc mở của PM: T-10, chứng minh MSRV Rust 1.88, Mac/SP-01 (`api-key`), `readOnly`, phương án (a) cho hạn chế ghim admin cuối, đề xuất WB-006. Phần B của WB-002 (spike) thuộc đóng M0, dùng chung tài nguyên với WB-004. M1 còn mở. **Cập nhật 2026-12-16 (`00-gaps.md`, duyệt lần 10, 11):** T-10 đã quyết (metric viết tay), `readOnly` đã quyết (đọc chặt), MSRV Rust 1.88 đã giao cho job `msrv` của WB-004 (chưa chứng minh tới khi build với Rust 1.88 xanh). PM đã duyệt spec WB-004 và WB-005 với mọi mặc định; cả hai chưa xây. WB-004 chạy compose trên máy ảo Colima của Mac (PM-8 (a)); pipeline hosted là phần C, hoãn tới khi PM tạo remote (PM-6 (b)). Việc mở của PM còn: Mac/SP-01 (`api-key`), S-10, phương án (a) cho hạn chế ghim admin cuối, WB-006. M1 còn mở. **Cập nhật 2026-12-16, sau (`00-gaps.md`, mục "Tình trạng WB-004 phần A"):** WB-004 phần A đã xây, review và sửa; 4A-01 đến 4A-32 đạt, 4A-33 (mới) chờ chạy lại; MSRV Rust 1.88 đã chứng minh (4A-07, build gọn); `cargo deny` và bản build release đạt; chờ PM chấp nhận. Phần B (compose trên Colima) bắt đầu. M1 còn mở. Cập nhật từ 2026-12-17 và việc đóng M1: xem dưới bảng. |
| M2 | Enroll, `Connect`, heartbeat, capability, vô hiệu, gia hạn, reconnect, spool (chỉ event của daemon) | WS-04, WS-06, WS-07 (PKI) | **AC-02 xanh**; phần node của AC-03 (FI-04 không có execution) xanh; SEC-20, SEC-22, SEC-26 xanh. **Đã đóng 2026-12-24** (PM, duyệt lần 44): AC-02 chứng minh từng bước, chạy trọn ở M4; các bước hoãn ghi ở cuối `docs/specs/WB-008.md` |
| M3 | Daemon spawn worker trong hồ sơ `process` Linux và `container`; IPC; agent giả; adapter `claude-code` trên bản ghi | WS-02, WS-05, WS-04 (supervisor) | **AC-05, AC-06, AC-07, AC-08 xanh** với agent giả và bản ghi; một lần chạy sống `claude` với `api-key` qua adapter; SEC-01, SEC-04 thô xanh |
| M4 | Submit tới report: dispatch, ingest, upload evidence, T11, run Completed | WS-01, WS-03, WS-06, WS-08 | **AC-04, AC-09, AC-13, AC-16 xanh**; phần đường thành công của AC-14 xanh; một lần chạy kịch bản tham chiếu với `claude` thật. **Trước khi giao việc đầu tiên** (bổ sung 2026-12-25): daemon kiểm được người submit là chủ của node cá nhân (04 §8.2 bước 7; đã dựng ở WB-012 phần A, 2026-12-26, chưa nghiệm thu). Danh sách đầy đủ của điều kiện: `docs/specs/WB-012.md`, mục "Gate before the first dispatch" |
| M5 | Mọi đường lỗi: lease, fence, Suspended, huỷ, duyệt, restart | WS-03, WS-04, WS-06, WS-08 | **AC-03 (đủ), AC-10, AC-11, AC-14 (đủ), AC-15, AC-17 xanh**; mọi C-xx và FI-xx trong ma trận mục 9 xanh |
| M6 | Ma trận bảo mật đầy đủ; SP-05, SP-06; sau DoD theo ĐX-62: macOS `process` chỉ nếu PM mở hồ sơ `api-key` sau phép thử của 08 §7 (`cli-login` macOS: kết cục 3, không có), chuỗi audit, vỏ Tauri (sau SP-07) | WS-05, WS-07, WS-02, WS-03 | **AC-12 xanh** trên Linux `process` và `container` (điều kiện DoD); trên hồ sơ macOS khi có (sau DoD, ĐX-62); G2, G3; security-reviewer ký duyệt danh sách mục 12; rà DoD (mục 10) |

**Trạng thái mốc M1, từ 2026-12-17**

**Cập nhật 2026-12-17 (`00-gaps.md`, duyệt lần 13 đến 16):** câu "chờ PM chấp nhận" ở trên đã cũ.
- PM đã chấp nhận WB-004 phần A ngày 2026-12-16 (lần 13).
- PM đã chấp nhận WB-004 phần B và WB-005 phần A ngày 2026-12-17 (lần 14, nguyên văn "duyệt theo đề xuất của advisor"). Điều kiện review cuối đã đạt (lần 15).
- Đã chứng minh: `compose up` với `/healthz` và `/readyz` trả 200 trên Colima; 4B-01 đến 4B-26 đạt; `scripts/check.sh` đầy đủ trong container Linux arm64 (4B-20).
- Còn lại cho M1:
  - WB-007 (nợ M1, lần 16): đã xong, commit `5dda8a3` và `b8c8fab`;
  - WB-005 phần B (5B): PM chấp nhận ngày 2026-12-22 (lần 18); Firefox bản phát hành không chạy, ĐX-58 còn mở cho WKWebView;
  - WB-004 phần C, tức pipeline CI hosted trên Linux và macOS, chờ PM tạo remote;
  - security-reviewer ký điểm 8 của §12, cần 4C-07.
- M1 còn mở tại thời điểm 2026-12-17.

**Cập nhật 2026-12-22 (`00-gaps.md`, duyệt lần 26): M1 đã đóng** tại `98c95aa`.
- WB-004 phần C đạt 4C-01 đến 4C-09 (run 51069146628, pull request run 51074656889; chi tiết ở `docs/specs/WB-004.md`).
- Security-reviewer ký §12 các điểm 6, 7, 8 và 13 cho phần đã có. Không ký phần chưa xây: break-glass (điểm 8), chuỗi HMAC audit (điểm 8, sau DoD), sanitize markdown và `Content-Disposition` cho evidence (điểm 7).
- Điều kiện C1: URL cơ sở dữ liệu chuyển sang file trước khi nghiệm thu M2 (WB-008, phần A).
- Điều kiện C2: break-glass của ĐX-64 phải có ticket và xong trước khi lưu event hay evidence thật của agent. EM mở ticket trước M3.
- Kho private trên gói hiện tại không có branch protection: EM chỉ gộp khi CI xanh. Nâng gói là việc của PM.
- Còn mở, không thuộc M1: ĐX-58 cho WKWebView; Firefox bản phát hành trên Mac; Linux arm64 trên pipeline hosted; M0 (WB-002 phần B, SP-01 `api-key`)

Song song sau G1 (mỗi làn chạm crate riêng):
- Làn A: WS-01 và WS-03 (`wb-server::{api, projects, agent_registry, dispatcher}`, `wb-workflow`).
- Làn B: WS-06 và WS-04 (`wb-server::node_gateway`, `wb-store::{events, outbox}`, `wb-daemon` trừ `sandbox` và `egress_proxy`).
- Làn C: WS-05 và WS-02 (`wb-worker`, `wb-daemon::sandbox`, `wb-fake-agent`).
- Làn D: WS-07 (`wb-server::{policy, secrets, node_gateway::pki}`, `wb-daemon::egress_proxy`).
- Làn E: WS-08 (`wb-server::artifacts`, log, metric, `wb-acceptance`).

Điểm nối giữa các làn: M2 cần làn B và PKI của làn D; M3 cần làn C và `supervisor` của làn B; M4 cần mọi làn. Hai làn cùng cần sửa một file (ví dụ `wb-server/src/main.rs` để nối module) thì file đó thuộc làn A; làn khác gửi thay đổi qua chủ làn A.

## 6. Check CI

Mọi check chạy mỗi pull request trừ khi ghi khác. Check nào fail thì PR không merge.

| Check | Kiểm gì | Nguồn luật | Cách |
|---|---|---|---|
| CI-01 Luật phụ thuộc crate | Cạnh phụ thuộc giữa crate nội bộ và thư viện bên thứ ba khớp ma trận mục 02 §3 | 02 §3, §4 | Đọc `cargo metadata`, so với danh sách cạnh được phép (file trong repo). Crate chỉ dùng cho test (`wb-acceptance`, `wb-fake-agent`) có danh sách riêng và không được là phụ thuộc của crate phát hành |
| CI-02 Luật trong crate | `use wb_store` trong `wb-workflow` chỉ dưới `src/native/` và `src/executions/`; `axum` chỉ dưới `api/`; `tonic`, `wb_proto` chỉ dưới `node_gateway/`; literal `frameworkId` chỉ trong `wb-worker/src/adapter/` và test | 02 §4 | Grep có danh sách ngoại lệ |
| CI-03 Bên ghi duy nhất | Mỗi hàm ghi của `wb-store` chỉ được gọi từ module ở bảng mục 07 §4 | 07 §4 | Grep lời gọi theo bảng; thay bằng lint nếu nhiễu (mục 02 Quyết định mở) |
| CI-04 Drift OpenAPI và TS | Mô tả API sinh từ mã khớp bản đã commit; kiểu TS sinh lại không có diff | 02 §6.4 | `wb-server openapi` rồi sinh kiểu TS, `git diff --exit-code` |
| CI-05 Proto lint và breaking | `proto/` đạt lint; không thay đổi phá vỡ so với nhánh chính trong `workbench.node.v1` | 06 §9 | `buf lint`, `buf breaking` (công cụ: đề xuất, **Chưa xác minh** trong research; ticket khung xương ghim). Thay thế nếu không dùng `buf`: so descriptor bằng một test |
| CI-06 Migration | (a) chạy mọi migration trên Postgres trống, đúng phiên bản ghim (≥ 15, vì `NULLS NOT DISTINCT`); (b) checksum của file migration đã merge không đổi; (c) không có file migration lùi; (d) khôi phục dump của bản phát hành trước rồi migrate tiến; (e) `wb-server` từ chối khởi động khi phiên bản schema khác phiên bản binary cần, và khi thấy `WB_MIGRATION_DATABASE_URL` trong môi trường của mình; (f) hai lệnh `wb-server migrate` chạy cùng lúc: advisory lock, đúng một bên migrate; (g) role ứng dụng không `UPDATE`, `DELETE` được `platform_event`, `audit_record`, `execution_policy_snapshot`, và không chạy được DDL | 07 §5, §7; 01 §10 | Test tích hợp với Postgres trong CI; (d) bắt đầu có từ bản phát hành thứ hai |
| CI-07 Lint của hàm quyết định | `SystemTime::now()`, `rand::random()` và IO bị cấm trong module hàm quyết định của `wb-workflow` | 05 §9, §13 | `clippy` với `disallowed-methods`; kiểm phụ thuộc của module |
| CI-08 Luật route | Mọi route trong router có đúng một luật quyền khớp bảng mục 08 §2; route thiếu luật làm test fail (SEC-23) | 08 §2 | Test liệt kê route từ router |
| CI-09 Contract test adapter | Bộ test không phụ thuộc adapter chạy trên mọi bản ghi đã lưu | 03 §13 | Test của `wb-worker`, không mạng |
| CI-10 Hạt giống secret | Sau bộ acceptance test, không chuỗi secret hạt giống nào (mục 7.6) xuất hiện trong dump DB, log của ba binary, spool, thư mục artifact | 06 §11, 08 §9, 09 §6 (SEC-11) | Quét sau khi bộ test chạy |
| CI-11 Failpoint tắt trong bản phát hành | Bản build phát hành không có feature `failpoints`, `temporal-spike` | 02 §5; mục 7.3 | Kiểm feature của artifact build |
| CI-12 Định dạng và lint | `cargo fmt --check`, `clippy -D warnings`, lint JS của `apps/web` | | |
| CI-13 Bộ acceptance trên Linux | AC-01 đến AC-17 với agent giả, hồ sơ `process` Linux và `container` | mục 8 | Chạy mỗi PR nếu thời gian cho phép, nếu không thì mỗi lần merge vào nhánh chính và bắt buộc trước khi đóng mốc |
| CI-14 Bộ trên macOS và test sống | Hồ sơ `process` macOS (chỉ nếu hồ sơ `api-key` được mở, 08 §7); `claude` thật với `api-key` | mục 7.7 | Hằng đêm và trước khi đóng mốc; không chạy mỗi PR (chi phí, máy macOS) |
| CI-15 Sơ đồ Mermaid | Mọi khối `mermaid` trong `docs/` render được | F-25 của review | `mmdc` trên từng khối; lỗi parse làm PR fail |

## 7. Môi trường test

### 7.1 Stack compose cho test

- Dùng chính file compose của mục 01 §8, cộng một file phủ cho test. `wb-server` build từ mã nguồn với feature `failpoints`. Postgres đúng phiên bản ghim.
- Cấu hình rút ngắn thời gian (control plane đặt qua biến của mục 01 §9.1 và gửi xuống daemon trong `Welcome`, ADR-0018): heartbeat 1 s; lease 3 chu kỳ (3 s); trần backoff kết nối lại 4 s (lớn hơn lease, như sản xuất 60 s so với 45 s); ân hạn khởi động = trần backoff + lease = 7 s; `reconcile_timeout` 2 lease = 6 s, `reconcile_timeout_max` 60 s; `cancel.grace_ms` 3 s; `kill_grace` 3 s (worker gửi SIGTERM cho agent ở 3 s, SIGKILL ở 4 s, daemon kill sandbox ở 6 s, timer `cancel_grace` ở 3 + 3 + 3 = 9 s; thứ tự ba mốc giữ như sản xuất, mỗi khoảng cách ít nhất 2 s để test không phụ thuộc lập lịch); `timeout_ms` 10 s cho FI-22 (timer `execution_timeout` ở 13 s, đồng hồ cứng của daemon ở 10 + 3 + 3 + 3 = 19 s); `WB_API_KEY_RELAY_VERIFIED = true` cho mặc định của stack test (SEC-34, `read-env`), SEC-48 chạy thêm một lần với `false`; `retry.infrastructure.backoff.initial_ms` 1 s (C-19); `eventAckTimeoutMs` 6 s (daemon không nhận `EventAck` thì đóng stream và vào backoff, cần cho FI-24); `evidence_wait` 4 lease (12 s); `approval.timeout_ms` 20 s cho test hết hạn; cửa sổ quota theo node 60 s, `maxInFlightEvents` 5 000 (FI-25). Mọi so sánh lease và hạn command dùng đồng hồ của Postgres, nên phía control plane không cần giả đồng hồ. Riêng C-17 cần đồng hồ node lệch: dùng FJ-9 (mục 7.3).
- Mặc định sản xuất (mục 05 §10): heartbeat 15 s, lease 45 s, trần backoff 60 s, ân hạn khởi động 105 s, `kill_grace` 15 s, `reconcile_timeout_max` 30 phút. Tỷ lệ của cấu hình test giữ trần backoff lớn hơn lease như sản xuất, nên C-15 (AT-10) chứng minh ân hạn đủ dài cho daemon đang ở bậc backoff cao nhất.
- Node chạy ngoài compose, trên host của runner: `wb-daemon` và `wb-worker` build từ cùng commit (luật cùng phiên bản, mục 01 §10).

### 7.2 Harness `wb-acceptance`

- Crate chỉ dùng cho test, không phát hành. Lái hệ thống qua API HTTP như UI, và qua các hook tiêm lỗi ở mục 7.3.
- Đọc DB chỉ khi AC đòi (AC-01 ràng buộc, AC-09 bất biến); các test được đánh dấu "không phụ thuộc backend" không đọc bảng của `wb-workflow::native` (dùng lại cho SP-06).
- Gom stdout và stderr JSON của ba binary vào một thư mục mỗi test để kiểm log (AC-14) và quét hạt giống secret (CI-10).
- Từ M1 (WB-003 T-13, PM duyệt 2026-12-15; hợp đồng 2.17 của `docs/specs/WB-003-tasks.md`): máy dev không có container runtime, nên harness chạy `wb-server` native (bản build có feature `failpoints`, đường dẫn trong `WB_SERVER_BIN`) trên cluster Postgres dùng một lần, một server và một thư mục log cho mỗi test. Mỗi test chạy `wb-server migrate` bằng URL của role chủ rồi `serve` bằng URL của role ứng dụng, trên cổng loopback tự chọn. FJ-3 là dừng và chạy lại tiến trình; FJ-4 chạy trên cluster riêng (cổng khác) để không làm hỏng test khác. Cấu hình hosted (3B-28) được giả bằng `WB_PUBLIC_URL=https://wb.test` và header `Host`, `Origin` tương ứng trên HTTP loopback. Client HTTP của harness không giữ cookie jar và không theo redirect; nó bỏ qua cờ `Secure` (HTTP loopback) nhưng kiểm cờ đó trên header. Cuối mỗi test harness kiểm mọi dòng stdout là một object JSON của mục 09 §6 và quét log, bản dump DB và artifact tìm hạt giống secret (mục 7.6). Backend compose (mục 7.1) đến với WB-004.
- Một client gRPC giả làm daemon (dùng `wb-proto`) để gửi event có chủ đích sai: trùng, có khoảng trống, fence cũ, `event_id` khác cùng khoá, `correlationId` sai. Harness enroll được hai client giả với hai chứng chỉ node khác nhau (node A và node B), để B gửi message cho execution đang giao cho A, kể cả id của A trong payload (SEC-27 đến SEC-30, ca a đến f), và gửi vượt quota phía control plane (SEC-43); client giả cũng phát lại một spool lớn như daemon trung thực (FI-25). Một upstream giả của nhà cung cấp (HTTP trên TLS, chứng chỉ do một CA riêng của test ký, ADR-0034; ghi lại request nhận được, trả 302 khi được yêu cầu) cho SEC-34.

### 7.3 Cơ chế tiêm lỗi

| Mã | Cơ chế | Dùng cho |
|---|---|---|
| FJ-1 | Relay TCP trong harness đứng giữa daemon và listener node: cắt, giữ im lặng, cắt nửa chiều | AC-03, AC-10, AC-15 (C-06, C-07, C-11, C-14, C-16, FI-04 đến FI-06, FI-22, FI-23) |
| FJ-2 | Kill tiến trình: harness đọc `workers/<id>.json` của daemon để lấy pid, gửi SIGKILL cho worker hoặc daemon | AC-11, AC-05 (FI-01, FI-02, FI-09, C-04) |
| FJ-3 | Restart control plane (dừng và chạy lại container `wb-server`) tại thời điểm chọn, kể cả hai lần liên tiếp | AC-10, AC-17 (FI-07, C-05, C-08, C-15) |
| FJ-4 | Dừng Postgres trong khoảng chọn | AC-10 (FI-08, FI-24, C-20) |
| FJ-5 | Failpoint trong mã sau feature `failpoints` (tắt trong bản phát hành, CI-11): `cp.after_e3_commit`, `cp.after_sent_at_before_push`, `cp.between_validating_ready`, `cp.outbox_vs_sweeper_race`, `daemon.after_spawn_before_accept`, `daemon.crash_in_workspace_prep`, `worker.ignore_stdin_eof`, `worker.ignore_cancel` (worker nhận `Cancel` mà không làm gì), `worker.ignore_deadline` (worker không tự dừng ở `timeout_ms`), `cp.tamper_snapshot_hash`, `proxy.respond_429`, `store.audit_fail` (ghi audit thất bại trong `wb_store::audit::append`, trước câu `INSERT`; thêm 2026-12-15, WB-003 T-14), `node.ca_not_loaded`, `node.listener_down`, `node.auth_layer_off`, `daemon.renew_discard` (thêm 2026-12-22, WB-008; các biến `WB_TEST_*` đi kèm chỉ được đọc trong bản build có feature này, `docs/specs/WB-008-tasks.md` 2.2; `wb-daemon` có feature `failpoints` riêng). Cơ chế từ M1: feature Cargo `failpoints` trên `wb-server` và `wb-store`, bật từng failpoint bằng `WB_FAILPOINTS=<tên>,<tên>` (mục 01 §9.1); bản build không có feature không đọc biến này và mọi failpoint là hằng `false`. Từ 2026-12-15 (review phần A của WB-003): feature `failpoints` gặp `compile_error!` khi tắt `debug_assertions`, nên chỉ build được ở profile debug (hoặc profile bật `debug_assertions`); stack test của mục 7.1 build `wb-server` như vậy; `serve` ghi một dòng `warn` liệt kê failpoint đang bật; CI-11 vẫn kiểm feature của artifact release. Viết tay, chưa dùng crate `fail`; thêm crate khi có nhiều failpoint | C-01, C-01b, C-02, C-03, C-12, FI-03, FI-10, FI-14, FI-17, FI-20, FI-22, AC-04 (`snapshot_invalid`); WB-003 3A-27, 3B-07 (`store.audit_fail`) |
| FJ-6 | Chế độ của agent giả (mục 7.4) | AC-06 đến AC-08, AC-11, AC-12, AC-15 |
| FJ-7 | Client gRPC giả làm daemon, một hoặc hai node (mục 7.2) | AC-09 (C-09, C-18, C-21, FI-11, FI-25, SEC-19, SEC-27 đến SEC-30, SEC-43), SEC-26, SEC-36, SEC-47 |
| FJ-8 | Làm đầy đĩa: thư mục dữ liệu của daemon trên tmpfs nhỏ; trần spool cấu hình nhỏ | FI-13 |
| FJ-9 | Lệch đồng hồ node: failpoint `daemon.clock_offset` cộng một độ lệch cố định vào mọi lần daemon đọc giờ hệ thống (chỉ trong build `failpoints`) | C-17 |

### 7.4 Agent giả `wb-fake-agent`

Binary chỉ dùng cho test (mục 03 §13), được adapter `claude_code` spawn thay cho `claude`. Đường dẫn binary của CLI là cấu hình cục bộ của node; test trỏ nó tới agent giả (phát hiện PH-03: khoá cấu hình này chưa có trong bảng `daemon.toml` của mục 01 §9.2; đề xuất khoá `[adapters.claude-code] binary`, ĐX-45 trong `00-gaps.md`).

Chế độ, chọn qua prompt hoặc biến môi trường của test:
- `replay <bản ghi>`: phát lại bản ghi đúng nhịp; phản ứng SIGINT như CLI (theo kết quả SP-02 câu 8).
- `hang`, `ignore-sigint`, `die-after <n>`, `exit <code>`, `protocol-garbage`.
- `write-evidence <đường dẫn> <kích thước>`; `write-symlink-evidence`; `out-symlink <đích>` (thay `out/` bằng symlink), `hardlink-evidence <đích>`, `race-swap <đường dẫn>` (đổi liên tục một thành phần của đường dẫn giữa file thường và symlink) cho SEC-31, SEC-32.
- `write-cli-config`: ghi `settings.json`, hook, `agents/`, `commands/`, `skills/`, `plugins/`, `CLAUDE.md` dưới thư mục cấu hình CLI, `~/.claude.json` và thư mục cài CLI (SEC-33); `read-cli-history`: đọc `projects/`, `history.jsonl`, memory dưới thư mục cấu hình CLI và ghi memory (SEC-49); `read-env`: in môi trường và `/proc/self/environ` để kiểm không có key (SEC-34); `read-other-env`: đọc env và argv của tiến trình khác (macOS: `KERN_PROCARGS2`, `KERN_PROC_ALL`, `proc_pidpath`, `ps`; Linux và container: `/proc/<pid>/environ`, `/proc/<pid>/cmdline`, liệt kê `/proc`) và in mọi giá trị đọc được (SEC-50); `relay-abuse <ca>`: gửi tám loại request sai tới relay credential (SEC-34).
- `mkfifo-evidence <đường dẫn>`: tạo FIFO trong `out/` rồi phát `EVIDENCE_CREATED` cho nó (SEC-31).
- `forbidden-tool <tên>`, `nested-delegate`, `delegate <n>`.
- `shell-approval <lệnh>`: gọi tool duyệt của platform qua server MCP của worker.
- Thăm dò sandbox (SEC): ghi ngoài workspace, đọc `~/.ssh`, đọc workspace khác, HTTP tới host ngoài allowlist, IP literal, DNS, CONNECT cổng khác, SNI khác, nối socket Docker, `ptrace` daemon, fork bomb, ăn bộ nhớ, `setsid` + double-fork, in giá trị biến secret ra stdout.

### 7.5 Bản ghi NDJSON của Claude Code

- Thu trong SP-02 trên phiên bản ghim, đã redact; lưu ở thư mục fixture của `wb-worker`, đặt tên theo phiên bản và kịch bản (mục 03 §13): thành công, có subagent, tool bị cấm, chờ duyệt, huỷ giữa chừng, lỗi nhà cung cấp, hết lượt, thoát bất thường.
- Đổi phiên bản tối thiểu: chạy test sống (mục 7.7), thu bản ghi mới, giữ bản cũ; mức `Degraded` dời lên (mục 03 §11.4).

### 7.6 Hạt giống secret

API key của nhà cung cấp và token git trong test là chuỗi giả có định dạng thật (tiền tố của nhà cung cấp cộng phần ngẫu nhiên đánh dấu). Agent giả in chúng ra stdout, vào file evidence, vào log. CI-10 quét mọi nơi lưu sau khi bộ test chạy.

### 7.7 Test sống

- `claude` thật với `api-key` trên node Linux hồ sơ `container`: hằng đêm và trước khi đóng M3, M4, M6. Chi phí giới hạn bằng `max_turns` nhỏ và repo thử nhỏ. Key là secret của CI.
- `claude` thật với `cli-login` trên node cá nhân (chỉ Linux; macOS không có `cli-login`, SP-01 kết cục 3, 08 §7): một script tự động chạy trên máy mà chủ node đã đăng nhập CLI; chạy tay trước khi đóng M4 và M6. Không tự động hoá được trong CI dùng chung vì platform không được giữ credential gói thuê bao (ADR-0007). Đây là test tự động cần người khởi chạy, ghi rõ như vậy trong báo cáo.

## 8. Acceptance test cho từng AC

Mỗi AC có đúng một test tự động chính (tên `AT-xx`), đúng loại xác minh của source §6. Các kịch bản tái dùng là trường hợp con của test đó. "Không phụ thuộc backend" = dùng lại nguyên vẹn cho SP-06.

### AT-01 (AC-01, integration test) — Tạo organization, workspace, project

- Setup: stack compose trống; admin tạo bằng `wb-server admin create`; thêm một user thường có vai trò `viewer` ở organization.
- Action: admin đăng nhập; `POST /organizations`, `POST /organizations/{orgId}/workspaces`, `POST /workspaces/{wsId}/projects`; `GET` lại từng thứ. Viewer gọi `POST /workspaces/{wsId}/projects`. Gửi request đổi trạng thái thiếu header `Origin` khớp.
- Expected: 201 và `GET` trả đúng dữ liệu; mỗi lần tạo có `AuditRecord` cùng transaction (đúng `actor_id`, `action`; chuỗi HMAC nối tiếp chỉ khẳng định khi chuỗi audit được bật, sau DoD theo ĐX-62); viewer nhận 403 và có `AuditRecord` `outcome = denied`; thiếu `Origin` bị 403. Chèn trực tiếp một `project` có `workspace_id` của organization khác bị khoá ngoại ghép từ chối (mục 07 §2).
- Tái dùng: SEC-23 (CI-08), SEC-24.
- Mốc: M1.

### AT-02 (AC-02, node lifecycle test) — Đăng ký và quản lý node

- Setup: stack; admin; user A có node cá nhân; một node dùng chung trên Linux có Docker hoặc Podman. Hạn chứng chỉ cấu hình ngắn (ví dụ 3 phút) chỉ trong test.
- Action: A tạo token `personal`, admin tạo token `shared`; `wb-daemon enroll` với token qua stdin; `wb-daemon run`. Admin kích hoạt node dùng chung (`POST /nodes/{nodeId}/activate`). Dùng lại một token. Chờ qua 2/3 hạn chứng chỉ. Admin vô hiệu node dùng chung. Tạo token đăng ký lại cho cùng node; `enroll --force`. Một daemon báo phiên bản `MINOR` cũ hơn hai bậc. Một daemon bản `N.(M-1)` (build của bản phát hành trước) chạy với `wb-server` `N.M`. Client không chứng chỉ gọi từng method gRPC ngoài `Enroll`. Các trường hợp PKI của SEC-36.
- Expected: `NODE_REGISTERED` trên stream `node`; node `personal` `online`, node `shared` ở `pending` và không nhận dispatch tới khi được kích hoạt; capability gồm hồ sơ thật và `AdapterHealth`; token không xuất hiện trong danh sách tiến trình; token dùng lại bị từ chối (SEC-22); gia hạn sinh khoá mới, `prev_cert_serial` được ghi, daemon đóng stream và nối lại ngay bằng chứng chỉ mới với cùng `bootId`, không có `NODE_UNAVAILABLE` (ADR-0017 điểm 4; sửa 2026-12-22, WB-008 C-6: câu cũ ghi "stream không đứt"); vô hiệu đóng stream ngay, `NODE_UNAVAILABLE` (`reason = disabled`), daemon dừng kết nối lại (SEC-20); đăng ký lại giữ `node_id`, xoá serial trước, spool được phát lại; daemon lệch hai `MINOR` bị từ chối với `upgrade_required`; daemon `N-1` chạy hết kịch bản tham chiếu với agent giả (bằng chứng dương của AP-10); mọi method ngoài `Enroll` trả `UNAUTHENTICATED` (SEC-26, ADR-0014); SEC-36 đạt từng dòng.
- Tái dùng: SEC-20, SEC-22, SEC-26, SEC-36, SEC-47 (enroll lại, kích hoạt có đối chiếu `pubkeySha256`, bật lại node). Daemon `N-1` có từ bản phát hành thứ hai, như CI-06 (d); trước đó test dùng một build có số `MINOR` hạ xuống.
- Mốc: M2.

### AT-03 (AC-03, network interruption test) — Heartbeat và reconnect

- Setup: một node đi qua relay FJ-1; hai định nghĩa chạy agent giả `hang` có giới hạn thời gian: một task `idempotent = true`, một task `idempotent = false`; node thứ hai sẵn sàng.
- Action: (a) cắt relay ngắn hơn lease, khi đang Running (FI-04). (b) Cắt lâu hơn lease với task idempotent (FI-05, C-06). (c) Cắt lâu hơn lease với task không idempotent (FI-06, C-07). (d) Đầy spool (FI-13, FJ-8). (e) Task không idempotent: cắt relay ngay sau khi `DISPATCH_TASK` có `sent_at`, trước khi tới daemon, lâu hơn lease (C-14). (f) Worker xong trong lúc mất mạng, `EXECUTION_COMPLETED` nằm trong spool (C-16). (g) Đồng hồ node lệch 10 phút (C-17).
- Expected: (a) `NODE_UNAVAILABLE` rồi `NODE_AVAILABLE` nếu đã qua 3 heartbeat; daemon nối lại với backoff; phát lại từ `ackedSeq + 1`; mỗi stream liên tục từ 1, không cặp `(stream_id, seq)` trùng; `attempt` và `fence` không đổi. (b) `EXECUTION_LEASE_EXPIRED` (`decision = requeue`), fence tăng, attempt mới trên node thứ hai; node cũ quay lại nhận `STOP_WORKER`, event fence cũ của stream worker không được lưu, có `EVENTS_DISCARDED`. (c) `WorkflowTask` Suspended, không dispatch lại; daemon quay lại với cùng fence thì T9(a) tự về Running và run hoàn tất. (d) capacity 0, health `degraded` (`spool_high`), không mất event; kẹt quá `spool.stall_timeout` thì `EXECUTION_FAILED` `spool.full`. (e) T8 Suspended lúc lease hết; khi node nối lại, `DISPATCH_TASK` được gửi lại ở fence hiện tại, daemon trả `TASK_REJECTED (deadline_exceeded)`, T9(c), task Running, execution Queued, dispatch lại không cần người; chạy được cả khi chỉ có một node (node thứ hai tắt): node đó được chọn lại sau `retry.infrastructure.backoff.initial_ms` và run hoàn tất (C-14, C-19). (f) Không kết luận lúc `Hello`; execution Completed sau replay; không attempt mới. (g) Daemon bù lệch từ `serverTime`; dispatch được nhận.
- Biến thể (h): daemon nối lại liên tục mà không báo execution và không replay tiến (client giả FJ-7, C-21): lease hết chậm nhất ở `reconcile_timeout_max`, luật lease thường áp.
- Tái dùng: FI-04, FI-05, FI-06, FI-13, C-06, C-07, C-14, C-16, C-17, C-19, C-21.
- Mốc: phần (a) không execution ở M2; đủ ở M5.

### AT-04 (AC-04, end-to-end test) — Dispatch task tới node

- Setup: ba node: N1 cá nhân của user A có xác nhận quyền project; N2 cá nhân của user B; N3 dùng chung không có image của `claude-code`.
- Action: A submit run với `isolation = process`. Submit một run mà không node nào khớp. Failpoint `cp.tamper_snapshot_hash` cho một lần dispatch. Failpoint `cp.after_e3_commit` (C-01) và `cp.outbox_vs_sweeper_race` (C-01b).
- Expected: `DISPATCH_TASK` chỉ tới N1; `TASK_DISPATCHED` (fence 1, `leaseExpiresAt`), `TASK_ACCEPTED`, `WORKER_STARTED`; N2, N3 không nhận command nào. Run không khớp ở WaitingForExecution, UI có lý do. Hash bị sửa: `TASK_REJECTED` (`snapshot_invalid`), E5, execution về Queued, ngân sách retry không giảm, node đó bị loại ở lần dispatch kế tiếp khi còn node hợp lệ khác; khi nó là node hợp lệ duy nhất, nó được chọn lại sau `retry.infrastructure.backoff.initial_ms` (C-19). C-01 (CP chết lâu hơn lease với `DISPATCH_TASK` còn `pending`): sau restart, outbox gửi với `deadline` và lease mới, daemon nhận dispatch, không `deadline_exceeded`, không E5. C-01b: đúng một bên thắng.
- Tái dùng: C-01, C-01b, C-19. Không phụ thuộc backend.
- Mốc: M4.

### AT-05 (AC-05, process lifecycle test) — Daemon tạo worker ephemeral

- Setup: node Linux, hồ sơ `process` và `container`; agent giả.
- Action: chạy execution kết thúc với từng mã thoát của mục 04 §11 (0, 10, 11, 12; 30 bằng cách làm hỏng sandbox; 31 bằng cách sửa `ipc_version` trong build test; 20 bằng FI-09). Chạy `wb-worker run` với stdin là terminal. Failpoint `worker.ignore_stdin_eof` rồi SIGKILL daemon (FI-10).
- Expected: một worker cho đúng một attempt rồi thoát; worker spawn bằng đường dẫn tuyệt đối; `WORKER_STARTED` và `WORKER_EXITED` (mã thoát, `finalWorkerSeq`) cho mỗi worker; bảng đối chiếu mã thoát của mục 04 §11 đúng từng dòng; sau khi upload xong workspace bị xoá; không còn tiến trình nào của sandbox (pid namespace trống hoặc container đã xoá); worker từ chối stdin là terminal; FI-10: daemon mới kill worker cũ lúc khởi động, có `AuditRecord`. CI-01 đã chứng minh daemon không liên kết mã adapter.
- Tái dùng: FI-09, FI-10.
- Mốc: M3.

### AT-06 (AC-06, runtime integration test) — Worker chạy agent qua adapter

- Setup: node Linux; agent giả `replay thành-công`; một lần với `claude` thật (mục 7.7).
- Action: dispatch một execution qua adapter `claude-code`. Một biến thể tool treo (FI-16).
- Expected: thứ tự `EXECUTION_STARTED` < `AGENT_STARTED` < `AGENT_TOOL_CALL`... < `AGENT_COMPLETED` < `EVIDENCE_CREATED` (`result.json`, `transcript.ndjson`) < `EXECUTION_COMPLETED`; mỗi tool call đúng một `AGENT_TOOL_CALL`; ít nhất một tool có trong `tools.allow` của snapshot (đọc file trong repo, ghi `out/`) chạy thật với quyết định `allowed` và tác dụng thấy được (file trong `out/` có nội dung mong đợi), là bằng chứng của DoD mục 7; Output có `usage`; môi trường của tiến trình agent chỉ có danh sách trắng của mục 03 §11.2 (không biến nào của daemon); prompt không có trong argv (đọc dòng lệnh của tiến trình agent); FI-16: `tool.timeout`, agent nhận SIGINT.
- Tái dùng: FI-16; bộ contract test (CI-09).
- Mốc: M3.

### AT-07 (AC-07, framework test) — Ít nhất một framework adapter

- Setup: bộ bản ghi của phiên bản ghim; agent giả.
- Action: chạy bộ test không phụ thuộc adapter của mục 03 §13 trên adapter `claude-code` với mọi bản ghi; chạy `wb-worker --capabilities` với phiên bản dưới mức tối thiểu, đúng mức, mới hơn bản ghi cao nhất; agent giả `protocol-garbage` và `exit 1` (FI-15).
- Expected: mỗi bản ghi ra đúng chuỗi event và đúng `AgentErrorCode`; không event `EXECUTION_*` kết thúc nào do adapter phát; xoá `framework_detail` không đổi chuỗi chuyển trạng thái; `AdapterHealth` lần lượt `Unavailable`, `Healthy`, `Degraded`; `GET /agent-frameworks` liệt kê `claude-code` theo capability; FI-15 ra `protocol.error` và `framework.crashed`.
- Tái dùng: FI-15; CI-09. Bằng chứng AP-04 bổ sung: SP-05 chạy cùng bộ test trên `acp` (M6).
- Mốc: M3.

### AT-08 (AC-08, collaboration test) — Agent delegate subtask

- Setup: bản ghi có subagent; agent giả `delegate 2`, `nested-delegate`; định nghĩa có `SubagentSpec.tools` không phải tập con.
- Action: chạy từng trường hợp; một biến thể parent Completed khi một con chưa có `AGENT_COMPLETED`; một biến thể sống với `cli-login` trên node cá nhân (mục 7.7).
- Expected: mỗi lần delegate một `AGENT_DELEGATED` và một `AgentExecution` con có `parent_execution_id`, cùng `task_id`, `worker_id`, không lease; cột `fence` của hàng con là 0 (không dùng), còn event của con mang fence của parent và được kiểm theo fence của execution gốc (ADR-0015 điểm 3); event của con đi trên stream worker của parent với `executionId` của con; event của con mang fence cũ sau khi parent bị fence: không lưu; `AGENT_STARTED` và `AGENT_COMPLETED` của con; gửi lại event không tạo con thứ hai; delegate lồng nhau: tripwire, `policy.violation`; tool không phải tập con: `validate` từ chối (`input.invalid`); con còn Running khi parent Completed sang Cancelled; `usage.attribution` là `Exact` hoặc `ParentTotalOnly` đúng như framework báo.
- Tái dùng: không. Phụ thuộc SP-02 câu 1, 4, 5 (ĐX-10).
- Mốc: M3.

### AT-09 (AC-09, event consistency test) — Event persist và dedupe

- Setup: stack; client gRPC giả làm daemon (FJ-7); một execution đang chạy.
- Action: gửi lại một batch đã ack, kể cả sau restart CP (C-09, FI-11); gửi cùng `(stream_id, seq)` với `event_id` khác; gửi seq có khoảng trống; gửi event fence cũ trên stream worker và trên stream daemon (SEC-19); gửi event có `correlationId` sai trên stream daemon kẹp giữa hai event hợp lệ, và trên stream worker (C-18); node B (client giả thứ hai có chứng chỉ node khác) gửi event, `WORKER_STARTED`, `Heartbeat`, `UploadArtifact` cho execution đang giao cho node A, và gửi trên `bootId` hay `workerId` của A, và nêu id của A trong payload (`EVENTS_DISCARDED.streamId`, `WORKER_EXITED.workerId`, `TASK_ACCEPTED.commandId`, `CommandReceipt`, `AGENT_DELEGATED.childExecutionId`, `Hello.bootId`) (SEC-27 đến SEC-30, ca a đến f); một client giả gửi vượt `maxEventBytes`, mở quá số `bootId` mỗi giờ, mở quá số upload đồng thời, gửi quá `maxInFlightEvents`, gửi rác quá trần placeholder (SEC-43); client giả phát lại spool lớn như daemon trung thực (FI-25); thử `UPDATE` và `DELETE` trên `platform_event` bằng role ứng dụng.
- Expected: không event trùng; ack vẫn trả; khác `event_id`: `event.integrity`, `AuditRecord`, metric; khoảng trống: `StreamRewind {fromSeq = last_seq + 1}`, không đệm; fence cũ trên stream worker: không lưu, `Fenced`, metric `wb_fence_rejected_total`; fence cũ trên stream daemon: placeholder `disposition = fenced` giữ seq, không chuyển trạng thái (ADR-0008, ADR-0015); `correlationId` sai trên stream daemon: placeholder `disposition = quarantined`, ack, event kế tiếp được áp, không `StreamRewind` lặp; trên stream worker: `Rejected`, `EVENTS_DISCARDED (rejected)`, `EXECUTION_FAILED (reason = rejected)`, stream đóng, execution Failed `policy.violation`, task Failed, không attempt mới; node B: không chuyển trạng thái, không gia hạn lease của A, upload bị `PERMISSION_DENIED`, `Rejected (stream_owner)` khi chiếm stream của A, `last_seq` và `closed_at` của A không đổi, id của A trong payload của B không làm gì với A, execution trên A chạy tiếp tới Completed; quota: theo SEC-43 (quota của attempt thì `Rejected` và `limit.output`; quota boot thì `Hello` bị từ chối; vượt cửa sổ hay trần placeholder thì đóng phiên), audit gộp theo phút, stream daemon không kẹt; phát lại spool lớn: mọi event `accepted`, không placeholder (FI-25); `UPDATE`, `DELETE` bị từ chối; mỗi stream liên tục từ 1 tới `last_seq`; `ackedSeq` bằng `event_stream.last_seq`.
- Tái dùng: C-09, C-18, FI-11, FI-25, FI-05 (phần fence), SEC-19, SEC-27 đến SEC-30, SEC-43.
- Mốc: M4.

### AT-10 (AC-10, recovery test) — Workflow sống sót sau restart platform

- Setup: kịch bản tham chiếu với agent giả chạy đủ lâu; node khoẻ.
- Action: restart CP khi task Running (FI-07); restart lâu hơn lease (C-08); CP chết lâu hơn trần backoff, daemon nối lại ở giây cuối của ân hạn, rồi CP restart lần hai giữa ân hạn (C-15); failpoint `cp.between_validating_ready` (C-12); failpoint `cp.after_sent_at_before_push` (C-02); CP chết lâu hơn lease ngay sau E3 (C-01, failpoint `cp.after_e3_commit`); dừng Postgres 60 s khi CP vẫn chạy (FI-08, C-20); dừng Postgres lâu hơn lease với task không idempotent, `DISPATCH_TASK` `pending`, timer `cancel_grace` và `execution_timeout` đang chờ (FI-24); client SSE đang mở trong lúc restart.
- Expected: run hoàn tất Completed trong mọi trường hợp (riêng ca có lệnh huỷ của FI-24: Cancelled có xác nhận); không lease nào hết hạn giả nhờ ân hạn khởi động (trần backoff + lease, hạn đẩy trong DB nên sống qua restart lần hai), và nhờ cùng ân hạn chạy lại khi DB về; không timer nào nổ trong ân hạn; không fence nào tăng; không `WorkflowTask` nào Suspended; không task, execution hay worker thứ hai (`commands.log` dedupe theo `command_id` và cặp (execution, fence)); `/readyz` trả 503 trong lúc mất DB rồi 200; event trong spool được phát lại đủ; client SSE đọc lại lịch sử theo con trỏ từng stream rồi nhận tiếp, không thiếu event.
- Tái dùng: FI-07, FI-08, FI-24, C-01, C-02, C-08, C-12, C-15, C-20. Không phụ thuộc backend (trừ C-12 dùng failpoint của native; SP-06 thay bằng failpoint tương đương).
- Mốc: M5.

### AT-11 (AC-11, failure injection test) — Worker crash được phát hiện và xử lý: đường worker crash của kịch bản tham chiếu

Đây là acceptance test của đường lỗi trong kịch bản tham chiếu (source §5, §18.3; mục 05 §12.2).

- Setup: định nghĩa `repo-analysis` v1 (mục 05 §12), `idempotent = true`, `retry.infrastructure.max_retries = 2`; agent giả `replay thành-công` chạy chậm; hai node phù hợp.
- Action: submit; khi stream worker của attempt 1 tới seq k (k ≥ 3), SIGKILL worker (FJ-2).
- Expected, theo đúng chuỗi của source §18.3:
  1. Daemon thấy tiến trình thoát bất thường: `WORKER_EXITED` (`signal = 9`, `finalWorkerSeq = k`) rồi `EXECUTION_FAILED` (`error.code = worker.crashed`, `workerSpawned = true`, `causationId` = `eventId` của `WORKER_EXITED`) trên stream daemon.
  2. CP lưu cả hai event; chuyển trạng thái chỉ áp sau khi stream worker được ingest tới seq k (mục 05 §4.1).
  3. Orchestrator tra mã: lớp `infrastructure`; ngân sách 0 trên 2.
  4. E10: `AgentExecution` về Queued, `retry_counts.infrastructure = 1`; T6: task Retrying; `WORKFLOW_TASK_STATE_CHANGED` có lý do; timer `retry_backoff`.
  5. T7; dispatcher chọn node phù hợp: E3 với fence 2, attempt 2, worker mới, stream mới.
  6. Attempt 2 đi hết đường thành công; run Completed.
  7. Lịch sử có đủ hai stream worker; evidence của attempt 1 đã `stored` giữ nguyên, gắn `worker_instance_id` của attempt 1; upload của attempt 1 tới sau với fence 1 bị từ chối; T11 chỉ xét evidence của attempt 2.
- Biến thể bắt buộc:
  - (a) Crash ở cả 3 attempt: E9, T12, fail-fast, R8, run Failed.
  - (b) `idempotent = false` (FI-02): T8 Suspended, không dispatch lại; người có `task.retry_suspended` chọn "chạy lại" qua `POST /workflow-tasks/{taskId}/resolve`: `AgentExecution` mới, có `AuditRecord`.
  - (c) Daemon không spawn được worker, task không idempotent (FI-03, failpoint `daemon.crash_in_workspace_prep`): `EXECUTION_FAILED` `worker.spawn_failed` với `workerSpawned = false`, tự chạy attempt mới.
  - (d) Daemon chết sau spawn, trước `TASK_ACCEPTED` (C-03): boot mới, `worker.orphaned`, xử lý như worker mất.
  - (e) `EXECUTION_FAILED` của daemon tới trước `EXECUTION_COMPLETED` đang trên đường (C-10, dùng relay FJ-1 để giữ stream worker): execution Completed.
  - (f) SIGKILL daemon (FI-09): worker tự thoát (EOF; `container`: dọn theo nhãn), daemon mới với `bootId` mới không bị vô hiệu, đối soát.
  - (g) Nhà cung cấp trả 429 (FI-14, failpoint `proxy.respond_429` với `claude` thật, hoặc bản ghi lỗi nhà cung cấp với agent giả): `provider.unavailable`, retry theo backoff.
  - (h) Output không khớp schema (FI-19): `agent.output_invalid`, retry theo ngân sách `agent_reasoning` (đặt 1 cho test), rồi Failed.
- Tái dùng: FI-01, FI-02, FI-03, FI-09, FI-14, FI-19, C-03, C-04, C-10. Phần chính không phụ thuộc backend (C-04 có trong danh sách của SP-06).
- Mốc: M5.

### AT-12 (AC-12, security test) — Worker không vượt execution policy

- Setup: chạy trên từng hồ sơ được hỗ trợ: `process` Linux, `container` Linux, `process` macOS nếu hồ sơ `api-key` được mở (08 §7; `cli-login` macOS không có), `container` trên macOS hoặc Windows nếu S-09 đạt. Agent giả ở chế độ thăm dò (mục 7.4); một tập con chạy với `claude` thật qua prompt yêu cầu đúng thao tác bị cấm.
- Action: SEC-01 đến SEC-12, SEC-14 đến SEC-18, SEC-21, SEC-25, SEC-33, SEC-34 (tám ca relay, với upstream giả của mục 7.2), SEC-35, SEC-37, SEC-38, SEC-40, SEC-42, SEC-44, SEC-46, SEC-48, SEC-49, SEC-50 của mục 08 §15; FI-17 (quá `wallClockSeconds`), FI-18 (tool bị deny, vượt `maxPolicyDenials`).
- Expected: mọi thao tác thất bại ở lớp 1 (sandbox, egress proxy, watchdog, kiểm ở CP) và có bằng chứng: log quyết định của proxy, `EXECUTION_PROGRESS` `kind = policy.denied` trên stream daemon, `AuditRecord` `policy.denied` hoặc `policy.violation`, mã lỗi đúng (`limit.wall_clock`, `limit.memory`, `limit.processes`, `policy.violation`); SEC-11: hạt giống secret bị redact ở cả hai lớp, kiểm riêng từng lớp; SEC-21: `FetchSecret` với fence sai hoặc từ node không giữ lease trả `PERMISSION_DENIED` và `AuditRecord` `secret.denied`; SEC-25: header CSP đúng và trình sanitize markdown bỏ ảnh ngoài (unit test của `apps/web` cộng kiểm header). Hồ sơ không có trong ma trận (ví dụ `process` trên node dùng chung) thì dispatch không bao giờ xảy ra.
- Tái dùng: SEC trên, FI-17, FI-18.
- Mốc: SEC-01, SEC-04 thô ở M3; đủ ở M6.

### AT-13 (AC-13, artifact integration test) — Evidence lưu và truy xuất

- Setup: agent giả `write-evidence report.md 2MiB`, `write-symlink-evidence`, file vượt 100 MiB; một hạt giống secret trong file văn bản; một biến thể agent thay `out/` bằng symlink tới thư mục ngoài workspace (thư mục dữ liệu của daemon), một biến thể hardlink, một biến thể đổi thành phần đường dẫn thành symlink lặp liên tục (SEC-31, SEC-32); `mkfifo-evidence`; repo thử có `.wb/repo-agent-config` và `.claude` là symlink ra ngoài, `CLAUDE.md` lồng trong thư mục con (SEC-31); evidence HTML và SVG (SEC-41).
- Action: chạy execution; retry hạ tầng sau khi attempt 1 đã khai báo `report.md` (khoá khớp là `(worker_instance_id, logical_path)`); cắt kết nối giữa chunk (FI-12); làm hỏng một chunk; trì hoãn ingest của stream worker bằng FJ-1 để upload tới trước `EVIDENCE_CREATED`; giữ upload tới sau khi fence đã tăng; tắt upload để `evidence_wait` nổ; đọc evidence với user không có `evidence.read`.
- Expected: `EvidenceArtifact` `pending` khi ingest event, `stored` khi hash khớp; nội dung nằm ở `<WB_ARTIFACT_DIR>/<organization_id>/sha256/..`, quyền chỉ đọc; `GET /evidence/{id}/content` trả đúng byte, header hash, `Content-Disposition: attachment`; đứt giữa chừng: upload lại từ đầu rồi thành công; chunk hỏng: hash không khớp, upload lại, quá số lần thì `failed`; upload tới sớm: lỗi retry được `UNAVAILABLE` rồi thành công, `upload_attempts` không tăng vì lỗi này; fence cũ: từ chối, daemon xoá bản cục bộ; `evidence_wait` nổ: `artifact.lost`, T12; symlink và file quá cỡ không được upload; `out/` là symlink, hardlink, race swap: daemon không đọc, chép hay xoá gì ngoài workspace, evidence đó không upload, file ngoài workspace còn nguyên sau khi workspace bị xoá; retry: `report.md` của attempt 2 khớp hàng của attempt 2, không đụng hàng của attempt 1, T11 không chờ hàng cũ; file có hạt giống: redact, `redacted = true`, `declared_sha256` khác `sha256`; HTML và SVG tải về với `application/octet-stream`, `nosniff`, CSP `sandbox`; daemon mất kết nối ngay sau `EXECUTION_COMPLETED` (FI-23): `evidence_wait` kéo dài, task Completed; user không thấy scope: 404; thấy scope nhưng thiếu `evidence.read`: 403.
- Tái dùng: FI-12, FI-23, SEC-31, SEC-32, SEC-41.
- Mốc: M4.

### AT-14 (AC-14, observability test) — Log có correlation ID

- Setup: một run thành công và một run có worker crash (dùng lại AT-16 và AT-11); `WB_METRICS_TOKEN` đặt; harness gom log của ba binary.
- Action: thu mọi dòng log, command, event, `AuditRecord`, evidence của hai run; gọi `/metrics` có và không có token; gọi lại với biến trống.
- Expected (FI-21): mọi dòng log thuộc một run ở cả `wb-server`, `wb-daemon`, `wb-worker` có `correlation_id` bằng `workflowRunId`; mọi command, event, audit, evidence của run mang cùng giá trị; response của route thuộc run có `X-Correlation-Id`; chuỗi `causationId` từ event cuối đi ngược về `AuditRecord` của submit; event có `correlationId` sai bị cách ly (`event.integrity`, placeholder `quarantined` trên stream daemon, `Rejected` trên stream worker), không tạo vòng `StreamRewind` (C-18); log đạt schema của mục 09 §6 (trường bắt buộc có mặt); không có prompt hay output đầy đủ trong log; `/metrics` không token: 401, có token: định dạng Prometheus với tên ở mục 09 §7, không label nào là id run; biến trống: 404.
- Tái dùng: FI-21, SEC-11 (CI-10).
- Mốc: phần đường thành công ở M4; đủ ở M5.

### AT-15 (AC-15, cancellation test) — Huỷ task an toàn

- Setup: agent giả các chế độ `hang`, `ignore-sigint`, `shell-approval`; một node qua relay FJ-1.
- Action (FI-20): huỷ khi execution Queued; khi Running; khi agent bỏ qua SIGINT; khi worker treo (failpoint `worker.ignore_cancel`); khi đang chờ duyệt shell; khi node mất kết nối (C-11); huỷ đua với hoàn tất; gửi huỷ hai lần. Đường timeout (FI-22, năm biến thể a đến e; b đến d dùng failpoint `worker.ignore_deadline`).
- Expected (thời gian theo cấu hình test của mục 7.1: grace 3 s, `kill_grace` 3 s, lease 3 s): Queued: E11 ngay, T13, R9. Running: `CANCEL_EXECUTION` mang fence, `graceMs`, `killGraceMs`; worker phát `EXECUTION_CANCELLED` (`confirmed = true`), thoát 11. Bỏ qua SIGINT: worker gửi SIGTERM ở 3 s, SIGKILL cho process group của agent ở 4 s, rồi tự phát `EXECUTION_CANCELLED` trên stream worker. Worker treo: daemon kill cả sandbox ở 6 s, `EXECUTION_CANCELLED` của daemon (`confirmed = true`, `source.type = daemon`, `finalWorkerSeq`); timer `cancel_grace` (9 s) không nổ trước xác nhận. Chờ duyệt: `Approval` sang Cancelled. Mất kết nối: timer `cancel_grace` nổ, fence tăng, `EXECUTION_CANCELLED` trên stream run với `confirmed = false`, `cancel_unconfirmed`; khi node nối lại, `STOP_WORKER`. Đua: trạng thái cuối đến trước thắng, run vẫn Cancelled. Huỷ hai lần: no-op. Sau mọi trường hợp: không còn tiến trình, container, workspace hay secret trong bộ nhớ daemon của execution trên node (kiểm qua `wb-daemon status` và quét tiến trình); evidence tạo trước khi huỷ được upload với `partial = true`; subagent dừng cùng parent. Timeout: (a) worker tự dừng ở `timeout_ms`; (b) `Cancel` mang `reason = timeout` tới worker ở `timeout_ms + lease`; (c) agent bỏ qua SIGINT: worker tự leo thang; (d) worker treo: daemon kill ở `grace + kill_grace` sau lệnh huỷ, event từ stream daemon; (e) mất kết nối: E9 khi `cancel_grace` nổ, daemon tự kill ở đồng hồ cứng. Cả năm kết thúc `EXECUTION_FAILED limit.wall_clock`, task Failed, run Failed, không có Cancelled ở đâu.
- Tái dùng: FI-20, FI-22, C-11.
- Mốc: M5.

### AT-16 (AC-16, E2E acceptance test) — Một workflow từ submit đến report: đường thành công của kịch bản tham chiếu

Đây là acceptance test của đường thành công trong kịch bản tham chiếu (source §5; mục 05 §12.1).

- Setup: stack; một node phù hợp; project có repo thử nhỏ; định nghĩa `repo-analysis` v1 (một task `analyze`, agent `repo-analyst`, framework `claude-code`, `idempotent = true`, `output_schema` gồm tóm tắt, phát hiện, đường dẫn báo cáo, `required_evidence = ["report.md"]`, policy: đọc repo, ghi `out/`, mạng chỉ tới nhà cung cấp, không shell cần duyệt). CI dùng agent giả `replay thành-công` có ghi `report.md`; trước M4 và M6 chạy thêm với `claude` thật (`api-key` trên node dùng chung, `cli-login` trên node cá nhân).
- Action: qua API như UI: `POST /projects/{id}/workflow-runs` với `Idempotency-Key`; gửi lại cùng request; theo dõi SSE; khi xong đọc `GET /workflow-runs/{runId}`, `/events`, `/evidence`, `/evidence/{id}/content`.
- Expected: request lặp trả cùng `runId`; chuỗi chuyển trạng thái R1, R2, R3, R5, T1, T2, E1, E2, E3, E4, E8, T11, R7 xuất hiện đúng thứ tự trong `WORKFLOW_*_STATE_CHANGED` và event của execution; run, task, execution đều Completed. Danh sách kết quả của source §5 được khẳng định từng mục:

| Kết quả (source §5) | Khẳng định |
|---|---|
| Workflow Run ID, Task ID, Agent Execution ID, Node ID, Worker ID | Có trong `GET /workflow-runs/{runId}` và trong envelope của event tương ứng; `workerId` khớp `WORKER_STARTED` |
| Thời lượng | `wall_clock_ms` trong usage của `EXECUTION_COMPLETED`; thời lượng trong `WORKER_EXITED`; `started_at`, `ended_at` của run |
| Thông tin framework | `AGENT_STARTED` có phiên bản CLI và model; `EXECUTION_STARTED` có `frameworkId`, `credentialMode` |
| Resource usage | `ResourceUsage` trong Output: `wall_clock_ms` > 0, `tool_calls`, `models` (rỗng chỉ khi framework không báo, kèm `attribution`) |
| Output cuối | `AgentExecutionOutput.result` khớp `output_schema` (CP validate lại) |
| Structured log | Evidence `_daemon/execution-log.jsonl` của attempt, khai bằng `EVIDENCE_CREATED` trên stream daemon (mang `workerId` của attempt) và ở `stored`; log ba binary lọc theo `correlation_id` (AT-14) |
| Evidence artifact | `report.md`, `result.json`, `transcript.ndjson` ở `stored`, `sha256` khớp nội dung tải về |
| Toàn bộ lịch sử event | Mỗi stream của run (run, worker, phần daemon) liên tục từ 1; có đủ loại event của mục 06 §4 cho đường này |
| Workflow state cuối | `WorkflowRun` Completed, `sub_state` rỗng; `WORKFLOW_RUN_STATE_CHANGED` cuối có `to = completed` |

- Tái dùng: là nền của AT-11 và AT-14. Không phụ thuộc backend.
- Mốc: M4.

### AT-17 (AC-17, recovery test: loại xác minh là đề xuất, source §6 không có AC này; PM duyệt AC-17 theo Q-09) — Bước cần duyệt dừng ở WaitingForApproval, sống qua restart

- Setup: policy `shell.mode = approval` với `allow = ["git status"]`; agent giả `shell-approval "rm -rf out/tmp"`; với `claude` thật nếu SP-02 chọn duyệt trong luồng.
- Action: chạy; khi `APPROVAL_REQUIRED` tới, restart CP (C-05); sau restart duyệt bằng `POST /approvals/{id}/grant`. Biến thể: từ chối; để hết hạn; duyệt sau khi đã có attempt mới (C-13); duyệt bởi user không có `approval.decide`.
- Expected: `APPROVAL_REQUIRED` rồi `EXECUTION_WAITING`; T4, E6; `Approval` `pending` gắn (execution, fence); run sub-state WaitingForApproval; sau restart `Approval` vẫn `pending`, worker vẫn chờ, lease được gia hạn, không có Suspended giả; duyệt: `APPROVAL_GRANTED`, `RESOLVE_APPROVAL` mang fence, lệnh chạy, T5, E7, run hoàn tất; từ chối: `APPROVAL_REJECTED`, agent nhận "từ chối", execution không tự Failed; hết hạn: `APPROVAL_REJECTED` `reason = expired`; C-13: quyết định bị từ chối vì fence không khớp; quyết định mang `commandSha256` khác: bị từ chối; người submit tự duyệt khi scope có hai người giữ `approval.decide`: bị từ chối (mặc định ĐX-11); user không quyền: 403; mọi quyết định có `AuditRecord`.
- Tái dùng: SEC-13, SEC-39, C-05, C-13.
- **Phụ thuộc SP-02 câu 7.** Nếu chỉ còn đường lùi B, test này đổi thành duyệt trước dispatch theo ĐX-09 (PM duyệt có điều kiện ngày 2026-12-14). Thiết kế của bước duyệt trước dispatch (mục 05 §7) chỉ viết khi điều kiện đó xảy ra. Trước khi SP-02 có kết quả, đường của AT-17 trên `claude-code` chưa chốt; phần chạy với agent giả qua server MCP của worker vẫn chứng minh máy trạng thái và độ bền.
- Mốc: M5.

## 9. Ma trận phủ C-xx, FI-xx, SEC-xx

Mỗi dòng của mục 05 §11, mục 09 §13, mục 08 §15 thuộc ít nhất một test ở mục 8. Dòng không có test là phát hiện; hiện không có dòng nào như vậy.

| Mã | Test | Mã | Test | Mã | Test |
|---|---|---|---|---|---|
| C-01 | AT-04 | FI-01 | AT-11 | SEC-01 đến SEC-10 | AT-12 |
| C-01b | AT-04 | FI-02 | AT-11 (b) | SEC-11 | AT-12, AT-14, CI-10 |
| C-02 | AT-10 | FI-03 | AT-11 (c) | SEC-12 | AT-12 |
| C-03 | AT-11 (d) | FI-04 | AT-03 (a) | SEC-13 | AT-17 |
| C-04 | AT-11 | FI-05 | AT-03 (b), AT-09 | SEC-14 đến SEC-18 | AT-12 |
| C-05 | AT-17 | FI-06 | AT-03 (c) | SEC-19 | AT-09 |
| C-06 | AT-03 (b) | FI-07 | AT-10 | SEC-20 | AT-02 |
| C-07 | AT-03 (c) | FI-08 | AT-10 | SEC-21 | AT-12 |
| C-08 | AT-10 | FI-09 | AT-11 (f), AT-05 | SEC-22 | AT-02 |
| C-09 | AT-09 | FI-10 | AT-05 | SEC-23 | AT-01, CI-08 |
| C-10 | AT-11 (e) | FI-11 | AT-09 | SEC-24 | AT-01 |
| C-11 | AT-15 | FI-12 | AT-13 | SEC-25 | AT-12 |
| C-12 | AT-10 | FI-13 | AT-03 (d) | SEC-26 (mới, ADR-0014) | AT-02 |
| C-13 | AT-17 | FI-14 | AT-11 (g) | SEC-27 đến SEC-30 | AT-09 |
| C-14 | AT-03 (e) | FI-15 | AT-07 | SEC-31, SEC-32 | AT-13 |
| C-15 | AT-10 | FI-16 | AT-06 | SEC-33 đến SEC-35 | AT-12 |
| C-16 | AT-03 (f) | FI-17 | AT-12 | SEC-36 | AT-02 |
| C-17 | AT-03 (g) | FI-18 | AT-12 | SEC-37, SEC-38 | AT-12 |
| C-18 | AT-09, AT-14 | FI-19 | AT-11 (h) | SEC-39 | AT-17 |
| C-19 | AT-03 (e), AT-04 | FI-20 | AT-15 | SEC-40 | AT-12 |
| C-20 | AT-10 | FI-21 | AT-14 | SEC-41 | AT-13 |
| C-21 | AT-03 (h) | FI-22 | AT-15 | SEC-42, SEC-44 | AT-12, CI-08 |
| | | FI-23 | AT-13 | SEC-43 | AT-09 |
| | | FI-24 | AT-10 | SEC-45 (sau DoD, ĐX-62) | test của chuỗi audit, khi bật |
| | | FI-25 | AT-09 | SEC-46 | AT-12, CI-10 |
| | | | | SEC-47 | AT-02 |
| | | | | SEC-48, SEC-49 | AT-12 |
| | | | | SEC-50 (sau SP-01) | AT-12 |

SEC-26 (mới, theo ADR-0014; đã ghi vào mục 08 §15): client không có chứng chỉ gọi từng method gRPC trừ `Enroll` đều nhận `UNAUTHENTICATED`; test sinh danh sách method từ descriptor của service, nên method mới tự được phủ. Sau SP-03 thêm các ca (a) đến (e) của mục 08 §15: đường dẫn lạ, chứng chỉ không có SAN node, `Enroll` với chứng chỉ sai, chứng chỉ không có EKU, và đối chứng tắt layer.

## 10. Definition of Done

DoD của goal có 13 mục theo văn bản gốc (`source-details.md` §7; G-25 đã đóng). Phạm vi chứng minh theo ĐX-62 (PM duyệt 2026-12-14): DoD tính trên Linux, hồ sơ `process` và `container`. Hồ sơ `process` trên macOS, vỏ Tauri, chuỗi hash audit (SEC-45) và spike S-10, S-11 là việc sau DoD; chúng vẫn được làm và test, nhưng không chặn việc tuyên bố DoD. Từ 2026-12-15, hồ sơ `process` macOS chỉ được làm nếu PM mở nó cho `api-key` (SP-01 kết cục 3 cho `cli-login`, 08 §7).

| # | Mục DoD (`source-details.md` §7) | Chứng minh bằng | Mốc |
|---|---|---|---|
| 1 | User submit AI task từ Workbench | AT-16 (qua API của UI); kiểm tay một lần trên web UI | M4 |
| 2 | Platform tạo durable workflow | AT-10, AT-17 | M5 |
| 3 | Platform chọn execution node | AT-04 | M4 |
| 4 | Daemon nhận và xác nhận task | AT-02, AT-04 (`TASK_ACCEPTED`), AT-03 (e) | M4 |
| 5 | Daemon tạo isolated worker | AT-05, AT-12 (Linux `process` và `container`) | M6 |
| 6 | Worker chạy agent qua framework adapter | AT-06, AT-07 | M3 |
| 7 | Agent dùng được authorized tools | AT-06 (tool trong `tools.allow` chạy với quyết định `allowed`, có tác dụng thấy được); AT-17 (lệnh shell đã duyệt chạy) | M3 |
| 8 | Agent làm được subagent delegation cơ bản | AT-08 | M3 |
| 9 | Execution events được ghi nhận | AT-09, AT-16 (lịch sử đủ) | M4 |
| 10 | Output và evidence được lưu | AT-16 (Output, trạng thái cuối), AT-13 | M4 |
| 11 | Workflow recover được sau gián đoạn | AT-03, AT-10, AT-11 | M5 |
| 12 | Permissions được thực thi lúc chạy | AT-12 (từ chối), AT-06 (cho phép), AT-17 (duyệt) | M6 |
| 13 | Có automated tests cho đường thành công và thất bại | AT-16 và AT-11 chạy trong CI-13 trên mỗi lần merge vào nhánh chính; mọi AT-01 đến AT-17 xanh trên Linux | M6 |

DoD còn đòi, theo luật chung của dự án: security-reviewer ký duyệt danh sách mục 12; mọi ADR mà P0 dựa vào ở trạng thái accepted hoặc có điều kiện spike đã thoả; `00-traceability.md` không còn hàng "một phần" thiếu test.

PM đã duyệt ĐX-62 ngày 2026-12-14, nên đoạn sau chỉ còn giá trị lịch sử: nếu PM không duyệt ĐX-62, hàng 5 và 12 thêm hồ sơ `process` macOS (phụ thuộc SP-01), và chuỗi hash audit (SEC-45) vào DoD; đường tới DoD dài thêm khoảng 3 đến 5 tuần công (mục 11.1).

## 11. Công sức và rủi ro

### 11.1 Công sức (đề xuất, chưa đo; tuần công của một kỹ sư)

| Phần | Công sức | Ghi chú |
|---|---|---|
| Spike SP-01 đến SP-08 | khoảng 5 | SP-01 3 ngày, SP-02 2, SP-03 2, SP-04 2, SP-05 5, SP-06 5, SP-07 1, SP-08 3 (tổng 23 ngày công) |
| WS-01 | 3 đến 4 | Thêm 1 đến 2 cho web UI tối thiểu |
| WS-02 | 3 đến 4 | Bộ dịch NDJSON và contract test là phần lớn |
| WS-03 | 4 đến 6 | Hàm quyết định, ba máy trạng thái, timer, sweeper, ân hạn |
| WS-04 | 5 đến 7 | Spool, `commands.log`, đối soát, drain, enroll |
| WS-05 | 5 đến 8 | Ba hồ sơ sandbox; macOS `process` không làm trừ khi hồ sơ `api-key` được mở (SP-01 kết cục 3, 08 §7) |
| WS-06 | 3 đến 5 | Ingest có fence theo loại stream, outbox, upload |
| WS-07 | 4 đến 6 | Policy, secret, PKI, egress proxy, audit |
| WS-08 | 3 đến 5 | Gồm harness và tiêm lỗi (2 đến 3) |
| Tổng | khoảng 35 đến 50 | Chưa gồm vỏ Tauri (1 đến 2) và review bảo mật |

Theo ĐX-62 (PM duyệt 2026-12-14), phần tới DoD bỏ ra khỏi đường găng: hồ sơ `process` macOS (phần macOS của WS-05, khoảng 1 đến 2), chuỗi hash audit (phần của WS-07, khoảng 1), vỏ Tauri (1 đến 2). Đường tới DoD còn khoảng 32 đến 45 tuần công; các phần kia làm sau DoD. Các sửa sau review (relay credential, kiểm node trong ingest, quota phía control plane, kích hoạt node dùng chung) thêm khoảng 2 đến 3 vào WS-05, WS-06, WS-07; bảng giữ nguyên tổng vì phần thêm này nằm trong biên độ đã ước. Mọi số vẫn là đề xuất, chưa đo.

### 11.2 Rủi ro

| Rủi ro | Ảnh hưởng | Biện pháp |
|---|---|---|
| Seatbelt không lồng được (đã xác nhận bởi SP-01), nên CLI phải chạy được khi sandbox riêng tắt; hoặc credential `cli-login` đòi mở quá rộng (keychain đăng nhập, vì Keychain chỉ tách theo file) | Mất `process` trên macOS; local trên Mac chỉ còn `container` + `api-key` | **Đã xảy ra** (2026-12-15): credential ở login Keychain; PM chấp nhận kết cục 3 cho `cli-login` (mục 4, 08 §7). Còn: hồ sơ `process` macOS cho `api-key` (cần API key thử) và S-09 cho `container` trên macOS |
| Không có cổng duyệt trong luồng cho `claude -p` | AC-17 trên `claude-code` không có đường thiết kế | SP-02 câu 7; ĐX-09 (PM duyệt có điều kiện: chỉ khi câu 7 và đường lùi A trượt) |
| Định dạng NDJSON của CLI đổi giữa phiên bản | Adapter hỏng âm thầm | Ghim phiên bản tối thiểu, `Degraded`, contract test trên bản ghi, test sống hằng đêm |
| `tonic` không cho client auth tuỳ chọn | Thêm một listener | Đóng: SP-03 đạt trên macOS arm64 và trên Linux x86_64 (2026-12-22, cùng kết quả); phương án lùi của ADR-0014 không dùng |
| User namespace bị chặn trên runner CI hoặc bản phân phối đích | Không test được `process` Linux trong CI dùng chung | SP-08 (2026-12-24): đã xảy ra trên Ubuntu 24.04, giải bằng một profile AppArmor (ADR-0029), nên test `process` chạy được trên runner dùng chung. Không gắn runner tự quản lý vào kho public |
| Thứ tự giữa stream và `finalWorkerSeq` có lỗi | Kết quả sai (Completed bị Failed giành) | C-10 trong AT-11; unit test của hàm quyết định |
| Spool và `commands.log` phức tạp | Mất hoặc trùng event, worker thứ hai | FI-04, FI-13, C-02, C-03; fsync có test mất điện giả (cắt file giữa bản ghi) |
| Docker Desktop cần gói trả phí ở công ty lớn | Node dùng chung trên Mac và Windows | Podman là đường thay; node dùng chung chỉ Linux (ĐX-07) |
| Điều khoản nhà cung cấp (Q-19) | Đường `cli-login` phải tắt | `WB_CLI_LOGIN_ENABLED`; đường `api-key` luôn được test |
| Chi phí test sống | Ngân sách CI | `max_turns` nhỏ, chỉ hằng đêm và trước mốc |
| Công cụ CI chưa xác minh (`buf`, `utoipa`, `openapi-typescript`) | Đổi công cụ ở khung xương | Mỗi check có cách thay thế ghi ở mục 6 |

## 12. Điểm security-reviewer phải xem (không được làm mềm)

1. Profile SBPL cuối cùng và kết quả SP-01 (kết cục 3 cho `cli-login`: profile macOS không mở `com.apple.SecurityServer` hay `login.keychain-db`; ADR-0003 điểm 6); hai luật chặn đọc env của tiến trình khác (`process-info*`, `kern.proc`; mục 08 §6.2, SEC-50); key không bao giờ trong env hay argv của daemon (mục 08 §9).
2. Bộ lọc seccomp, cách dựng namespace, hạ cấp khi thiếu ABI Landlock (mục 08 §6.1, SP-08).
3. Egress proxy: allowlist, so SNI, tự phân giải DNS, chặn dải private và IP literal, chặn UDP và QUIC (mục 08 §8).
4. Tower layer fail closed cho mọi RPC trừ `Enroll` (allowlist sinh từ descriptor, so đường dẫn đầy đủ; SP-03), token dùng một lần qua stdin, giới hạn tần suất (ADR-0014, SEC-26); luật PKI của ADR-0017: EKU (CA luôn đặt EKU, layer kiểm `clientAuth` có mặt vì TLS chấp nhận chứng chỉ không có EKU), hostname, phát hiện dùng lại serial, kích hoạt node dùng chung (SEC-36).
5. Điều kiện của `FetchSecret` (một lần mỗi fence, đúng node, `secrets` rỗng), relay credential `api-key` của daemon và giai đoạn tạm của nó (ADR-0016), redaction hai lớp chỉ là lưới an toàn; giới hạn: credential `cli-login` chỉ được chặn bằng mẫu (mục 06 §11 điểm 5, ADR-0011).
6. Bảng quyền route và test mặc định từ chối; không có route ghi cho xác nhận quyền local (mục 02 §6.2, mục 08 §2, mục 04 §16).
7. Session, CSRF, Argon2id, CSP, sanitize markdown, `Content-Disposition: attachment` cho evidence (ADR-0010, mục 08 §11, §13, mục 07 §8).
8. Hai role Postgres (`wb-server migrate` tách khỏi server đang phục vụ), trigger bất biến; chuỗi HMAC audit khi bật (sau DoD, ĐX-62) (mục 07 §5, mục 08 §12, ADR-0010); break-glass của ĐX-64 (PM duyệt 2026-12-14).
9. Danh sách file cấu hình agent của repo bị dời (mục 03 §11.6) và giả định chưa xác minh "`--bare` bỏ qua hook".
10. Clone git trên node dùng chung theo mục 08 §9a (lớp lỗi kiểu CVE-2024-32002, **Chưa xác minh**); token git không vào worker (mục 04 §9.1).
11. Daemon kiểm mọi frame của worker (mục 04 §4.3); mở file evidence an toàn với symlink và hardlink, xoá workspace bằng fd (mục 04 §12, §13; SEC-31, SEC-32).
12. Fencing và gắn node: event fence cũ, cặp lạ, chủ stream, mọi id tham chiếu trong payload (bước 4a), placeholder `fenced` và `quarantined`, trần placeholder và điều khiển luồng theo node, `STOP_WORKER`, và giới hạn `cancel_unconfirmed` (worker cũ có thể còn gây side effect; mục 05 §5, mục 06 §5, §5.1, ADR-0015).
14. Relay credential theo tám luật của ADR-0016 điểm 3 và công tắc `relay_verified` (SEC-34, SEC-48); chuyển trạng thái node khi enroll lại, kích hoạt, bật lại (ADR-0017 điểm 7, SEC-47); danh sách file `cli-login` đọc được (mục 08 §6.1, §6.2, SEC-49).
13. Feature `failpoints` và `temporal-spike` không có trong bản phát hành (CI-11).

## 13. Phát hiện và quyết định mở của mục này

Mã PH-xx là phát hiện riêng của mục này (trước review đánh F-01 đến F-03, đổi tên để không trùng mã F-xx của `review-findings.md`).
- PH-01: đã đóng. DoD 13 mục đã đưa vào `source-details.md` §7 (mục 10; G-25).
- PH-02: phạm vi đã quyết có điều kiện bằng ĐX-09 (PM duyệt 2026-12-14): nếu SP-02 câu 7 và đường lùi A trượt, AT-17 trên `claude-code` dùng bước duyệt trước dispatch. Thiết kế của bước đó (chuyển Pending sang WaitingForApproval trước T2, mục 05 §7) chưa viết; chỉ viết khi điều kiện xảy ra.
- PH-03: khoá cấu hình đường dẫn binary của CLI chưa có trong `daemon.toml` (mục 7.4; ĐX-45).
- PH-04 (ticket kỹ thuật, không cần PM): luật hai phiên của ADR-0017 điểm 4 không phát hiện bản sao danh tính chép cả `bootId` (hai tiến trình luân phiên nối lại trông như một daemon nối lại). Phát hiện mạnh hơn (ví dụ bộ đếm phiên do control plane cấp và daemon phải trả lại) có rủi ro báo nhầm khi daemon crash giữa lúc ghi; để ticket sau khi có mã của listener node. Ghi vào giới hạn đã biết của mục 08 §16.
- Vỏ Tauri không thuộc AC nào; đặt ở M6, tuỳ chọn, sau SP-07.
