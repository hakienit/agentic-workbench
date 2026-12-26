# 04. Daemon và worker process

Phiên bản: bản nháp phase 1, 2026-12-14; thuộc baseline v1.0 đã duyệt 2026-12-14. Nhãn "proposed" của ADR-0008 đến ADR-0019 và "chờ PM" của mục ĐX nhóm (i) còn sót trong mục này có trước lần duyệt nhóm (i); trạng thái hiện hành là dòng Status của ADR và `00-overview.md` §3. Thuật ngữ theo glossary của `00-overview.md`. Nguồn: goal §6, `source-details.md` §3, §4, ADR-0002, ADR-0003, ADR-0005, ADR-0007.

Mục này sở hữu: nhiệm vụ và giới hạn của `wb-daemon` và `wb-worker`, IPC giữa hai binary, spool, mã thoát của worker, mã lỗi của tầng thực thi, bố cục workspace, vị trí tiến trình egress proxy, luồng enroll và gia hạn ở phía node, luồng xác nhận quyền local, đường upload artifact (G-21), đối soát worker mồ côi. Mục này không làm: nội dung hồ sơ cô lập và PKI (`08-security-sandbox.md`), envelope, tên message và RPC (`06-event-protocol.md`), bảng chuyển trạng thái (`05-workflow-state-machine-durable-execution.md`), trait adapter (`03-agent-runtime-adapter-spec.md`), listener, cổng, thư mục cài đặt và cấu hình triển khai (`01-system-context-deployment.md`).

## 0. Quyết định nền

- Đã duyệt (2026-12-14): Q-11 (enrollment token dùng một lần + CSR, CA nội bộ, chứng chỉ hạn ngắn), Q-21 (artifact đi qua daemon, upload theo chunk trên kết nối mTLS sẵn có), D-08 (platform gửi `DISPATCH_TASK`, daemon tự quyết spawn worker; `STOP_WORKER` chỉ để dọn worker bị fencing hoặc mồ côi), Q-10 (daemon và worker chạy macOS và Linux).
- ADR-0002 (điểm 2 accepted theo Q-11), ADR-0003 (điểm 3 accepted có điều kiện spike theo Q-10: macOS `process` chỉ khi spike Seatbelt cho kết cục 1; ngày 2026-12-15 PM chấp nhận kết cục 3 cho `cli-login`, nên macOS hiện không có `process`, 08 §7), ADR-0005 (điểm 1, 2 và việc bỏ `START_WORKER` ở điểm 4 accepted theo Q-24): phần còn lại vẫn "proposed"; mục này viết theo chúng. ADR-0009 (IPC stdio, worker chết theo daemon) ghi quyết định của mục này. Sau review lần 1, mục này viết theo các ADR proposed: ADR-0015 (ràng buộc node và fence, `Rejected`), ADR-0016 (key `api-key` không vào sandbox; ĐX-59), ADR-0017 (luật PKI), ADR-0018 (nối lại, `Welcome` mang giờ control plane và trần backoff).
- Dùng lại quyết định của mục 01: thư mục dữ liệu, user chạy daemon, daemon từ chối chạy root, `wb-worker` cùng phiên bản với daemon, secret lấy bằng RPC riêng lúc spawn (mục 01 §5.2), repo trên node dùng chung do daemon clone (mục 01 §5.4), các bước enroll mạng (mục 01 §7).
- Dùng lại quyết định của mục 08: hồ sơ cô lập, egress proxy trong tiến trình daemon với một listener mỗi execution, watchdog tài nguyên của daemon, dời file cấu hình agent của repo, PKI.

## 1. Mô hình tiến trình và executable

```mermaid
flowchart TB
  subgraph Node[Execution node]
    D[wb-daemon - thường trực, user chủ node hoặc user wb-daemon]
    EP[egress proxy - module trong tiến trình daemon]
    SP[(spool, commands.log, artifacts chờ upload)]
    D --- EP
    D --- SP
    subgraph SB1[Sandbox execution A]
      W1[wb-worker run] -->|stdio, process group riêng| A1[claude]
      A1 --> M1[wb-worker mcp]
    end
    subgraph SB2[Sandbox execution B - container]
      W2[wb-worker run] --> A2[agent]
    end
    D -->|"spawn + IPC qua stdin/stdout của worker"| W1
    D -->|"bollard: create, attach stdin/stdout"| W2
    A1 -.->|mạng| EP
    A2 -.->|mạng| EP
  end
  D ==>|"gRPC mTLS, daemon quay ra (ADR-0002)"| CP[wb-server]
```

Dòng lệnh (mục 02 liệt kê `enroll`, `run`, `--capabilities`; mục này chốt phần còn lại):

| Lệnh | Ai chạy | Việc |
|---|---|---|
| `wb-daemon enroll [--token-file <f>]` | người dùng trên node | Đăng ký node (mục 6). Token đọc từ stdin (mặc định, không vang lại) hoặc từ file; không bao giờ nhận token trong argv, để token không lộ qua `ps` hay lịch sử shell (ADR-0017 điểm 6). Từ chối nếu node đã đăng ký, trừ khi có `--force` |
| `wb-daemon run` | launchd hoặc systemd (mục 01 §3) | Vòng chạy chính |
| `wb-daemon grant --project <id> --path <dir>` | chủ node, tại terminal | Xác nhận quyền local (mục 16). `--revoke` để thu hồi |
| `wb-daemon status` | người dùng | Đọc trạng thái từ thư mục dữ liệu: đã đăng ký chưa, hạn chứng chỉ, worker đang chạy, kích thước spool |
| `wb-worker run` | chỉ daemon | Chạy một attempt. Từ chối chạy nếu stdin là terminal |
| `wb-worker --capabilities` | chỉ daemon | Gọi `health_check` của mọi adapter, in JSON, thoát |
| `wb-worker mcp` | tiến trình agent (do cấu hình MCP worker sinh ra) | Server MCP cho tool của platform, nối về worker qua socket trong `run/` (mục 03 §6) |

Bổ sung 2026-12-25 (WB-010 phần C; thiết kế ở `docs/specs/WB-010-tasks-c.md`):
- `wb-worker run --id <worker id>`: id để lần khởi động sau của daemon tìm ra tiến trình (mục 15). `wb-worker --self-check`: chỉ tự kiểm sandbox rồi thoát, cho phép thử lúc daemon khởi động.
- `wb-daemon sandbox-launcher`: chế độ nội bộ của ADR-0029 điểm 2, chỉ daemon gọi, không có trong hướng dẫn sử dụng. Người khác gọi tay cũng không được thêm quyền gì.
- Chỉ trong bản build thử (`failpoints`) `wb-worker run` nhận `--failpoint-skip-self-check`, `--failpoint-keep-dumpable`, `--failpoint-no-filter`; bản thường từ chối chúng như tham số lạ.

Tín hiệu cho daemon: SIGTERM = drain rồi thoát (mục 14.2); SIGHUP = nạp lại cấu hình và file xác nhận quyền, chạy lại `--capabilities`. Không có socket quản trị cục bộ nào khác.

## 2. Nhiệm vụ của daemon

1. **Đăng ký**: enroll, giữ khoá và chứng chỉ, gia hạn (mục 6).
2. **Phiên và heartbeat**: giữ một stream gRPC, handshake, heartbeat mỗi chu kỳ do control plane đặt (mặc định 15 s, ADR-0002), reconnect có backoff (mục 7).
3. **Capability và capacity**: báo lúc handshake và khi đổi; capacity trong mỗi heartbeat (mục 7.2).
4. **Nhận task**: xử lý `DISPATCH_TASK`, `CANCEL_EXECUTION`, `STOP_WORKER` và command quyết định duyệt; dedupe bền theo `command_id` (mục 8).
5. **Giám sát worker**: chuẩn bị workspace, lấy secret, dựng sandbox, spawn, theo dõi mã thoát, áp đồng hồ wall-clock và watchdog tài nguyên ngoài sandbox (mục 08 §5), kill cây tiến trình, dọn (mục 9, 11, 12).
6. **Thu event và spool**: nhận event của worker qua IPC, kiểm, redact, ghi spool bền, chuyển lên control plane, xoá tới mức đã ack (mục 10).
7. **Egress proxy**: chạy trong tiến trình daemon, một listener mỗi execution, allowlist lấy từ snapshot (hành vi: mục 08 §8).
8. **Upload artifact**: nhận khai báo artifact từ worker, chuyển file ra ngoài sandbox, upload theo chunk, retry (mục 13).
9. **Sức khoẻ node**: báo `ok`, `degraded` (kèm lý do) hoặc `draining` trong heartbeat (mục 7.2).
10. **Đối soát**: dọn worker mồ côi của lần chạy trước, báo execution đã mất (mục 15).

**Daemon không được làm** (AN-02, AP-03, AP-10):
- Chạy agent, gọi mô hình, liên kết mã adapter hay đọc giao thức adapter. Daemon chỉ biết adapter qua kết quả `wb-worker --capabilities`.
- Quyết định trạng thái `AgentExecution`, `WorkflowTask`, `WorkflowRun`; tự retry; tự chuyển task sang node khác.
- Ghi giá trị secret vào đĩa, spool, log, file workspace. Giữ secret lâu hơn đời của worker dùng nó (mục 9.2).
- Đọc, chép hay truyền credential `cli-login` (ADR-0007).
- Nhận kết nối từ mạng (mục 01 §5.3). Chạy với quyền root.
- Nới policy: cấu hình cục bộ chỉ thu hẹp được thứ control plane cấp (mục 01).
- Chạy mã của repo. Việc duy nhất daemon làm với nội dung repo là clone hoặc sao chép và dời file cấu hình agent (mục 9.1).
- Chứa logic testing (goal §6).

## 3. Nhiệm vụ của worker

Theo goal §6, ánh xạ vào mã:
1. **Nạp agent**: đọc message `Start` (mục 4), chọn adapter theo `frameworkId` trong bảng đăng ký (mục 03 §2).
2. **Khởi tạo adapter**: tự kiểm sandbox (mục 9.4), gọi `validate`.
3. **Chạy**: phát `EXECUTION_STARTED`, gọi `execute`, chuyển `cancel` khi daemon yêu cầu.
4. **Gọi tool được phép**: phục vụ tool của platform qua `ToolGate` (mục 03 §6). Tool có sẵn của framework do sandbox giới hạn.
4a. **Relay của egress proxy**: với hồ sơ không có route mạng (Linux net namespace, container `--network none`), worker chạy relay nghe `127.0.0.1:<port>` bên trong sandbox và chuyển sang listener proxy của daemon (cơ chế: mục 08 §6.1, §6.4). Relay chỉ chuyển byte; allowlist do proxy trong daemon quyết.
5. **Stream event**: gán `seq` liên tục trên stream của mình (ADR-0005 điểm 1), gửi qua IPC.
6. **Upload artifact**: ghi file vào `out/`, khai báo cho daemon qua IPC. Worker không tự upload (Q-21; worker không có client mạng, mục 02).
7. **Thoát và dọn**: kill process group của agent, đóng server MCP, phát event kết thúc, thoát với mã ở mục 11. Xoá workspace là việc của daemon, vì worker có thể chết trước khi kịp dọn.

**Worker không được làm**: nối mạng (mọi mạng là của tiến trình agent, qua egress proxy); giữ trạng thái ngoài workspace; sống qua nhiều attempt; tự retry; quyết định trạng thái workflow; nới quyền của chính nó.

## 4. IPC giữa daemon và worker

### 4.1 Transport: stdio của worker (ADR-0009, proposed)

- Daemon ghi vào stdin của worker; worker ghi vào stdout. stderr của worker là log (telemetry), daemon đọc, redact, ghi vào log của execution.
- Frame: 4 byte độ dài big-endian, rồi một message protobuf `WorkerIpc` (oneof). Tối đa 4 MiB mỗi frame. (Bổ sung 2026-12-24, WB-010 phần B: chiều worker tới daemon chỉ nhận tối đa 64 KiB + 16 byte, vừa một event.) Kiểu message ở `wb-proto` (mục 02); mục này sở hữu nội dung.
- Mỗi bên kiểm `ipc_version` trong message đầu. Lệch thì worker thoát mã 31. Thực tế không lệch, vì worker luôn cùng phiên bản với daemon (mục 01 §10).

Lý do chọn stdio thay cho Unix socket:
- Hồ sơ `container`: stdio đi qua attach của Docker hoặc Podman, kể cả khi container chạy trong VM trên macOS. Bind mount Unix socket của host qua VM là **Chưa xác minh** (spike S-09 của mục 08). Dùng stdio thì IPC không phụ thuộc kết quả S-09; chỉ proxy phụ thuộc.
- Không có đường dẫn nào trên filesystem để tiến trình agent (cùng sandbox, cùng user) nối vào và giả làm worker. Fd của IPC không được truyền cho tiến trình agent (đóng khi exec). Trên Linux, worker đặt `PR_SET_DUMPABLE = 0` để tiến trình cùng user không mở được `/proc/<worker>/fd`.
- Daemon chết thì worker thấy EOF trên stdin, không cần cơ chế phát hiện riêng (mục 14.4). Với hồ sơ `process` điều này là hành vi chuẩn của pipe. Với hồ sơ `container`, EOF phụ thuộc cách Docker hoặc Podman attach stdin (`OpenStdin`, `StdinOnce`) khi tiến trình attach chết. SP-08 (2026-12-24): `StdinOnce = true` cho EOF trên podman rootless và Docker rootful; `StdinOnce = false` trên Docker thì không, và container chạy tiếp. Vì vậy `OpenStdin` và `StdinOnce` phải là true. Daemon mới dọn container theo nhãn (mục 15) vẫn là đường bảo đảm.

Mục 08 (§6.4 và dòng B3 ở §14) đã được sửa theo mục này: pipe stdio riêng mỗi worker cho cùng tính chất "kênh riêng của đúng một execution" và bỏ được một mount vào container.

### 4.2 Message

Daemon tới worker:
- `Start`: `ipc_version`, `worker_id`, `stream_id`, `node_id`, `correlation_id`, `AgentExecutionInput` (mục 03 §3.1, không chứa secret), policy snapshot và hash của nó, mô tả endpoint egress proxy, các đường dẫn dùng để tự kiểm sandbox. Thêm 2026-12-24 (WB-010, 10-T-4; `change-procedure.md` mục 6, đã xây ở phần A): `organization_id`, `workspace_id`, `project_id` (chép từ `DISPATCH_TASK`, worker điền vào envelope của mọi event), `grace_ms` và `kill_grace_ms` (cho thang huỷ khi worker tự hết hạn, mục 03 §8), `sandbox_check_address` (mục 9.4). Trường mới là chuỗi rỗng hoặc 0 nghĩa là thiếu. Thiếu id hoặc thời gian: worker thoát mã 31, vì không đủ id để dựng một event. Thiếu đích thử: mã 30.
- `Cancel`: `reason` (`user` | `timeout` | `node_shutdown`), `grace_ms`, `kill_grace_ms` (05 §5, mục 12). Với `CANCEL_EXECUTION`, daemon chép đúng `reason` của command (`user` hoặc `timeout`); `node_shutdown` chỉ do daemon đặt (mục 6, 14.2).
- `ResolveApproval`: chép nguyên payload của command `RESOLVE_APPROVAL` (mục 06 §7): `approvalId`, `approvalRequestId`, `executionId`, `fence`, `commandSha256` (WB-001 §10, D35), `decision` (`granted` | `rejected`), `reason`. Daemon chỉ chuyển khi fence khớp worker đang chạy.

Worker tới daemon:
- `Hello`: `ipc_version`, `build_version`, `pid`. Message đầu tiên, trước `Start`.
- `Event`: một `PlatformEvent` đầy đủ envelope (mục 06), worker đã gán `seq` và redact lần một.

Không có message riêng cho artifact: daemon nhận biết artifact qua chính event `EVIDENCE_CREATED` của worker (`logicalPath`, `sha256`, `sizeBytes`, `mediaType`; mục 06) và bắt đầu đường upload (mục 13). Một sự việc, một bản ghi. Tiền tố `logicalPath` `_daemon/` dành cho artifact do daemon tạo: worker không phát `EVIDENCE_CREATED` cho `out/_daemon/`, và frame của worker mang tiền tố đó là vi phạm IPC.

Secret không đi qua IPC. Ở chế độ `api-key`, key không vào sandbox: daemon giữ key trong relay credential của egress proxy, worker chỉ nhận base URL và giá trị giữ chỗ (ADR-0016, proposed, ĐX-59; mục 9.2). Token git chỉ nằm trong môi trường của tiến trình git ngoài sandbox (08 §9a).

### 4.3 Daemon kiểm mọi frame của worker

Worker chạy chung sandbox với agent nên không được tin hoàn toàn (mục 08 §1, lớp 3). Với mỗi `Event`, daemon kiểm:
- `streamId` đúng stream đã cấp; `seq` đúng bằng seq trước cộng 1;
- `executionId` là execution đã cấp hoặc một execution con đã được khai báo trước bằng `AGENT_DELEGATED` trên cùng stream;
- `fence` đúng fence đã cấp;
- `organizationId`, `workspaceId`, `projectId`, `nodeId` và `correlationId` đúng giá trị daemon đã gửi trong `Start` (thêm 2026-12-24, rà soát bảo mật WB-010; làm ở phần B);
- `eventType` thuộc tập worker được phát theo cột "Stream" của mục 06 §4 (`EXECUTION_*`, `AGENT_*`, `APPROVAL_REQUIRED`, `EVIDENCE_CREATED`); worker không được phát `NODE_*`, `TASK_*`, `APPROVAL_GRANTED`, `APPROVAL_REJECTED`, `WORKER_*`, `EVENTS_DISCARDED`, `EXECUTION_PROGRESS` với `kind = policy.denied` (chỉ daemon phát), hay event trạng thái của run;
- event không quá 64 KiB (mục 06 §10); tổng byte của mọi event của stream này không vượt `limits.maxEventBytes` (giới hạn cả attempt, mặc định 50 MiB, mục 08 §3, §5) và số event không vượt `limits.maxEvents`. Control plane đếm lại cùng giới hạn đó (mục 06 §5.1), vì daemon có thể không trung thực.

Vượt giới hạn tổng của attempt: daemon huỷ execution với `limit.output` theo đường huỷ của mục 12. Sai bất kỳ điều nào khác: daemon kill worker, ghi `EXECUTION_FAILED` với mã `worker.crashed` (`reason = protocol`) trên stream của daemon. Event đã spool trước đó vẫn giữ.

Bổ sung 2026-12-24 (WB-010 phần B): `EXECUTION_STARTED`, `EVIDENCE_CREATED` và event kết thúc không tính vào `maxEvents` và `maxEventBytes`, để một run dừng sát giới hạn không mất bằng chứng và kết quả. Chúng có trần riêng cố định: tối đa 10.002 event evidence và 32 MiB tổng cộng; vượt là `limit.output`. Daemon đếm byte sau khi redact. Vượt giới hạn thì kill ngay, không gửi `Cancel`, vì worker đúng luật đã tự dừng trước đó. Daemon còn kiểm `workerId`, `workflowRunId`, `taskId`, nguồn của event, thứ tự event đầu và cuối, `logicalPath` không lặp và `eventId` không lặp trong stream; sai là `protocol`. `APPROVAL_REQUIRED` bị từ chối tới M5, khi có luồng duyệt. Danh sách đầy đủ: `docs/specs/WB-010-tasks.md` 10.6.

## 5. Thư mục dữ liệu và bố cục workspace

Gốc thư mục dữ liệu theo mục 01 §9.2. Bên trong (đề xuất của kiến trúc sư):

```
<data_dir>/
  identity/            key.pem (0600), cert.pem, ca.pem; node.toml (node_id, URL control plane; từ WB-012 thêm loại node và chủ node, mục 6)
  grants.toml          xác nhận quyền local (0600, mục 16)
  commands.log         dedupe command bền (mục 8.1)
  spool/<stream_id>/   segment event chưa ack (mục 10)
  workers/<worker_id>.json   bản ghi worker để đối soát (mục 15)
  sandbox/<worker_id>/ profile sinh ra (SBPL, ...); nằm ngoài workspace để sandbox không sửa được
  artifacts/<execution_id>/<sha256>   artifact chờ upload (mục 13)
  work/<execution_id>-<fence>/      workspace của một attempt
```

Workspace của một attempt:

```
work/<execution_id>-<fence>/
  repo/   bản sao repo (mục 9.1)
  repo-agent-config/   file cấu hình agent của repo đã dời ra khỏi repo/ (mục 9.1, 08 §13); không phải cwd của agent, không nằm dưới repo/
  home/   HOME của agent ở chế độ api-key (trống)
  tmp/    TMPDIR
  out/    worker và agent ghi file evidence ở đây
  run/    socket của server MCP của worker; socket egress proxy nếu hồ sơ dùng Unix socket
```

- Bổ sung 2026-12-25 (WB-010 phần C): trên Linux không có `sandbox/<worker_id>/`, vì hồ sơ đi qua tham số của launcher. Trong thư mục dữ liệu, ngoài `work/`, có thêm một file thử cho việc tự kiểm (mục 9.4). Socket của egress proxy là `run/proxy.sock`; mỗi attempt có `run/` mới.
- Bổ sung 2026-12-25 (WB-010 phần D, trạng thái ở `docs/specs/WB-010.md`), hồ sơ `container`: thư mục attempt được mount ở `/work`, và `repo-agent-config/` bị che như trong `process`. Trước khi tạo container, daemon tạo trong `home/` một file rỗng cho mỗi file cấu hình người dùng mà adapter khai báo chỉ đọc. File đó được mount chỉ đọc lên chính nó, và các thư mục phía trên cũng được mount lên chính chúng, nên agent không thay được đường dẫn.
- Sandbox cấp đọc ghi cho cả workspace (mục 08 §3). Repo gốc trên node cá nhân không nằm trong sandbox.
- Sửa 2026-12-24 (WB-010 phần B): tên thư mục dùng `fence` thay cho `attempt`, vì daemon nhận ra một lần chạy qua (execution, fence); cùng `attempt` với fence cao hơn sẽ trùng thư mục của lần chạy cũ còn mở.
- Daemon tạo `work/<execution_id>-<fence>/` và `out/` trước khi spawn, mở và giữ file descriptor của hai thư mục này suốt đời attempt. Mọi thao tác của daemon trong workspace (dời cấu hình agent, đọc evidence, xoá) đi từ các descriptor đó, không qua đường dẫn: agent có thể thay `out/` hay bất kỳ thành phần nào bằng symlink (mục 13). Sau khi daemon khởi động lại, thư mục attempt được mở lại từ descriptor của `data_dir/work/` bằng cùng luật mở không theo link (mục 13), không bao giờ bằng đường dẫn tuyệt đối.
- Việc duyệt và xoá của daemon không bao giờ vượt sang mount khác: Linux dùng `RESOLVE_NO_XDEV`; macOS và mọi bước duyệt so `st_dev` của từng thư mục con với thư mục attempt và bỏ qua (không vào, không xoá) thư mục khác thiết bị.
- `input.workspace_path` trỏ gốc workspace. Adapter dùng `repo/` làm cwd của agent.
- Kích thước workspace bị giới hạn bởi `limits` của snapshot (watchdog đo; mục 08 §5).

## 6. Enroll, gia hạn, thu hồi (phía node)

Phần mạng và lần tin đầu tiên ở mục 01 §7; PKI (thuật toán, hạn 7 ngày, gia hạn ở 2/3 thời hạn, serial) ở mục 08 §10. Mục này chốt hành vi của daemon.

```mermaid
sequenceDiagram
  participant U as Người dùng trên node
  participant D as wb-daemon
  participant S as wb-server (listener node)
  U->>D: wb-daemon enroll (token qua stdin hoặc --token-file)
  D->>D: tách URL, fingerprint CA, secret từ token, sinh khoá P-256 tại chỗ
  D->>S: TLS: CA ghim là gốc duy nhất, kiểm chuỗi, hostname và EKU serverAuth, rồi Enroll(token, CSR, thông tin node)
  S-->>D: chứng chỉ client (SAN urn:wb:node:id, EKU clientAuth), chứng chỉ CA
  D->>D: ghi identity/ (tạm rồi rename), 0600
  U->>D: bật dịch vụ (launchd hoặc systemd) chạy wb-daemon run
  loop mỗi lần khởi động và mỗi giờ
    D->>D: còn dưới 1/3 thời hạn?
    D->>S: RenewCertificate(CSR với khoá mới) trên kênh mTLS đang mở
    S-->>D: chứng chỉ mới
    D->>D: thay file nguyên tử
    D->>S: đóng stream cũ, nối lại ngay bằng chứng chỉ mới (Hello cùng bootId)
  end
```

Luật:
- Khoá riêng sinh tại node, không rời node. Mỗi lần gia hạn sinh khoá mới. Gia hạn xong, daemon nối lại ngay bằng chứng chỉ mới; từ lúc đó control plane từ chối kết nối mới bằng serial trước (ADR-0017 điểm 4).
- Daemon kiểm chứng chỉ server bằng verifier chuẩn của `rustls` với CA ghim làm gốc duy nhất: chuỗi, hạn, hostname bằng host của URL trong token, EKU `serverAuth`. Không chỉ so dấu vân tay (ADR-0017 điểm 3).
- `wb-daemon enroll` (kể cả `--force`) mở kênh `Enroll` KHÔNG kèm chứng chỉ client cũ: listener từ chối ở TLS mọi chứng chỉ có mà sai (hết hạn, CA cũ sau khi cài lại control plane), kể cả cho `Enroll` (SP-03 câu 1), nên kèm identity cũ thì không bao giờ enroll lại được.
- Bổ sung 2026-12-26 (WB-012 phần A, chưa dựng): câu trả lời của `Enroll` mang loại node và, với node `personal`, id của chủ (06 §13). Control plane lấy cả hai từ hàng của token, không bao giờ từ request. Daemon ghi vào `node.toml` (0600) hai dòng `node_kind` (`personal` hoặc `shared`) và `owner_user_id` (chỉ khi `personal`). File cũ không có `node_kind` vẫn đọc được, nhưng loại node là "chưa biết", và node từ chối mọi execution cho tới khi enroll lại (mục 8.2). Câu trả lời có loại lạ, `personal` thiếu chủ hoặc `shared` có chủ thì enroll thất bại và không ghi gì. Daemon bản cũ không đọc được file mới: hạ phiên bản thì phải enroll lại.
- Node dùng chung mới enroll ở `pending`: kết nối và báo capability được nhưng không nhận dispatch tới khi admin kích hoạt; `wb-daemon status` hiện "chờ kích hoạt" (ADR-0017 điểm 5).
- Gia hạn thất bại: thử lại mỗi giờ; heartbeat báo `degraded` với lý do `cert_expiring` khi còn dưới 24 giờ. (WB-008 phần C, 2026-12-23: báo `degraded` này chưa làm, vì M2 chưa lưu `health`; `session_unsettled` và `unavailable` thử lại sau một chu kỳ heartbeat, không đợi một giờ.)
- **Chứng chỉ đã hết hạn** (node tắt quá 7 ngày): daemon không thử kết nối nữa, ghi log và `wb-daemon status` hiện "phải đăng ký lại". Chủ node (node cá nhân) hoặc admin cài đặt (node dùng chung) tạo token đăng ký lại cho **cùng** node trong UI (token mang `node_id`, ADR-0017 điểm 1); `wb-daemon enroll --force` (token qua stdin hoặc `--token-file`) giữ nguyên `node_id`, spool và `grants.toml`. (Bổ sung 2026-12-25: chỉ token đăng ký lại giữ `node_id`. `enroll --force` với token thường tạo một node mới có `node_id` mới; node cũ còn nguyên trong danh sách, và spool của danh tính cũ bị dời sang một bên. Server quyết điều này theo token, `node_gateway/enroll.rs`.) Enroll lại đặt serial mới, xoá serial trước, ghi `pubkey_sha256` mới và đặt mọi `DISPATCH_TASK` ở `sent` chưa có biên nhận của node thành `expired` (ADR-0017 điểm 7). Node dùng chung trở về `pending` và chờ admin kích hoạt lại; node đang `disabled` vẫn `disabled`. `wb-daemon status` in `pubkey_sha256` để admin đối chiếu khi kích hoạt. Spool cũ được phát lại sau khi nối lại; event vẫn hợp lệ nếu fence còn đúng (ADR-0005).
- **Thu hồi**: node bị vô hiệu thì control plane từ chối handshake và đóng stream (ADR-0002). Daemon nhận lý do `node_disabled`: gửi `Cancel(node_shutdown)` cho mọi worker, ngừng kết nối lại, giữ spool, `status` hiện "đã bị vô hiệu".
- **Control plane local**: không có đường tắt. Người dùng tạo token trong web UI ở `127.0.0.1:8080`, chạy `wb-daemon enroll`, daemon nối `127.0.0.1:8443` qua mTLS (ADR-0002 điểm 7, mục 01 §4).

## 7. Phiên, heartbeat, capability, capacity

### 7.1 Handshake

Khi kết nối, daemon gửi (tên message do mục 06 chốt):
- `node_id` (control plane đối chiếu với SAN của chứng chỉ), `boot_id`, phiên bản daemon;
- capability đầy đủ và capacity;
- danh sách execution đang chạy: (`execution_id`, `fence`, `worker_id`, seq cuối đã spool);
- mức seq của từng stream còn trong spool (đầu, cuối).

Control plane trả: mức ack của từng stream, danh sách execution phải dừng (fence cũ), tham số heartbeat và lease, `serverTime` (giờ Postgres), `reconnectBackoffMaxMs` (ADR-0018 điểm 4), `eventAckTimeoutMs` và `maxInFlightEvents` (06 §5.1, §6). Daemon lưu độ lệch đồng hồ để so `deadline` của command (mục 8.2), và lưu trần backoff vào thư mục dữ liệu cho lần nối lại sau. Daemon phát lại spool từ ack + 1 của từng stream, rồi vào vòng heartbeat. Lúc phát lại, command mới vẫn được nhận song song.

`boot_id`: UUIDv7 sinh mỗi lần `wb-daemon run` khởi động, chỉ giữ trong bộ nhớ và trong bản ghi worker. Stream của daemon là một stream mỗi `boot_id` (ADR-0005 điểm 1). `boot_id` mới cho control plane biết mọi worker của lần chạy trước đã chết (mục 14.4).

### 7.2 Nội dung báo cáo

Capability (gửi lúc handshake và khi đổi):
- OS, kiến trúc CPU, loại node (`personal` hoặc `shared`, lấy từ DB, daemon chỉ nhắc lại);
- hồ sơ cô lập làm được thật và chi tiết (Linux: ABI Landlock, user namespace, cgroup được ủy quyền; macOS: không báo `process` (SP-01 kết cục 3 cho `cli-login`; hồ sơ cho `api-key` chưa kiểm, chưa quyết, 08 §7); container: runtime, rootless, image theo adapter có sẵn). Hồ sơ không dựng được đầy đủ thì không báo (fail closed, ADR-0003 điểm 2);
- danh sách `AdapterHealth` từ `wb-worker --capabilities` (chạy lúc khởi động, khi SIGHUP và mỗi giờ; với `container`, chạy trong image);
- runtime có sẵn (Node, Python, phiên bản);
- chế độ credential có thể (`cli-login` chỉ trên node cá nhân Linux; node macOS không báo `cli-login`, 08 §7);
- danh sách xác nhận quyền local: `project_id` và phạm vi (mục 16);
- nhãn do admin đặt.

Bổ sung 2026-12-25 (WB-010 phần C): capability `isolation/process` chỉ được báo sau khi dựng thử một sandbox thật và worker tự kiểm đạt trong đó. Giá trị của nó ghi ABI Landlock và việc bộ nhớ, số tiến trình, CPU có được cgroup ép không (bộ nhớ không được coi là bị ép khi máy có swap mà kernel không tính swap cho cgroup). Phép thử chạy lúc khởi động, mỗi giờ và khi SIGHUP, cùng lúc với kiểm adapter (riêng lý do `probe_timeout`, `probe_failed` và `grants_not_valid` thì thử lại sau một phút); không có mục `[adapters.*]` thì không chạy và `status` ghi "not probed, no adapter". Thử trượt, launcher lỗi hoặc worker thoát mã 30 thì daemon bỏ hồ sơ ngay, gửi `CapabilityReport` mới, và `status` nêu lý do và bước hỏng.

Bổ sung 2026-12-25 (WB-010 phần D, trạng thái ở `docs/specs/WB-010.md`): capability `isolation/container` chỉ được báo sau khi một container thật, với đúng các tuỳ chọn của một lần chạy, qua tự kiểm và các giới hạn đọc lại từ cgroup khớp với yêu cầu. Giá trị: `runtime` (`podman` hoặc `docker`), `version`, `rootless`, và `images` (adapter sang id của image, tối đa 16). Lịch thử như `process`. Image không đạt thì adapter của nó không được báo; không image nào đạt thì không có khoá này, và `status` nêu lý do bằng một từ (ví dụ `image_missing`, `differs_runtime`, `too_many_images` cho mỗi image từ thứ 17; danh sách đủ ở `docs/specs/WB-010-tasks-d.md` 1.5). Image thiếu được phát hiện qua danh sách id image của runtime, vì podman trả lời 500 chứ không phải 404 khi hỏi một id không có (đã đo, run 51716298245). Daemon không pull.

Danh sách xác nhận quyền local là capability `consent/projects` (bổ sung 2026-12-25): giá trị là mảng JSON các `project_id`, tối đa 100, không có đường dẫn. Phạm vi không được gửi vì P0 chỉ có một phạm vi. Không có xác nhận nào thì không có khoá này.

Capacity (mỗi heartbeat): `max_workers` (mục 01 §9.2), số worker đang chạy, số đang chờ duyệt, phần trăm spool đã dùng, dung lượng trống của thư mục dữ liệu.

Health: `ok`; `degraded` với lý do (`spool_high`, `disk_low`, `probe_failed`, `cert_expiring`, `sandbox_unavailable`); `draining`. Daemon báo capacity bằng 0 khi `draining` hoặc spool trên 80%.

Heartbeat không phải event (D-03). Heartbeat liệt kê các cặp (execution, fence) đang chạy để gia hạn lease (ADR-0005 điểm 5), gồm cả execution đang Waiting.

### 7.3 Mất kết nối

- Worker chạy tiếp. Event vào spool. Daemon kết nối lại với backoff từ 1 s, gấp đôi mỗi lần, jitter đầy đủ: mỗi lần chờ là số ngẫu nhiên trong `[0, min(trần, 2^n s)]`, không bao giờ vượt trần (ADR-0002 điểm 5). Trần là `reconnectBackoffMaxMs` nhận trong `Welcome` gần nhất (mặc định 60 s khi chưa từng nhận). Ân hạn khởi động của control plane được tính theo trần này (ADR-0018 điểm 2).
- Cách lỗi hiện ra ở client `tonic` (SP-03, `docs/p0/spikes/sp-03-tonic-tls.md`): đường chết do keepalive phát hiện kết thúc stream bằng `Status` mã `Unknown` (không phải `Unavailable`), nguyên nhân `... broken pipe`; vì vậy mọi kết thúc stream không phải `OK` đều là "nối lại". Chứng chỉ client bị từ chối (TLS 1.3) không hiện ở `Endpoint::connect()` mà ở RPC đầu tiên, mã `Unknown`, chuỗi nguyên nhân chứa `received fatal alert: ...` (`UnknownCA`, `CertificateExpired`, `UnsupportedCertificate`). **Sửa 2026-12-23 (WB-008 B-02; trước đó mục này ghi daemon đọc chuỗi ấy rồi ngừng retry):** daemon KHÔNG đọc chuỗi này và không bao giờ dừng vì một lỗi TLS; mọi cảnh báo TLS là mất kết nối: backoff, trạng thái `connecting`. Lý do: ai ở trên đường mạng cũng gửi được một cảnh báo chưa mã hoá trước khi server được xác thực, và chuỗi lỗi không cho biết cảnh báo đã được xác thực hay chưa, nên dừng hẳn sẽ là cách tắt node từ xa. Daemon chỉ dừng hẳn khi: đồng hồ của máy nói `cert.pem` đã hết hạn (kiểm trước mỗi lần nối), hoặc server đã xác thực trả lý do cố định qua gRPC (`node_disabled`, `certificate_expired`, `certificate_superseded`; WB-008-tasks 2.7). Keepalive HTTP/2 đặt ở CẢ HAI phía (client: interval, timeout, `keep_alive_while_idle`; server: interval, timeout): thiếu ở phía nào thì phía đó không bao giờ biết đường đã chết. Heartbeat ứng dụng vẫn cần (ADR-0002 điểm 4).
- Daemon không tự kill worker khi mất kết nối. Control plane quyết lúc nối lại: gia hạn lease (task không idempotent, cùng fence) hoặc gửi `STOP_WORKER` (fence đã tăng) (ADR-0005 điểm 6, 7).
- Lý do: task không idempotent chỉ tiếp tục được khi worker còn sống. Worker tự chết vì mất mạng sẽ biến một lần đứt mạng ngắn thành một task Suspended chờ người.

## 8. Nhận task

### 8.1 Dedupe command bền

- `commands.log`: file append-only, mỗi dòng (`command_id`, `execution_id`, `fence`, kết quả, `deadline`). Daemon ghi và fsync **trước** khi hành động.
- Lúc khởi động, daemon nạp các dòng còn giữ, rồi thu gọn file. Dòng của command khác `DISPATCH_TASK` được giữ tới `deadline` cộng 24 giờ. Dòng của `DISPATCH_TASK` được giữ tới khi cả hai điều kiện đúng: event kết quả của nó (`TASK_ACCEPTED` hoặc `TASK_REJECTED`) đã được control plane ack, và đã qua `deadline` cộng 24 giờ. Control plane ghi `delivered_at` cho dispatch khi nhận biên nhận HOẶC khi ingest event kết quả đó, nên sau khi event đã ack control plane không bao giờ gửi lại cặp đó (06 §7.1).
- Hai khoá dedupe: `command_id` (ADR-0005 điểm 4), và cặp (`execution_id`, `fence`) cho `DISPATCH_TASK`. Trong thời gian dòng còn được giữ (luật trên), một cặp chỉ được spawn worker tối đa một lần, qua mọi lần daemon khởi động lại; sau đó control plane không còn gửi lại cặp đó, nên bảo đảm "tối đa một lần" vẫn đúng ở mức hệ thống. Lý do: control plane gửi lại command chưa có kết quả; nếu daemon chết sau khi spawn mà trước khi `TASK_ACCEPTED` tới control plane, lần gửi lại không được sinh worker thứ hai.
- Dòng của `DISPATCH_TASK` được cập nhật (dòng mới cùng `command_id`) ở hai mốc: `spawned` (ngay sau khi ghi `workers/<id>.json`, trước exec) và `closed` (sau khi event kết thúc của attempt đã vào spool).
- **Dispatch dở dang khi daemon chết**: lúc khởi động, mọi `DISPATCH_TASK` đã nhận mà chưa `closed` được xử lý trước khi kết nối. Có bản ghi worker (đã `spawned`): đối soát theo mục 15 (`worker.orphaned`, `workerSpawned = true`). Không có (daemon chết lúc chuẩn bị workspace hoặc lấy secret): phát `EXECUTION_FAILED` với `worker.spawn_failed` (`reason = daemon_restart`, `workerSpawned = false`), dọn workspace dở. Nhờ vậy dedupe không nuốt mất một task chưa từng chạy, và task không idempotent được đưa về Queued thay vì Suspended (E10(a) của mục 05).
- Bổ sung 2026-12-24 (WB-010 phần B): `commands.log` chưa được thu gọn trước M4. Có hai trường hợp attempt vẫn mở khi daemon kết nối, và được thử lại mỗi 60 s: một tiến trình của nó sống sót sau khi bị kill, hoặc không còn chỗ để ghi (mục 10). Khi không còn chỗ, daemon xoá workspace của attempt đó ngay, vì chính nó có thể làm đầy đĩa.
- Bổ sung 2026-12-25 (WB-010 phần D, trạng thái ở `docs/specs/WB-010.md`): dòng `spawned` có thêm hai trường tuỳ chọn, `runtimeSocket` và `acceptRootful`, chỉ với hồ sơ `container`. Khi bản ghi worker thiếu hoặc không đọc được, daemon hỏi runtime ở socket đó. Dòng không có hai trường này nghĩa là `process`.

### 8.2 Xử lý `DISPATCH_TASK`

Daemon kiểm theo thứ tự; trượt bước nào thì phát `TASK_REJECTED` với mã ở cột phải và dừng:

Mã từ chối dùng danh sách `reason` của `TASK_REJECTED` ở mục 06 §4.

| # | Kiểm | Mã từ chối |
|---|---|---|
| 1 | `command_id` hoặc (execution, fence) đã thấy | không phát gì mới (kết quả cũ đã nằm trong spool) |
| 2 | quá `deadline`, so bằng đồng hồ cục bộ đã bù độ lệch đo lúc `Welcome` (mục 7.1) | `deadline_exceeded` |
| 3 | node đang `draining` hoặc hết capacity | `capacity` |
| 4 | hash của policy snapshot khớp nội dung | `snapshot_invalid` |
| 5 | hồ sơ cô lập trong snapshot có trong capability thật | `isolation_unavailable` |
| 6 | `frameworkId` có adapter `Healthy` hoặc `Degraded`; chế độ credential được phép trên node | `adapter_unavailable` |
| 7 | node `personal` (mọi hồ sơ, mọi chế độ credential): người submit là chủ node. Hồ sơ `process`: có xác nhận quyền local cho project; đường dẫn repo nằm trong phạm vi xác nhận; mọi `filesystem.readOnly` của snapshot nằm trong đường dẫn đã xác nhận; `network.allow` và `shell` của snapshot không vượt phạm vi đã xác nhận (mục 16). Mọi hồ sơ: snapshot không chạm danh sách luôn chặn của daemon (dưới bảng) | `consent_missing` |

Bổ sung 2026-12-24 (WB-010 phần B), mã `policy_unsatisfiable`, kiểm sau bước 6: `graceMs` hoặc `leaseMs` bằng 0, `killGraceMs` dưới 3000, hoặc một mục `filesystem.deny` trùng hay nằm trên workspace của attempt; log ghi tên trường. Thiếu hoặc sai id thì không ghi được event nào: daemon không chạy gì và ghi log lỗi. Khi từ chối, `TASK_REJECTED` vào spool trước rồi mới ghi `commands.log`; ghi ngược lại thì một lần crash ở giữa làm mất câu trả lời.

Bổ sung 2026-12-25 (WB-010 phần C): bước 7 chạy sau bước 6 và trước các kiểm giới hạn. `consent_missing` khi đường dẫn của snapshot trùng, nằm trên hoặc nằm dưới một mục của danh sách luôn chặn (mọi hồ sơ), hoặc khi hồ sơ `process` vượt phạm vi xác nhận. `policy_unsatisfiable` khi `filesystem.deny` hoặc `filesystem.readOnly` không cưỡng chế được: mục không tồn tại, có link trên đường đi, là tên khác của cùng một chỗ, chạm đường dẫn hệ thống của sandbox, hoặc vượt giới hạn số lượng (256 `deny`, 64 `readOnly`, tổng 64 KiB). Luật đầy đủ: `docs/specs/WB-010-tasks-c.md` 3.1 và 3.3. Phần "người submit là chủ node" của bước 7 chưa dựng, vì daemon chưa biết loại và chủ của node; phải xong trước khi M4 giao việc (`docs/specs/WB-010-tasks.md` mục 7).

Bổ sung 2026-12-25 (WB-010 phần D, trạng thái ở `docs/specs/WB-010.md`), hồ sơ `container`: `policy_unsatisfiable` khi có mục `filesystem.readOnly`, khi một mục `filesystem.deny` có chỗ trong bản sao, hoặc khi mục `deny` chỉ có một thành phần hay nằm dưới `/etc`, `/opt`, `/var`, `/run`, `/sys`. Socket của runtime trong `daemon.toml` được thêm vào danh sách luôn chặn. Khoá cho chỗ bị `deny` chưa dựng: từ chối như trên là lựa chọn D-2 (a) ("Quyết định thay PM (advisor) 8"). Khoá phải xong trước khi M4 giao việc, và thay đổi câu chữ của 10D-03 kèm theo vẫn cần PM duyệt. Luật đầy đủ: `docs/specs/WB-010-tasks-d.md` 1.4 và mục 8.

Bổ sung 2026-12-25 (WB-010, file mà git bỏ qua; trạng thái ở `docs/specs/WB-010.md`), hồ sơ `process`: một mục `filesystem.readOnly` trùng, nằm trên hoặc nằm dưới repository nguồn thì `policy_unsatisfiable`, vì thư mục `readOnly` hiện nguyên vẹn, gồm cả file bị bỏ qua. So theo tên và theo device cùng inode. Xác nhận quyền được kiểm trước: mục nằm ngoài thư mục đã xác nhận, kể cả mục nằm trên nguồn, thì trả `consent_missing`. Luật đầy đủ: `docs/specs/WB-010-tasks-ignored-files.md` mục 2, luật 5.

Bổ sung 2026-12-25 (PM, "Duyệt lần 48", D-3), sửa bước 7: khi nguồn là đường dẫn cục bộ, **mọi hồ sơ** đòi xác nhận quyền local cho project và đường dẫn repo nằm trong phạm vi xác nhận; thiếu thì `consent_missing`. Điều kiện là "có đường dẫn cục bộ", không phải loại node. Nguồn là bản clone thì `container` không cần xác nhận. Phần `readOnly` nằm trong đường dẫn đã xác nhận vẫn chỉ của `process`, vì `container` từ chối mọi mục `readOnly`. Dispatcher phải kiểm cùng điều kiện (08 §4), hạn là trước khi M4 giao việc.

Bổ sung 2026-12-26 (WB-012 phần A, chưa dựng), sửa bước 6 và 7. Hai kiểm sau chạy ngay sau bước 4 và trước bước 5, nên kết quả giống nhau trên mọi hệ điều hành:
- **Chủ node** (phần "người submit là chủ node" của bước 7): trên node `personal`, `submitterUserId` của snapshot khác chủ node, thiếu, rỗng hoặc là UUID toàn số 0 thì `consent_missing`. Loại node "chưa biết" (`node.toml` cũ, mục 6) thì `consent_missing` cho mọi execution, và log nói phải enroll lại node. Node `shared`: không kiểm chủ.
- **`credentialInjection`** (phần chế độ credential của bước 6): chỉ `relay` được qua, ở mọi hồ sơ; `env`, rỗng hoặc từ lạ thì `adapter_unavailable`. Log ghi tên trường, không ghi giá trị. Với hồ sơ `process`, câu trả lời của PM cho 11-PM-2 còn có thể đổi luật này.

Danh sách luôn chặn của daemon, áp cho mọi snapshot bất kể control plane gửi gì: thư mục dữ liệu của daemon, `~/.ssh`, `~/.aws`, `~/.config/gcloud`, `~/.kube`, `~/.docker`, `/run/user`, `$XDG_RUNTIME_DIR`, socket của container runtime (`/var/run/docker.sock`, socket của Podman), `~/Library/Keychains`. Đây là trần cứng ở node: control plane bị chiếm cũng không mở được các đường dẫn này (08 §4).

Qua cả bảy: ghi `commands.log`, phát `TASK_ACCEPTED` trên stream của daemon, rồi chuẩn bị và spawn (mục 9). Bước 4 đến 7 lặp lại kiểm tra của dispatcher vì control plane không tạo được xác nhận quyền local (mục 08 §4).

## 9. Chuẩn bị workspace và spawn

```mermaid
sequenceDiagram
  participant S as wb-server
  participant D as wb-daemon
  participant W as wb-worker
  participant A as agent
  S->>D: DISPATCH_TASK (execution, fence, snapshot, SecretRef)
  D->>D: kiểm (mục 8.2), ghi commands.log
  D-->>S: TASK_ACCEPTED
  D->>D: tạo workspace, sao chép hoặc clone repo, dời file cấu hình agent
  D->>S: FetchSecret (execution, fence): key api-key, hoặc token git trước clone trên node dùng chung
  D->>D: mở listener egress proxy và relay credential cho execution, sinh profile, ghi workers/{id}.json
  D->>W: spawn trong sandbox, env không có secret (base URL trỏ relay, giá trị giữ chỗ)
  D-->>S: WORKER_STARTED (workerId, hồ sơ thực tế, pid)
  W-->>D: Hello
  D->>W: Start
  W->>W: tự kiểm sandbox, validate
  W-->>D: EXECUTION_STARTED
  W->>A: execute (mục 03)
```

Mọi lỗi trước khi spawn (mục 9.1, 9.2, 9.3) phát `EXECUTION_FAILED` trên stream của daemon với `workerSpawned = false`. Trường này cho control plane biết không có side effect nào đã xảy ra, nên đưa execution về Queued an toàn kể cả với task không idempotent (E10(a) của mục 05).

### 9.1 Repo vào workspace (đề xuất của kiến trúc sư)

- **Node cá nhân** (nguồn là đường dẫn cục bộ trong phạm vi xác nhận, mục 01 §5.4): daemon sao chép vào `repo/`. Nếu là repo git: `git clone --no-hardlinks` từ đường dẫn đó (lịch sử và HEAD), rồi chép đè các file đã sửa và file chưa track mà không bị ignore (danh sách từ `git ls-files -m -o --exclude-standard`). Nếu không phải repo git: sao chép đệ quy. Ở cả hai cách, symlink được sao chép như symlink (giá trị link giữ nguyên, không đọc đích), không bao giờ được theo; file đặc biệt (FIFO, socket, thiết bị) bị bỏ qua. Daemon duyệt cây bằng file descriptor theo luật của mục 13, nên symlink trong repo nguồn không làm daemon đọc file ngoài thư mục đã xác nhận. Lý do sao chép thay vì cho agent đọc thẳng repo gốc: mục 08 §13 cần dời file cấu hình agent mà không đổi repo gốc, và goal đòi workspace riêng mỗi execution. Bản sao gồm cả thay đổi chưa commit, vì chủ node thường muốn phân tích đúng thứ đang có trên máy.
- **Node dùng chung**: daemon clone theo luật clone của mục 08 §9a (chủ sở hữu luật): chỉ `https`, host qua kiểm dải riêng của egress proxy, clone chạy qua proxy chỉ cho đúng host đó, trong hồ sơ hạn chế chỉ ghi `repo/`, cấu hình git cố định, token qua credential helper theo host. Thêm ở đây: `--depth 1` rồi checkout đúng `context.repo.commit` nếu có, để mọi attempt thấy cùng mã.
- Sau khi có `repo/`, khi `filesystem.repoAgentConfig = ignore` (mục 08 §13): dời các đường dẫn trong danh sách của adapter (mục 03 §11.6) ra khỏi `repo/`, sang `repo-agent-config/` nằm cạnh `repo/` trong thư mục attempt. Luật:
  - Daemon tạo `repo-agent-config/` mới bằng `mkdirat` từ descriptor của thư mục attempt; đã tồn tại là lỗi (không bao giờ dùng lại thư mục có sẵn).
  - Mỗi đường dẫn nguồn được mở từ descriptor của `repo/` không theo link ở bất kỳ cấp nào: Linux `openat2` với `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS | RESOLVE_NO_XDEV`; macOS duyệt từng thành phần bằng `openat(..., O_NOFOLLOW | O_DIRECTORY)`. Thành phần trung gian là symlink (ví dụ `.claude` là link ra ngoài repo) thì không vào; mục đó được dời nguyên dạng link (bản thân link, không đọc đích).
  - Việc dời dùng `renameat` giữa descriptor thư mục cha của nguồn và descriptor của `repo-agent-config/`, không bao giờ theo đường dẫn. Cùng filesystem nên rename là nguyên tử; không chép nội dung.
  - Không gì ở `repo/` tên `.wb` hay bất kỳ tên nào khác được daemon tin hay dùng lại: repo không chạm được vào đích dời.
  - Lý do để ngoài `repo/`: agent chạy với cwd `repo/` và đọc các file cấu hình lồng nhau (ví dụ `CLAUDE.md` ở thư mục con); để đích dưới `repo/` thì vẫn có thể bị nạp, và repo có thể chiếm trước tên đích.
  - Thư mục tổ tiên của `repo/` (SP-02 câu 9, `claude` 2.1.346): CLI dò file hướng dẫn ở **mọi thư mục tổ tiên của cwd tới `/`** (`CLAUDE.md`, `.claude/CLAUDE.md`, `CLAUDE.local.md`, `AGENTS.md`, `.claude/AGENTS.md`; danh sách của adapter ở 03 §11.6). Vì vậy daemon không bao giờ tạo file hay thư mục mang các tên đó (hoặc `.claude/`) trong thư mục attempt và các thư mục do daemon tạo phía trên nó; repo không ghi được vào đó. File mang các tên đó ở thư mục tổ tiên ngoài vùng daemon quản lý (ví dụ thư mục nhà của chủ node) là cấu hình của chủ node, cùng hạng với settings cấp user ở 03 §11.2, không phải nội dung repo; trên node dùng chung, nơi đặt workspace là cấu hình của admin. `repo-agent-config/` là thư mục anh em của `repo/`, không nằm trên đường tổ tiên. Settings, hook và `.claude/agents` của thư mục cha không nạp khi cwd là gốc repo git; khi `repo/` không phải repo git (bản sao đệ quy) điều này chưa kiểm.
- Lỗi ở bước này: `EXECUTION_FAILED` với `worker.spawn_failed` (`reason = workspace`) trên stream của daemon; không spawn worker.
- Bổ sung 2026-12-25 (WB-010; ADR-0030; trạng thái ở `docs/specs/WB-010.md`), thay cách làm ở gạch đầu dòng "Node cá nhân", giữ kết quả: file mà git bỏ qua, như `.env`, không vào workspace (PM, "Duyệt lần 48").
  - Daemon không chạy `git`. Bước sao chép tự đọc các luật ignore, cho cả repo git và thư mục thường. File đã track mà khớp luật bỏ qua cũng không được chép, vì daemon không đọc index.
  - Trong `.git`, và trong mỗi repo bare nằm bên trong nguồn, chỉ chép một danh sách đóng (lịch sử, HEAD, index, ref); `config` do daemon viết. Bản sao không có remote, tên người dùng, reflog, danh sách stash và hook.
  - Gặp điều không hiểu, vượt giới hạn, hoặc nguồn là hay nằm trong một `.git` hoặc một repo bare: attempt kết thúc với lỗi ở trên, không bao giờ chép thường thay thế.
  - Luật đầy đủ, và những chỗ vẫn chép nhiều hơn git: `docs/specs/WB-010-tasks-ignored-files.md`.
- Bổ sung 2026-12-25 (WB-010 phần C): file và thư mục bị `filesystem.deny` không được đọc: bản sao chỉ có chỗ trống rỗng, bị che trong sandbox. Không dùng `openat2`: việc duyệt từng thành phần với `O_NOFOLLOW` là đủ, vì không ai tạo được mount trong tầm nhìn của daemon.

### 9.2 Secret

Hai loại secret, cả hai lấy bằng `FetchSecret` (mục 06 §13) với (execution, fence) đang giữ lease, mỗi (execution, fence, ref) một lần:
- **Key `api-key`** (ADR-0016, proposed, ĐX-59): lấy ngay trước spawn. Giá trị nằm trong kiểu không in được, chỉ trong relay credential của egress proxy (mục 9.5); không bao giờ vào môi trường, file hay argv của worker. Worker nhận biến base URL trỏ relay và một giá trị giữ chỗ ngẫu nhiên 256 bit mỗi execution. SP-02 câu 10 (`claude` 2.1.346): base URL được tôn trọng với `--bare` chỉ khi settings của user không nạp, vì `env` trong `~/.claude/settings.json` thắng biến của tiến trình; `HOME` trống riêng execution của chế độ `api-key` (03 §11.2) thoả điều kiện đó, nên daemon không bao giờ đặt `HOME` của worker `api-key` vào một thư mục có settings. Tới khi chủ của ADR-0016 bật công tắc sau kết quả đó (hoặc nếu phần còn lại của spike trượt): công tắc `WB_API_KEY_RELAY_VERIFIED` tắt, control plane chỉ chọn `api-key` cho người submit có `secret.write`, `DISPATCH_TASK` mang `credentialInjection = env`, và key đặt vào môi trường worker như cách cũ (mục 08 §9). Daemon tiêm theo đúng `credentialInjection` của command, không tự chọn.
- **Token git** (node dùng chung): lấy trước clone, chỉ nằm trong credential helper của tiến trình git ngoài sandbox, bỏ ngay khi clone xong (08 §9a).

Daemon giữ key `api-key` trong bộ nhớ tới khi worker thoát. Lý do: relay cần nó, và redact chính xác theo giá trị (mục 08 §9, lớp 1) cần chính giá trị đó, để lọc event, log và artifact văn bản của execution trước khi ghi spool. Giá trị không bao giờ ra đĩa; bộ nhớ được ghi đè khi worker thoát.

Lấy secret thất bại: không spawn, `EXECUTION_FAILED` với `worker.spawn_failed` (`reason = secret`).

### 9.3 Áp hồ sơ cô lập lúc spawn

Luật của từng hồ sơ ở mục 08 §6; mục này chỉ chốt cơ chế:
- **`process` trên Linux**: daemon dựng namespace, Landlock, seccomp, `no_new_privs`, rlimit (và cgroup nếu có) trong tiến trình con giữa fork và exec `wb-worker`. (Bổ sung 2026-12-24, ADR-0029: tiến trình con đó là chính binary `wb-daemon` ở một chế độ nội bộ, đơn luồng, chỉ exec `wb-worker` nằm cạnh nó. Chế độ này từ chối root, ánh xạ uid về chính nó, bắt đầu từ môi trường rỗng, đóng mọi descriptor trên 2, gọi `setsid`; tham số không chứa secret; thiếu một mount bắt buộc là lỗi. Nó đặt bộ lọc seccomp ngay trước `exec`; worker đặt lại cùng bộ lọc đó, `no_new_privs` và `PR_SET_DUMPABLE = 0` ngay đầu `main`.) Worker là tiến trình đầu của pid namespace riêng, nên kill worker kéo theo mọi tiến trình trong namespace.
- **`process` trên macOS** (chỉ dùng nếu PM mở hồ sơ này cho `api-key`; hiện daemon không báo nó, 08 §7): daemon sinh profile SBPL vào `sandbox/<worker_id>/` rồi exec `/usr/bin/sandbox-exec -f <profile> <đường dẫn tuyệt đối wb-worker> run`. Process group riêng (`setsid`). Tiến trình tự tách khỏi cây sống sót sau kill process group (S-07, đã xác nhận); sau mỗi lần kill, daemon quét thêm theo dấu riêng của attempt trong env (`WB_WORKER_ID` của worker; `WB_OUTPUT_DIR`, đường dẫn riêng của attempt, mà tiến trình agent và con của nó thừa hưởng, mục 03 §11.2) và `lsof +D <workspace>` (heuristic, mục 08 §6.2, §16). `ps` không dùng được bên trong sandbox (binary setuid); daemon quét từ ngoài sandbox.
- **`container`**: daemon tạo container qua `bollard` từ image của adapter (ghim theo digest, mục 08 §6.4), mount workspace, gắn nhãn `wb.node_id`, `wb.boot_id`, `wb.worker_id`, `wb.execution_id`, attach stdin và stdout làm IPC. Container chỉ bị xoá sau khi daemon đọc được mã thoát.
- Không dựng được đủ hồ sơ đã yêu cầu: không spawn, `EXECUTION_FAILED` với `sandbox.setup_failed`, và daemon bỏ hồ sơ đó khỏi capability tới lần kiểm sau (fail closed).
- Bổ sung 2026-12-25 (WB-010 phần C), `process` trên Linux: launcher gồm hai tiến trình. Tiến trình ngoài tạo namespace và chỉ chờ; tiến trình trong là tiến trình số 1 của pid namespace, dựng mount, giới hạn, Landlock, bộ lọc, rồi exec `wb-worker`. Tiến trình ngoài chết thì tiến trình số 1 chết theo, và kernel kill phần còn lại. Launcher lỗi thì thoát mã 71 (mục 11). Daemon nhận ra worker qua tham số `--id`, không qua `WB_WORKER_ID`: môi trường của worker không đọc được vì nó không dumpable (đã đo). Thứ tự từng bước: `docs/specs/WB-010-tasks-c.md` mục 1.
- Bổ sung 2026-12-25 (WB-010 phần D, trạng thái ở `docs/specs/WB-010.md`), `container`:
  - Daemon không gọi runtime từ thread của attempt. Nó chạy chính binary của mình ở chế độ nội bộ `container-launcher`. Tiến trình con này tạo container, so câu trả lời của `inspect` với yêu cầu, attach, rồi mới start. Mọi trường trong danh sách ở `docs/specs/WB-010-tasks-d.md` 1.2 đều được so; sai, hoặc thiếu ở chỗ phải có, thì không start. Danh sách gồm cả `Runtime` và `CgroupParent`, chỉ nhận giá trị đã đo: `runc` và rỗng trên Docker, `oci` và `user.slice` trên podman. `Runtime` chỉ nêu đúng tên runtime trên Docker: podman được cho là luôn trả `oci`, dù cấu hình runtime OCI nào (khớp với kết quả đo, chưa kiểm trong mã nguồn podman). Vì vậy trên podman, một runtime OCI khác không bị phát hiện ở bước này; tự kiểm của worker kiểm những gì thật sự có hiệu lực. Trường mà thư viện client không biết thì daemon không thấy.
  - Sau khi start, podman thêm biến `HOSTNAME` và hai ulimit `NOFILE`, `NPROC`; `container=podman` có từ lúc tạo (đã đo, run 51716298245). Việc so diễn ra trước khi start nên không bị ảnh hưởng.
  - Hạn chờ `Hello` của container là 80 s: 10 s như `process`, cộng bảy lời gọi runtime, mỗi lời gọi tối đa 10 s.
  - "Ghim theo digest" ở trên được đọc là id của image (SHA-256 trên nội dung); PM đã xác nhận cách đọc này (R-2, "Duyệt lần 48", 2026-12-25). Image được dựng tại node và không publish, nên không có digest của registry. Daemon không bao giờ pull.
  - Mã thoát của chế độ này: 71 khi không dựng được, 72 khi mất kết nối tới runtime trước khi biết kết quả, 70 khi container tự thoát bằng 71 hoặc 72. Với 72, daemon hỏi trạng thái, kill container nếu còn chạy và ghi `worker.crashed` (`exit`) khi không có event kết thúc; hồ sơ không bị bỏ.
  - Với 71, `workerSpawned` chỉ là `false` khi container chưa từng chạy hoặc không tồn tại.
  - Chi tiết: `docs/specs/WB-010-tasks-d.md` 1.2 và 1.3.
- Môi trường của worker dựng từ rỗng theo mục 08 §6 (`PATH`, `HOME`, `TMPDIR`, biến proxy, base URL của relay credential và giá trị giữ chỗ khi `api-key`, `WB_*`).

### 9.4 Worker tự kiểm sandbox

Trước `validate`, worker thử vài thao tác phải bị chặn: ghi một đường dẫn ngoài workspace do daemon chỉ định trong `Start`, và mở kết nối TCP thẳng tới một IP công khai không qua proxy. Thao tác nào thành công thì worker thoát mã 30, không phát event; daemon phát `EXECUTION_FAILED` với `sandbox.setup_failed` (`reason = self_check`) và bỏ hồ sơ đó khỏi capability. Đây là tripwire rẻ, không phải bằng chứng: máy không có mạng sẽ qua phép thử mạng dù sandbox hỏng.

**Bổ sung 2026-12-24 (ADR-0029 điểm 5, rà soát bảo mật; làm ở phần C của WB-010).** Trên Linux tự kiểm còn xác nhận:
- `/proc/self/status`: `NoNewPrivs` bằng 1, `Seccomp` bằng 2, năm tập capability rỗng; dumpable bằng 0;
- `ptrace`, `unshare` và mở socket netlink trả `EPERM`, đúng mã lỗi bộ lọc của ta đặt (`clone3` trả `ENOSYS` nên không dùng để thử);
- riêng `process`: chỉ có giao diện loopback, đọc từ `/proc/self/net/dev`.

Tự kiểm chạy lúc daemon khởi động cho từng hồ sơ, gồm cả `container`, và trong mỗi worker trước khi agent chạy. Trượt thì bỏ hồ sơ đó khỏi capability.

**Bổ sung 2026-12-25 (WB-010 phần C).** Worker kiểm hash của snapshot trước khi tự kiểm, vì các mục `filesystem.deny` lấy từ snapshot. Trên Linux tự kiểm còn xác nhận:
- số bộ lọc seccomp tăng đúng ba khi worker cài bộ lọc của mình;
- riêng `process`: bộ lọc của launcher đã có trước đó, worker là pid 1, tín hiệu chết theo cha là SIGKILL;
- mỗi chỗ bị `filesystem.deny` che trả đúng `EACCES` khi mở; "không tồn tại" cũng là trượt.

Trước khi chạy worker, daemon chứng minh từ ngoài sandbox rằng đường dẫn thử ghi được và địa chỉ thử nối được; không có bước này thì việc bị chặn không nói lên gì.

**Bổ sung 2026-12-25 (WB-010 phần D, trạng thái ở `docs/specs/WB-010.md`).** Trong `container`, tự kiểm bỏ các mục cần launcher của ta (bộ lọc của launcher, tín hiệu chết theo cha) và còn xác nhận:
- đã có ít nhất một bộ lọc seccomp trước bộ lọc của worker;
- không tạo được file trong `/usr`, `/var/tmp`, `/run`, `/run/lock`, `/dev/shm`, `/dev/mqueue`; tạo được trong `/tmp`;
- mọi mount nằm trong một danh sách cố định; `/var/tmp`, `/dev/mqueue` và chỗ che `repo-agent-config/` là mount chỉ đọc, và chỗ che trả đúng `EACCES`;
- các chỗ runtime phải che trong `/proc` và `/sys` là mount; file cấu hình chỉ đọc trong `home/` là mount chỉ đọc;
- giới hạn core đúng bằng 1 và cỡ file không vượt yêu cầu. Worker tự đặt hai giới hạn này, vì podman bỏ qua `Ulimits` mà không báo (đã đo).

**Đích thử (WB-010, 10-T-4).** Đường dẫn ở `IpcStart.sandboxCheckPaths`, địa chỉ ở `IpcStart.sandboxCheckAddress` (IP literal và cổng, không phân giải tên). Thiếu một trong hai: mã 30.

### 9.5 Egress proxy

- Vị trí: module `egress_proxy` trong tiến trình `wb-daemon`, ngoài sandbox. Không phải tiến trình riêng: một tiến trình riêng thêm việc giám sát mà không thêm ranh giới (cùng user với daemon).
- Daemon mở một listener riêng cho mỗi execution trước khi spawn, đóng khi worker thoát. Transport của listener theo hồ sơ (Unix socket trong `run/` cùng relay trong worker, hoặc cổng loopback): mục 08 §6, §8 chốt.
- Allowlist lấy từ snapshot của execution. Proxy đếm denial; đạt `limits.maxPolicyDenials` thì daemon huỷ execution với `policy.violation` (mục 08 §5). Mỗi denial ghi log có `executionId`, `correlationId`, và phát `EXECUTION_PROGRESS kind = policy.denied` trên stream của daemon (gộp, tối đa một event mỗi 10 s mỗi execution).
- Bổ sung 2026-12-25 (WB-010 phần C): module tên là `egress`. Mỗi execution tối đa 64 kết nối, phần đầu request tối đa 16 KiB, tối đa 10 s cho phần đầu, phân giải tên và kết nối. Kết nối được phép ghi một dòng log khi kết thúc, kèm số byte hai chiều (08 §8). `upstream_proxy` ở dòng dưới chưa làm.
- Upstream: `upstream_proxy` trong cấu hình daemon (proxy công ty, mục 01 §9.2) nếu có.
- Relay credential (chế độ `api-key` khi `credentialInjection = relay`, ADR-0016): listener thứ hai của cùng module cho execution, nhận HTTP thường từ sandbox, gắn header xác thực thật, mở TLS tới nhà cung cấp, theo đúng tám luật của ADR-0016 điểm 3 (upstream cố định, allowlist header, method và path chính xác, không theo redirect, parse rồi serialise lại, giá trị giữ chỗ ngẫu nhiên mỗi execution, không log header hay body, bỏ host nhà cung cấp khỏi `CONNECT`). Ở chế độ này daemon bỏ host của nhà cung cấp mô hình khỏi allowlist `CONNECT`, kể cả khi `network.allow` của snapshot chứa nó (mục 08 §8).

## 10. Spool

- **Cấu trúc**: mỗi stream một thư mục `spool/<stream_id>/`, file segment append-only. Mỗi bản ghi: độ dài, CRC32, `PlatformEvent` protobuf. Segment tối đa 16 MiB. File `meta` của stream giữ loại stream, `worker_id`, seq cuối đã ghi và seq đã ack; file này còn khi mọi segment đã bị xoá, nên `finalWorkerSeq` luôn tính được (mục 11, 14.4). Bản ghi cuối hỏng CRC sau mất điện bị cắt bỏ; seq cuối là bản ghi hợp lệ cuối cùng.
- **Định dạng byte** (chốt 2026-12-22, WB-008): tên segment là seq đầu tiên viết 20 chữ số cộng `.seg`. Bản ghi: `len` u32 little-endian, `crc` u32 little-endian, rồi `len` byte protobuf. `crc` là CRC-32 (IEEE) tính trên 4 byte `len` rồi payload; `len` trên 65536 là hỏng. `meta` là JSON `{"kind", "workerId", "lastSeq", "ackedSeq"}`, thay bằng rename khi có ack và trước khi xoá segment; khi mở, `lastSeq` là giá trị lớn hơn giữa `meta` và bản ghi hợp lệ cuối. Bản ghi hỏng không nằm ở cuối segment cuối thì không cắt: gửi các bản ghi trước nó, giữ thư mục, ghi log lỗi và báo `degraded`.
- **Bổ sung 2026-12-23 (WB-008 phần D, thiết kế ở `docs/specs/WB-008-tasks.md` 2.14 và 2.18):** stream daemon không có file `meta`; thư mục không có `meta` là stream daemon. Seq đã ack nằm trong bộ nhớ; sau khi khởi động lại, nó là seq đầu của segment cũ nhất trừ 1, nên nhiều nhất một segment mỗi stream được gửi lại và bị control plane bỏ qua vì trùng. `meta` cho stream worker, fsync theo 50 ms, và 16 MiB giữ riêng làm ở M3. Mỗi phiên chỉ có một `EventBatch` chưa được trả lời, nên cửa sổ gửi bên dưới luôn được giữ.
- **Redact trước khi ghi đĩa**: daemon redact (mục 08 §9) trước khi ghi spool. Không có bản chưa redact nào trên đĩa của node.
- **Điểm "đã giao cho daemon"**: event được coi là đã giao khi bản ghi của nó đã fsync. Daemon fsync theo lô (tối đa 50 ms hoặc 64 event). Event kết thúc (`EXECUTION_COMPLETED`, `_FAILED`, `_CANCELLED`) được fsync ngay, trước khi daemon xử lý mã thoát của worker. Dữ liệu worker đã ghi vào pipe vẫn còn trong pipe sau khi worker chết: khi worker thoát, daemon đọc stdout tới EOF và spool mọi frame còn lại trước khi tính `finalWorkerSeq` (mục 11). Chỉ event worker chưa kịp ghi vào pipe mới mất khi worker crash; daemon luôn phát `EXECUTION_FAILED` khi không có event kết thúc (ADR-0005 điểm 3).
- **Chuyển lên và xoá**: daemon gửi theo thứ tự seq của từng stream; control plane ack seq liên tục cao nhất; daemon xoá segment khi mọi bản ghi trong đó đã được ack. Stream đã ack hết và đã có event kết thúc (hoặc là stream daemon của `boot_id` cũ) thì xoá thư mục.
- **Đầy**: mặc định trần 1 GiB (cấu hình daemon). Trên 80%: health `degraded` (`spool_high`), capacity 0. Đạt 100%: daemon ngừng đọc pipe của worker, nên worker và agent bị chặn khi ghi (backpressure); daemon không bao giờ bỏ event để lấy chỗ. 16 MiB được giữ riêng cho stream của daemon để event crash và kết thúc vẫn ghi được. Backpressure kéo dài quá `spool.stall_timeout` (mặc định 10 phút, theo yêu cầu của mục 09) thì daemon kill worker đang bị chặn và phát `EXECUTION_FAILED` với `spool.full`.
- **Bổ sung 2026-12-24 (WB-010 phần B, `docs/specs/WB-010-tasks.md` 10.3 và 10.5):** hai phía được kiểm riêng. Worker còn sống chỉ ghi khi tổng mọi stream nằm trong trần trừ phần giữ riêng (1/64 trần, tức 16 MiB của 1 GiB). Daemon ghi khi riêng byte của các stream daemon nằm trong trần; byte của worker không bao giờ tính cho daemon. Phần còn lại của worker đã chết luôn được ghi, kể cả trên trần. Vì vậy 1 GiB không phải giới hạn đĩa tuyệt đối: giới hạn cứng là trần (daemon) cộng trần trừ phần giữ riêng cộng `max_workers` × 4,3 MiB (worker), khoảng 2 036 MiB với một worker; bình thường chỉ vượt trần rất ít, vì trên 80% daemon không nhận việc mới. Khi khởi động mà không còn chỗ để ghi event của worker cũ, daemon không chờ: nó vẫn kết nối để gửi bớt spool, giữ attempt đó mở và thử lại mỗi 60 s (nới thứ tự ở mục 14.1 và 15).
- **Bỏ có chủ đích**: chỉ khi control plane báo stream worker đã bị fencing (`Fenced`, ADR-0005 điểm 6) hoặc bị từ chối (`Rejected`, ADR-0015). Daemon kill worker nếu còn sống, xoá phần chưa ack của stream đó và ghi `EVENTS_DISCARDED` (`streamId`, `fromSeq`, `toSeq`, `reason` = `fenced` hoặc `rejected`) vào stream của daemon. Với `Rejected` (không phải `Fenced`), daemon ghi tiếp `EXECUTION_FAILED` (`reason = rejected`, mã do lý do của `Rejected` quyết: `limit.output` cho quota, `policy.violation` cho lý do khác, kèm `finalWorkerSeq`) trên stream của daemon, kể cả khi phần bị bỏ có event kết thúc (06 §5, ADR-0015 điểm 10). `Rejected` trên stream daemon có hai lý do: `stream_owner` (lỗi phần mềm của daemon; daemon ghi log lỗi, không bỏ gì) và `stream_quota` cho stream của boot cũ vượt quota boot (daemon giữ spool và gửi lại ở phiên sau, 06 §5.1). Event bị từ chối vì lý do khác trên stream daemon được control plane lưu thành placeholder và ack (06 §5), nên stream daemon không bao giờ kẹt.
- **Gửi lại**: control plane có thể gửi `StreamRewind` cho một stream (mục 06 §5). Vì daemon chỉ xoá tới mức đã ack, phần cần gửi lại luôn còn trong spool.
- **Cửa sổ gửi**: daemon giữ tối đa `maxInFlightEvents` (từ `Welcome`) event đã gửi mà chưa ack trên mỗi phiên, gồm mọi stream. Control plane chậm thì daemon chỉ chờ ack; không bỏ gì (06 §5.1). `Heartbeat` không tính vào cửa sổ.
- **Spool của `boot_id` cũ**: giữ và phát lại như mọi stream sau khi nối lại; không xoá khi khởi động.

## 11. Mã thoát của worker và mã lỗi của tầng thực thi

| Mã thoát | Nghĩa | Worker đã phát event kết thúc? |
|---|---|---|
| 0 | Completed | có, `EXECUTION_COMPLETED` |
| 10 | Failed, lỗi đã chuẩn hoá (mục 03 §9) | có, `EXECUTION_FAILED` |
| 11 | Cancelled | có, `EXECUTION_CANCELLED` |
| 12 | `validate` thất bại | có, `EXECUTION_FAILED` (`input.invalid` hoặc `policy.unsupported`) |
| 20 | Mất IPC (EOF trên stdin: daemon đã chết) | không chắc |
| 30 | Tự kiểm sandbox thất bại (mục 9.4) | không |
| 31 | Lệch `ipc_version` hoặc frame sai | không |
| 70 | Lỗi nội bộ, panic | không chắc |
| 71 | Launcher không dựng được sandbox, gồm mọi lỗi của chế độ launcher, kể cả panic (thêm 2026-12-25, WB-010 phần C). Worker không bao giờ dùng mã này; daemon ghi `sandbox.setup_failed` (`setup`), `workerSpawned = false` | không |

Khi worker thoát, daemon đọc stdout của worker tới EOF và spool mọi frame còn lại, rồi mới ghi `WORKER_EXITED` (`workerId`, `exitCode`, `signal`, thời lượng, usage do daemon đo, `finalWorkerSeq` = seq cuối của stream worker đã spool sau khi rút cạn pipe) lên stream của mình (mục 06 §4). Nếu một tiến trình con giữ đầu ghi của pipe nên không có EOF, daemon kill phần còn lại của sandbox trước khi đọc tiếp. Rồi daemon đối chiếu mã thoát với event kết thúc trên stream của worker tính tới `finalWorkerSeq`:

| Tình huống | Daemon làm thêm |
|---|---|
| Stream worker đã nhận `Rejected` (mục 10) | Bỏ qua đối chiếu dưới đây: daemon đã phát `EXECUTION_FAILED (reason = rejected)` ngay sau `Rejected`, nên không phát thêm `worker.crashed` hay event nào khác cho execution; chỉ ghi `WORKER_EXITED` |
| Có event kết thúc, mã thoát khớp | Không gì |
| Có event kết thúc, mã thoát không khớp hoặc bị tín hiệu | Giữ event kết thúc của worker làm kết quả; ghi log chênh lệch; không phát event mới. Lý do: event là báo cáo đã lưu; việc thoát sau đó không đổi kết quả |
| Không có event kết thúc, mã 0 | `EXECUTION_FAILED` với `worker.crashed` (`reason = exit_without_result`) |
| Không có event kết thúc, mã 30 | `EXECUTION_FAILED` với `sandbox.setup_failed` (`reason = self_check`) |
| Không có event kết thúc, mã khác hoặc bị tín hiệu | `EXECUTION_FAILED` với `worker.crashed` (`reason = exit` hoặc `signal`) |

Bổ sung 2026-12-24 (WB-010 phần B), thành công mà thiếu bằng chứng: daemon chỉ ghi `EXECUTION_COMPLETED` của worker vào spool khi `result.json` và `transcript.ndjson` đã được khai báo và đã chép xong. Thiếu một file: daemon giữ lại event đó (không vào spool, không tính vào `finalWorkerSeq`) và ghi `EXECUTION_FAILED` với `evidence.missing` (`reason = result_missing` hoặc `transcript_missing`, `workerSpawned = true`). Run hỏng hoặc bị huỷ thì giữ event của worker, chỉ ghi log. Vì vậy `EXECUTION_COMPLETED` là ngoại lệ của luật "event kết thúc được fsync ngay" ở mục 10: nó được ghi sau khi worker thoát và hai file đã chép. Daemon chết trong khoảng đó thì attempt được ghi là `worker.orphaned`.

Bổ sung 2026-12-24 (WB-010 phần B), spool đầy khi worker đã chết: trần chỉ ràng buộc worker đang sống. Phần còn lại của worker đã chết luôn được ghi, kể cả vượt trần, và không lấy vào 16 MiB giữ riêng cho stream của daemon. Từ lúc worker chết, daemon nhận tối đa 64 event đang giữ cộng 256 KiB từ pipe; nhiều hơn là `worker.crashed` (`protocol`). Stream của daemon còn chỗ khi riêng byte của các stream daemon còn trong trần (sửa cùng ngày, xem mục 10); ngưỡng 80% đếm tất cả. Chỉ khi đĩa thật sự hết chỗ thì stream mới bị cắt: nó dừng ở event cuối đã ghi (`finalWorkerSeq`), daemon vẫn đọc và kiểm phần không ghi được. Nếu vì vậy thiếu event kết thúc: `spool.full` (`stall`), hoặc mã của `EXECUTION_FAILED` bị mất. Mọi `EXECUTION_FAILED` của daemon sau khi cắt ghi trong `message`: `worker stream cut after <seq cuối đã ghi> of <seq cuối đã đọc>`. Lỗi ghi khác "hết chỗ" làm daemon thoát mã 1; lần khởi động sau đối soát theo mục 15.

Bổ sung 2026-12-24 (WB-010 phần B), dừng daemon: mọi đường thoát của `run` đều dừng worker bằng `Cancel(node_shutdown)`. Lúc dừng, ân hạn không quá 30 s và hạn kill không quá 15 s dù command cho nhiều hơn; cả việc dừng không quá 60 s, phần còn dở để lần khởi động sau xử lý. `node.shutdown` có thêm `reason = stopped` khi daemon dừng mà node không bị vô hiệu. Lúc dừng chỉ xoá `run/`; phần còn lại của workspace do thread dọn của lần khởi động sau xoá (mục 14.1). Khi daemon tự kết thúc vì node bị vô hiệu hoặc phải enroll lại, nó dọn thêm một lượt tối đa 30 s trước khi thoát.

`EXECUTION_FAILED` của daemon mang `workerSpawned`, `finalWorkerSeq`, `exitCode`, `signal`, và `causationId` bằng `eventId` của `WORKER_EXITED` (mục 06 §4).

`workerSpawned` nghĩa là "tiến trình agent có thể đã chạy", vì đó là thứ có side effect. Giá trị:
- `false` khi chưa exec worker (mục 8.1, 9), và khi worker thoát mã 30 hoặc 31 (chưa tới `validate`, chưa spawn agent). Mã 71 của launcher cũng vậy (bổ sung 2026-12-25): `WORKER_STARTED` đã được ghi lúc spawn launcher, trước `Hello`, rồi mới tới `WORKER_EXITED` và `EXECUTION_FAILED`.
- `true` với mọi trường hợp khác, kể cả crash không rõ thời điểm. Mã 12 có event kết thúc của worker nên không cần trường này.
- Không suy luận từ event: daemon không biết chắc agent đã spawn hay chưa nếu worker crash giữa chừng, nên chọn giá trị an toàn.

Mã lỗi của tầng thực thi dùng đúng tên trong bảng mã của `09-error-handling-observability.md` mục 1 (lớp retry và hàng của bảng lỗi ở đó). Chi tiết phân biệt nằm ở trường `reason` của payload, không thêm mã:

| Mã | `reason` | Khi nào | Ai phát |
|---|---|---|---|
| `worker.crashed` | `exit`, `signal` | worker thoát bất thường khi daemon đang sống | daemon |
| | `exit_without_result` | worker thoát 0 mà không có event kết thúc | daemon |
| | `protocol` | worker vi phạm IPC (mục 4.3) | daemon |
| | `hung` | worker không thoát sau hạn kill (mục 12, 15) | daemon |
| | `watchdog` | watchdog không đọc được tiến trình của attempt ba lần liền, nên daemon kill (mục 08 §5; chỉ Linux, khi không có cgroup; thêm 2026-12-25, WB-010 phần C). `workerSpawned = true` | daemon |
| `worker.spawn_failed` | `workspace`, `secret`, `daemon_restart` | lỗi trước khi spawn (mục 8.1, 9); luôn `workerSpawned = false` | daemon |
| `sandbox.setup_failed` | `setup`, `self_check` | không dựng được hồ sơ, hoặc tripwire mục 9.4 | daemon |
| `worker.orphaned` | `daemon_restart` | worker của `boot_id` cũ (mục 14.4, 15) | daemon |
| `spool.full` | `stall` | spool đầy và backpressure kéo dài quá `spool.stall_timeout` (mục 10) | daemon |
| `limit.wall_clock`, `limit.memory`, `limit.processes`, `limit.output` | | đồng hồ và watchdog của daemon (mục 08 §5) | daemon |
| `limit.output`, `policy.violation` | `rejected` | control plane trả `Rejected` cho stream worker (mục 10; `limit.output` khi lý do là quota của attempt) | daemon |
| `node.shutdown` | `drain_timeout`, `disabled`, `stopped` | daemon drain hết hạn, node bị vô hiệu, hoặc daemon dừng (mục 6, 14.2) | worker runtime; daemon nếu worker không kịp |

`node.shutdown` có trong bảng của mục 09 §1: lớp `infrastructure`, retry có (người dùng không huỷ).

## 12. Huỷ, dừng và hạn kill

**`CANCEL_EXECUTION`** (fence phải khớp, nếu không thì bỏ qua và ghi log):
- Chưa spawn (đang chuẩn bị workspace): dừng chuẩn bị, dọn, phát `EXECUTION_CANCELLED` trên stream của daemon.
- Đang chạy: gửi `Cancel(reason, grace_ms, kill_grace_ms)` qua IPC, chép `graceMs`, `killGraceMs` và `reason` (`user` hoặc `timeout`) từ command. Worker gọi `adapter.cancel` (thang leo thang ở mục 03 §8: tín hiệu huỷ của giao thức, chờ `grace_ms`; SIGTERM, chờ `kill_grace_ms / 3`; SIGKILL), rồi tự phát event kết thúc: `user` thì `EXECUTION_CANCELLED`, thoát 11; `timeout` thì `EXECUTION_FAILED` với `limit.wall_clock`, thoát 10. Agent bỏ qua SIGINT vẫn kết thúc qua đường này, không cần daemon.
- Worker chưa thoát sau `grace_ms + kill_grace_ms` (worker treo, không tự leo thang được): daemon kill cả sandbox của worker (Linux: tiến trình đầu của pid namespace hoặc `cgroup.kill`; macOS: process group cộng quét cây con, rồi quét survivor theo dấu env và `lsof +D` như mục 9.3; container: kill container). Ghi `WORKER_EXITED`; nếu stream worker không có event kết thúc: `EXECUTION_CANCELLED` của daemon (khi `reason = user`) hoặc `EXECUTION_FAILED` `limit.wall_clock` (khi `reason = timeout`), kèm `finalWorkerSeq` (mục 06 §4). Ba mốc dùng thống nhất ở mọi mục (05 §5, 09 §2, §4, AT-15): worker gửi SIGKILL cho agent ở `grace + kill_grace / 3`; daemon kill sandbox ở `grace + kill_grace`; timer `cancel_grace` của control plane ở `grace + kill_grace + lease`. Mặc định (grace 30 s, kill_grace 15 s, lease 45 s): SIGTERM 30 s, SIGKILL 35 s, daemon kill 45 s, timer 90 s. Cấu hình test (10 §7.1; grace 3 s, kill_grace 3 s, lease 3 s): SIGTERM 3 s, SIGKILL 4 s, daemon kill 6 s, timer 9 s.
- Execution không có trên node hoặc đã xong: không làm gì, ghi `commands.log`.

**Hết hạn thời gian** (ba lớp, theo thứ tự): worker tự huỷ ở `timeout_ms` (mục 03 §8, `limit.wall_clock`); control plane gửi `CANCEL_EXECUTION (reason = timeout)` ở `timeout_ms + lease` (timer `execution_timeout`, 05 §10); daemon giữ đồng hồ cứng riêng ngoài sandbox ở `limits.wallClockSeconds + leaseMs + graceMs + killGraceMs` (các giá trị lấy từ `DISPATCH_TASK`), lớp cuối khi cả worker và control plane không dừng được (ví dụ node mất kết nối). Quá mốc đó daemon kill như trên và phát `EXECUTION_FAILED` với `limit.wall_clock` nếu worker chưa phát event kết thúc.

**`STOP_WORKER`** (D-08; `reason` = `fenced`, `orphaned` hoặc `cancel_unconfirmed`, mục 06): kill ngay (SIGTERM, 5 s, rồi SIGKILL; container: stop 5 s), không gửi `Cancel` có ân hạn, ghi `WORKER_EXITED`, rồi dọn workspace.

**Cách kill ở phần B của WB-010** (bổ sung 2026-12-24, khi chưa có sandbox; chi tiết ở `docs/specs/WB-010-tasks.md` 10.6): SIGKILL gửi tới từng pid, không gửi cho process group. Daemon nhìn bảng tiến trình trước (tối đa 1 s) và nhớ các tiến trình của attempt, rồi kill worker trong mọi trường hợp, rồi kill phần còn lại của cây. Dấu nhận biết là `WB_OUTPUT_DIR`; chưa dùng `WB_WORKER_ID` và `lsof +D` của mục 9.3. Phần C xem lại cho Linux; trên macOS việc đó thuộc ticket mở hồ sơ macOS. (2026-12-25: cách của Linux ở mục 15, bổ sung phần C.)

**Dọn workspace** (mọi đường): chỉ sau khi mọi tiến trình của sandbox đã chết (Linux: pid namespace rỗng hoặc cgroup rỗng; macOS: quét cây con không còn tiến trình nào của process group; container: container đã dừng). Xoá đệ quy từ file descriptor của thư mục attempt (mục 5), không theo symlink ở bất kỳ cấp nào (`unlinkat` theo từng mục, không gọi xoá theo đường dẫn), và không vượt sang mount khác (mục 5); thư mục khác thiết bị được bỏ qua và ghi log. Trên macOS, tiến trình đã tự tách khỏi cây (spike S-07) có thể còn sống dù đã quét survivor theo mục 9.3: daemon không bao giờ theo link nên việc đua với tiến trình đó không làm daemon xoá hay đọc gì ngoài workspace. Với `fenced`: bỏ phần spool chưa ack của stream đó và ghi `EVENTS_DISCARDED` (mục 10); không phát event kết thúc cho execution, vì execution đã thuộc attempt khác.

## 13. Upload artifact qua daemon (Q-21, G-21)

Mục này sở hữu đường đi; mục 06 sở hữu RPC; mục 07 sở hữu kho và bảng `EvidenceArtifact`.

```mermaid
sequenceDiagram
  participant A as agent
  participant W as wb-worker
  participant D as wb-daemon
  participant S as wb-server
  A->>W: ghi file vào out/ (hoặc worker tự ghi result.json, transcript.ndjson)
  W->>W: redact file văn bản, tính SHA-256
  W->>D: EVIDENCE_CREATED (logicalPath, sha256, sizeBytes, mediaType)
  D->>D: spool event
  W->>D: EXECUTION_COMPLETED (daemon giữ trong bộ nhớ)
  W-->>D: thoát 0
  D->>D: kill cả cây, mở file từ fd của out/ không theo link, kiểm file thường và link count 1, chép từ fd ra artifacts/, băm bản chép
  D->>D: spool EXECUTION_COMPLETED khi result.json và transcript đã chép xong
  D->>S: UploadArtifact client-streaming, chunk 1 MiB (executionId, fence, workerId, logicalPath, sha256, ...)
  S->>S: kiểm node, worker và fence, băm lại, so sha256, lưu theo hash, evidence pending sang stored (mục 07)
  S-->>D: ArtifactReceipt
  D->>D: xoá bản cục bộ
```

Luật:
- **Kích hoạt**: event `EVIDENCE_CREATED` của worker (mục 06 §4) vừa là bản ghi bằng chứng vừa là tín hiệu upload cho daemon. Control plane tạo evidence ở `pending` khi ingest event, `stored` khi upload kiểm hash xong. Command `UPLOAD_ARTIFACT` không cài trong P0 (mục 06 §7.2).
- **Mở file an toàn ở daemon** (daemon chạy ngoài sandbox, agent điều khiển nội dung `out/`): daemon mở `logicalPath` tương đối từ file descriptor của `out/` đã giữ từ trước spawn (mục 5), không theo symlink ở bất kỳ cấp nào. Linux: `openat2` với `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS | RESOLVE_NO_XDEV`. macOS: duyệt từng thành phần bằng `openat(..., O_NOFOLLOW | O_DIRECTORY)` cho thư mục và `O_NOFOLLOW` cho thành phần cuối. Thành phần cuối luôn mở với `O_RDONLY | O_NONBLOCK | O_NOCTTY | O_NOFOLLOW | O_CLOEXEC`, để FIFO hay thiết bị do agent tạo không làm daemon treo ở `open`. Sau khi mở: `fstat` trên descriptor phải là file thường, link count bằng 1; sai thì đóng và từ chối. Chỉ sau đó daemon xoá cờ `O_NONBLOCK` (`fcntl`) rồi đọc. `O_NOFOLLOW` đơn lẻ chỉ chặn thành phần cuối, không đủ.
- **Kiểm ở daemon**: mỗi file tối đa 100 MiB (giới hạn giao thức, mục 06 §10); tổng mỗi execution trong `limits.maxArtifactBytes` của snapshot (mục 08 §3, mặc định 1 GiB). Sai thì không upload, ghi log; evidence ở control plane ở lại `pending` rồi hết hạn theo timer `evidence_wait` (mục 05). Worker không bị kill.
- **Chép ra ngoài sandbox sau khi mọi tiến trình của attempt đã chết, trước khi xoá workspace** (sửa 2026-12-24, WB-010 phần B; trước đây chép ngay khi thấy event, làm việc đọc pipe đứng chờ trong lúc đồng hồ kill vẫn chạy). `result.json` và transcript chép trước. Daemon chép nội dung từ descriptor đã mở vào `artifacts/<execution_id>/<tạm>`, băm trong lúc chép, rồi đặt tên theo hash. Daemon không bao giờ rename hay xoá file theo đường dẫn trong workspace. Lý do chép ra ngoài: sau đó agent không sửa được bản của daemon (băm và upload cùng một bản), và bản đó sống qua việc xoá workspace.
- **Redact**: worker redact file văn bản trước khi băm. Daemon kiểm lại bản chép bằng cùng luật (mục 08 §9). Nếu daemon vẫn phải sửa file, hash đổi: daemon upload với hash mới, kèm hash đã khai báo và `redacted: true`; control plane khớp evidence theo `(worker_instance_id, logical_path)` (07 §3.7). Trường hợp này là lỗi redact của worker, được đếm.
- **Thứ tự**: worker phát mọi `EVIDENCE_CREATED` của mình trước event kết thúc. `EVIDENCE_CREATED` của daemon (dưới đây) được miễn luật này: nó đi trên stream daemon, sau `WORKER_EXITED`. Worker không chờ upload: worker thoát ngay, daemon upload bất đồng bộ. Điều kiện "evidence bắt buộc đã `stored`" trước khi `WorkflowTask` Completed là T11 của mục 05.
- **Upload tới trước event**: daemon upload song song với việc gửi spool, nên upload có thể tới control plane trước khi `EVIDENCE_CREATED` của nó được ingest (mục 07 §8). Khi chưa có hàng evidence `pending` khớp `(worker_instance_id, logical_path)`, control plane trả lỗi retry được (gRPC `UNAVAILABLE`, lý do `evidence_not_ingested`); daemon thử lại theo backoff dưới đây. Trường hợp này không tính là upload thất bại và không tăng `upload_attempts`.
- **Retry**: upload lỗi thì thử lại với backoff, qua cả lần daemon khởi động lại (thư mục `artifacts/` bền). Upload luôn làm lại từ chunk đầu; P0 không có tiếp tục từ offset. Quá 7 ngày chưa upload được thì xoá và ghi log (source §4: "giữ artifact tạm và retry"). Đây là retry trong suốt ở tầng truyền tải, không phải attempt mới (mục 09 hàng 8).
- **Fence và node**: upload mang `workerId` và fence; control plane kiểm `workerId` đã gắn với node của phiên và với đúng (execution, fence) (ADR-0015), từ chối fence cũ (daemon xoá bản cục bộ) và từ chối cặp lạ (audit).

Kịch bản tham chiếu: worker luôn tạo `out/result.json` (Output) và `out/transcript.ndjson` (mục 03 §4); báo cáo của agent là file agent ghi vào `out/`. stderr của worker được daemon gom thành artifact của attempt, `logicalPath = _daemon/execution-log.jsonl` (mục 09 §6), ghi thẳng vào `artifacts/` ngoài sandbox (không qua `out/`). Sau `WORKER_EXITED`, daemon phát `EVIDENCE_CREATED` cho nó trên stream của daemon, mang `executionId`, `fence` và `workerId` của attempt (06 §4), rồi upload theo cùng đường. Control plane chỉ nhận `EVIDENCE_CREATED` của daemon với tiền tố `_daemon/` và `workerId` gắn với node và cùng cặp (06 §5 bước 4a).

## 14. Trình tự khởi động, tắt và sự cố

### 14.1 Khởi động daemon

```mermaid
sequenceDiagram
  participant D as wb-daemon run
  participant OS as OS / container runtime
  participant S as wb-server
  D->>D: từ chối nếu là root, đọc identity/, kiểm hạn chứng chỉ
  D->>D: sinh boot_id, mở spool, nạp commands.log
  D->>OS: đối soát worker mồ côi (mục 15)
  D->>D: xử lý DISPATCH_TASK chưa closed (mục 8.1)
  D->>D: mỗi worker cũ: WORKER_EXITED (finalWorkerSeq lấy từ spool), EXECUTION_FAILED worker.orphaned nếu chưa có event kết thúc
  D->>D: dọn workspace cũ (giữ artifacts/)
  D->>D: kiểm hồ sơ cô lập, chạy wb-worker --capabilities
  D->>S: kết nối (backoff), handshake
  S-->>D: mức ack, execution phải dừng, serverTime, trần backoff
  D->>S: phát lại spool, tiếp tục upload artifacts/
  D->>D: vòng heartbeat, nhận command
```

Bổ sung 2026-12-24 (WB-010 phần B, `docs/specs/WB-010-tasks.md` 10.3): bước "dọn workspace cũ" không còn đứng trước kết nối. Lúc khởi động daemon chỉ xoá `run/` (chứa prompt) của các attempt được đối soát; phần còn lại do một thread riêng xoá sau đó, mỗi lượt tối đa 30 s, lặp lại sau 60 s. Lý do: một workspace lớn hoặc không xoá được không được làm node chậm kết nối. Ngoại lệ: đĩa đầy (mục 8.1). `wb-worker --capabilities` chạy song song với việc kết nối, không đứng trước nó; kết quả tới sau thì đi trong một `CapabilityReport`.

### 14.2 Tắt có kế hoạch (drain)

Mục 01 §10 dùng drain khi nâng cấp; ngữ nghĩa ở đây:
1. SIGTERM: health `draining`, capacity 0 ở heartbeat kế tiếp; `DISPATCH_TASK` mới bị từ chối với `capacity`.
2. Chờ worker đang chạy kết thúc tới `drain_timeout` (cấu hình daemon, mặc định đề xuất 30 phút; `0` = chờ mãi).
3. Hết hạn: gửi `Cancel(node_shutdown)`. Worker phát `EXECUTION_FAILED` với `node.shutdown` (không phải Cancelled: người dùng không huỷ, nên orchestrator được retry theo policy). Rồi kill theo mục 12.
4. Fsync spool, cố gửi phần còn lại tối đa 10 s, đóng stream, thoát 0. Spool và `artifacts/` giữ cho lần chạy sau.
5. Bổ sung 2026-12-26 (WB-012 phần A, chưa dựng): trong 60 s dành cho việc dừng, sau khi đã chép evidence sang `artifacts/`, daemon xoá `run/`, `home/`, `tmp/` và `out/` của các attempt vừa dừng, vì chúng có thể chứa output chưa redact. Bản sao `repo/` để lại cho lần khởi động sau. Thư mục không xoá kịp cũng để lại, có dòng log.

### 14.3 Worker crash (AC-11)

```mermaid
sequenceDiagram
  participant W as wb-worker
  participant D as wb-daemon
  participant S as wb-server
  W--xD: thoát bất thường (tín hiệu hoặc mã khác)
  D->>D: đọc mã thoát, rút stdout tới EOF, kiểm spool: không có event kết thúc
  D->>D: kill phần còn lại của sandbox, đóng listener proxy
  D->>D: ghi WORKER_EXITED (finalWorkerSeq), rồi EXECUTION_FAILED worker.crashed vào stream daemon (fsync)
  D->>S: chuyển event
  D->>D: dọn workspace (artifacts đã khai báo vẫn upload), trả suất capacity
  S->>S: orchestrator áp retry policy (mục 05, 09), có thể giao attempt mới với fence mới
```

Tiến trình agent crash mà worker sống: không phải worker crash. Adapter chuẩn hoá thành `framework.crashed`, worker phát `EXECUTION_FAILED` và thoát 10 (mục 03 §9).

### 14.4 Daemon crash hoặc node mất điện

Quyết định (ADR-0009, proposed; PM cần xác nhận hệ quả, ĐX-02 trong `00-gaps.md`): **worker chết theo daemon**, daemon không nhận nuôi lại worker cũ.
- Worker thấy EOF trên stdin, gọi `cancel` cho adapter với ân hạn ngắn, cố phát event kết thúc (sẽ mất vì không còn người đọc), thoát 20. Container: có EOF khi `StdinOnce = true` (mục 4.1, SP-08); daemon mới dọn theo nhãn (mục 15) là đường bảo đảm.
- Linux, lớp thêm: daemon spawn mọi worker từ một thread chuyên dụng sống suốt đời daemon (không phải thread blocking của tokio, thread này có thể thoát khi rảnh) và đặt `PR_SET_PDEATHSIG = SIGKILL` trong tiến trình con. prctl(2) gửi tín hiệu khi THREAD đã tạo con chết, nên spawn từ thread sống lâu là điều kiện để cờ này không giết nhầm worker khoẻ. Đây chỉ là lớp thêm; bảo đảm chính là EOF trên stdin và pid namespace (kill tiến trình đầu kéo theo cả namespace).
- Khi daemon chạy lại: `boot_id` mới; với mỗi worker của lần trước, daemon ghi `WORKER_EXITED` (mã thoát và tín hiệu rỗng vì không đọc được; `finalWorkerSeq` = seq cuối của stream worker đó trong spool) rồi `EXECUTION_FAILED` với `worker.orphaned` nếu stream chưa có event kết thúc. Hai event này nằm trên stream của `boot_id` mới. Handshake không liệt kê các worker đó. Control plane đối soát theo ADR-0018 điểm 1 và chỉ kết luận khi các event này tới: task idempotent được giao lại; task không idempotent sang Suspended chờ người (ADR-0005 điểm 7).
- Event đã fsync trong spool sống sót và được phát lại.

Lý do không nhận nuôi lại: nhận nuôi cần IPC nối lại được (socket có tên), trạng thái phiên của worker phải sống qua daemon, và đối soát phức tạp hơn nhiều. Daemon crash hiếm hơn mất mạng; mất mạng đã được giữ worker sống (mục 7.3). Đảo được về sau: thêm nhận nuôi chỉ đổi IPC và mục 15, không đổi giao thức với control plane.

### 14.5 Control plane restart

Như mất kết nối (mục 7.3). Worker chạy tiếp; command đang chờ (ví dụ quyết định duyệt) được giao lại từ outbox sau khi nối lại.

## 15. Đối soát worker mồ côi

Phía node, lúc khởi động và mỗi 60 s:
- Mỗi worker có bản ghi `workers/<worker_id>.json`: `boot_id`, `execution_id`, `fence`, pid, thời điểm bắt đầu của tiến trình (Linux: trường starttime của `/proc/<pid>/stat`; macOS: thời điểm bắt đầu lấy từ thông tin tiến trình của kernel), pgid, id container nếu có. (WB-010 phần B ghi `commandId`, thư mục attempt và boot của máy thay cho `execution_id` và `fence`; không ghi pgid, vì sau khi khởi động lại một số group không được phép tự chọn tiến trình nào. macOS: thời điểm bắt đầu lấy từ `ps`, chính xác tới giây.)
- Một tiến trình là worker cũ chỉ khi pid còn sống **và** thời điểm bắt đầu trùng bản ghi. So thời điểm bắt đầu để không kill nhầm tiến trình khác dùng lại pid.
- Worker cũ còn sống: kill theo mục 12 (Linux: pid namespace hoặc cgroup; macOS: process group cộng quét cây con, rồi quét survivor theo mục 9.3; container: tìm theo nhãn `wb.node_id` có `wb.boot_id` khác `boot_id` hiện tại, xoá cưỡng bức).
- Sau khi worker cũ chắc chắn đã chết, daemon ghi `WORKER_EXITED` và `EXECUTION_FAILED` theo mục 14.4. `finalWorkerSeq` lấy từ spool, vì spool là nơi duy nhất biết daemon cũ đã nhận tới seq nào.
- Bổ sung 2026-12-25 (WB-010 phần C), hồ sơ `process` trên Linux: pid trong bản ghi là của launcher bên ngoài, vốn đã chết cùng daemon cũ. Daemon mới tìm tiến trình số 1 qua tham số: so từng tham số (gồm worker id), cùng user, và pid bên trong namespace bằng 1; rồi kill qua pidfd. Tham số và `NSpid` của tiến trình không dumpable đọc được, đã đo trên runner. Một tiến trình số 1 của cùng user mà tham số rỗng hoặc không đọc được là "chưa chắc", không bao giờ là "đã chết". Nếu `/proc` che tiến trình của user khác thì lần tìm đó coi như hỏng và attempt vẫn mở. Chi tiết: `docs/specs/WB-010-tasks-c.md` mục 7.
- Bổ sung 2026-12-25 (WB-010 phần D, trạng thái ở `docs/specs/WB-010.md`), hồ sơ `container`:
  - Bản ghi giữ socket của runtime (dòng `spawned` cũng giữ, mục 8.1). Chỉ runtime ở socket đó được trả lời "không còn" cho attempt này.
  - Lúc khởi động daemon không hỏi runtime, vì runtime có thể treo. Thread của vòng dọn 60 s làm việc này, bắt đầu ngay. Tới khi kết thúc được xác nhận, attempt vẫn mở và giữ slot của nó, và `status` nêu socket. Việc khác vẫn chạy ở các slot còn lại; với `max_workers = 1`, sau khi khởi động lại mọi command bị từ chối với `capacity` cho tới khi attempt cũ được xác nhận. Attempt đã có dòng `ended` trong `commands.log` thì không hỏi runtime nữa: dòng đó chỉ được ghi sau khi kết thúc của container đã được xác nhận.
  - "Không còn" chỉ có giá trị khi tiến trình `container-launcher` đã chết, vì runtime vẫn làm xong một lệnh tạo mà bên gọi đã chết (đã đo).
  - Kill dùng lệnh kill của runtime rồi xoá, không dùng `stop` 5 s của mục 12 và không xoá cưỡng bức: podman 4.9.3 chờ chương trình tự dừng khi bị xoá cưỡng bức (đã đo).
  - Vòng 60 s cũng xoá container của cùng `boot_id` mà không attempt nào còn giữ. Container mang nhãn của node khác hoặc không có nhãn của ta không bao giờ bị chạm tới.
  - Chi tiết: `docs/specs/WB-010-tasks-d.md` 1.6.
- Bản ghi bị xoá sau khi worker đã chết và hai event trên đã fsync.
- Trong lúc chạy: worker đã đóng IPC mà tiến trình vẫn sống quá 10 s thì bị kill, mã `worker.crashed` (`reason = hung`).

Phía control plane, khi handshake (mục 05 chốt chuyển trạng thái):
- Execution DB ghi là đang chạy trên node mà handshake không liệt kê: control plane KHÔNG kết luận lúc handshake. Nó gia hạn lease và chờ đối soát theo mục 05 §8 Bổ sung 1 và ADR-0018 điểm 1: replay spool tới `lastSeq` đã khai (có thể mang `EXECUTION_COMPLETED`, `worker.orphaned` hoặc `worker.crashed`) và kết quả của `DISPATCH_TASK` gửi lại. Chỉ khi đối soát xong mà không có sự việc nào, execution mới coi là đã mất.
- Execution handshake liệt kê mà fence cũ hoặc đã giao nơi khác: control plane gửi `STOP_WORKER`.
- Execution handshake liệt kê mà cặp (execution, fence) chưa từng được giao cho node này: bỏ qua, ghi audit (ADR-0015).

## 16. Xác nhận quyền local (ADR-0003, mục 08 §4)

Xác nhận phải do người ngồi tại máy node ghi, không qua web UI. Lý do: ai chiếm được phiên web hoặc control plane cũng không tự mở được hồ sơ `process` trên laptop của người khác.

1. UI của project hiện lệnh đầy đủ cho chủ node: `wb-daemon grant --project <id> --path <thư mục repo>`.
2. Chủ node chạy lệnh trên chính máy đó. Lệnh đòi terminal tương tác (không chạy được qua pipe), in đường dẫn đã chuẩn hoá (realpath), project id và phạm vi cố định của P0: đọc thư mục đó để sao chép vào workspace; agent chạy shell và mạng theo policy snapshot, trong sandbox. Chủ node gõ `yes`.
3. Lệnh ghi `grants.toml` (0600): `project_id`, đường dẫn chuẩn hoá, phạm vi, thời điểm, user OS. Rồi gửi SIGHUP cho daemon.
4. Daemon nạp lại, báo danh sách xác nhận trong capability. Control plane ghi `AuditRecord` khi capability đổi.
5. Mỗi `DISPATCH_TASK` hồ sơ `process` được kiểm lại (mục 8.2 bước 7). `context.repo.path` phải nằm trong đường dẫn đã xác nhận sau khi chuẩn hoá.
6. Thu hồi: `wb-daemon grant --revoke --project <id>`. Execution đang chạy không bị dừng; dispatch mới bị từ chối.

Bổ sung 2026-12-25 (WB-010 phần C): trước khi hỏi `yes`, lệnh nói rõ agent đọc được mọi thứ được sao chép: file mà git bỏ qua thì không được chép, trong giới hạn máy này nhận ra; mọi file khác thì có, kể cả `.env` mà không luật nào khớp, và `.git` cùng lịch sử (câu chữ: `docs/specs/WB-010-tasks-ignored-files.md` mục 6). Lệnh từ chối đường dẫn chạm danh sách luôn chặn. Daemon đọc `grants.toml` ở mỗi lần nhận task, nên thu hồi có hiệu lực ngay mà không cần tín hiệu; lệnh không gửi SIGHUP, và danh sách trong capability được cập nhật trong một phút (hoặc ngay khi có SIGHUP). `--revoke` không cần terminal. File có dòng không hiểu được thì mọi xác nhận đều vô hiệu.

Bổ sung 2026-12-25 (PM, "Duyệt lần 48", D-3): bước 5 áp cho **mọi hồ sơ** khi nguồn là đường dẫn cục bộ, không chỉ `process`. Chủ node chưa xác nhận thì thư mục đó không được dùng, kể cả trong `container`. Lý do ở đầu mục này cũng đúng cho `container`: nếu không kiểm, control plane bị chiếm sao chép được bất kỳ thư mục nào của user chạy daemon nằm ngoài danh sách luôn chặn. Node dùng chung không đổi: nguồn là bản clone.

P0 không có hạn tự động cho xác nhận. Vỏ Tauri làm lại luồng này bằng giao diện về sau, vẫn ghi cùng file trên máy node.

## 17. Mặc định

| Tham số | Mặc định | Ai đặt |
|---|---|---|
| Heartbeat | 15 s | control plane (ADR-0002) |
| Lease | 3 chu kỳ heartbeat | control plane (ADR-0005) |
| Backoff kết nối lại | 1 s đến trần, jitter đầy đủ nằm trong trần; trần mặc định 60 s | trần do control plane gửi trong `Welcome` (ADR-0018); daemon áp |
| `cancel_grace` | 30 s | `graceMs` của `CANCEL_EXECUTION`, lấy từ `cancel.grace_ms` của task (mục 05 §6.1) |
| `kill_grace` | 15 s (một chu kỳ heartbeat) | `killGraceMs` của `CANCEL_EXECUTION` và `DISPATCH_TASK`, tham số của control plane (05 §10) |
| Hạn kill worker sau cancel | `grace + kill_grace` (45 s) | daemon; worker tự SIGKILL agent ở `grace + kill_grace / 3` (mục 12) |
| Đồng hồ cứng wall-clock | `wallClockSeconds + leaseMs + graceMs + killGraceMs` | daemon (mục 12) |
| `drain_timeout` | 30 phút | `daemon.toml` (đề xuất thêm vào bảng mục 01 §9.2) |
| Trần spool | 1 GiB, 16 MiB giữ cho stream daemon | `daemon.toml` (như trên) |
| `spool.stall_timeout` | 10 phút | `daemon.toml` (như trên) |
| Frame IPC | 4 MiB | cố định |
| Chunk upload | 1 MiB | cố định |
| Giữ artifact chưa upload | 7 ngày | `daemon.toml` |
| Chạy lại `--capabilities` | lúc khởi động, SIGHUP, mỗi giờ | cố định |
| Kiểm gia hạn chứng chỉ | lúc khởi động và mỗi giờ; gia hạn ở 2/3 thời hạn | daemon (mục 08 §10) |

## 18. Chứng minh

- AC-02: mục 6, 7 (node lifecycle test: enroll, gia hạn, vô hiệu, đăng ký lại).
- AC-03: mục 7.3, 10 (network interruption test: cắt mạng giữa execution, kiểm spool phát lại đủ, không trùng).
- AC-05: mục 9, 11 (process lifecycle test: spawn, mã thoát, dọn workspace).
- AC-06 (phần worker): mục 3, 4.
- AC-11: mục 11, 14.3, 15 (failure injection test bằng agent giả của mục 03 §13 chết giữa chừng, và kill worker).
- AC-13 (phần đường đi): mục 13.
- AC-15 (phần node): mục 12.
- AP-02: mục 3, 14.4. AP-03: mục 2, D-08. AN-02: mục 2.

## Quyết định mở

1. IPC qua stdio (mục 4.1): mục 08 đã thống nhất theo; ghi ở ADR-0009 (proposed).
2. Worker chết theo daemon, không nhận nuôi lại (mục 14.4): ADR-0009 (proposed); PM xác nhận hệ quả "daemon crash làm task không idempotent sang Suspended" (ĐX-02).
3. Repo trên node cá nhân là bản sao gồm thay đổi chưa commit (mục 9.1): cách sao chép và giới hạn kích thước cần kiểm trên repo lớn.
4. Chạy `git clone` của node dùng chung trong một hồ sơ hạn chế riêng (mục 9.1): đã chốt ở mục 08 §9a.
