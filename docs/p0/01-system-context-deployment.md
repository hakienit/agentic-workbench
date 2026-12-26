# 01. System context và deployment

Phiên bản: bản nháp phase 1, 2026-12-14. Thuật ngữ theo glossary của `00-overview.md`. Quyết định nền: ADR-0002 (điểm 2 accepted theo Q-11, còn lại proposed), ADR-0004 (điểm 5 accepted theo Q-12, còn lại proposed), ADR-0006 (điểm 2 accepted theo Q-05, còn lại proposed), ADR-0007 (BYOM accepted; cơ chế: một phần accepted có điều kiện spike theo Q-15, Q-19, còn lại proposed), ADR-0011, ADR-0012, ADR-0014 (proposed), AD-007 (accepted).

Trạng thái của từng quyết định được ghi tại chỗ:
- "đã duyệt (Q-xx, 2026-12-14)": mặc định trong `00-gaps.md` mà PM đã duyệt.
- "proposed (ADR-000x)": theo ADR còn chờ PM duyệt. Ngày 2026-12-14 PM duyệt nhóm (i) của ĐX; trạng thái hiện hành của từng ADR là dòng Status của ADR đó và bảng quyết định ở `00-overview.md` §3, thắng nhãn tại chỗ trong mục này.
- "đề xuất của kiến trúc sư": quyết định mới của mục này, chưa có ADR. Các đề xuất này được liệt kê lại ở cuối mục, trong phần "Đề xuất mới".

Quy ước tham chiếu: "mục 04" (hai chữ số) là file của Deep Dive; "mục 4" là phần trong file này.

Mục này sở hữu: danh sách listener và cổng, vùng tin cậy, cấu hình triển khai tối thiểu (compose), bề mặt cấu hình và thứ tự nâng cấp của P0. Mục này không làm: chi tiết giao thức (`06-event-protocol.md`), sandbox (`08-security-sandbox.md`), vòng đời daemon và worker (`04-daemon-worker-process.md`).

## 1. Tên gọi dùng trong mục này

Ba loại proxy khác nhau, mỗi loại một tên cố định (đề xuất của kiến trúc sư, đề nghị thêm vào glossary):
- **egress proxy**: proxy allowlist cục bộ do daemon chạy (module `egress_proxy`). Mọi kết nối mạng ra từ sandbox của worker đều đi qua nó (ADR-0003).
- **proxy công ty**: proxy HTTP CONNECT của mạng doanh nghiệp. Nó nằm trên đường daemon tới control plane, và có thể là upstream của egress proxy.
- **edge proxy**: reverse proxy hoặc load balancer do operator đặt trước control plane.

Hai listener của control plane:
- **listener UI**: HTTP JSON + SSE + file tĩnh của web UI.
- **listener node**: gRPC có mTLS cho daemon. Module `node_gateway` sở hữu listener này.

## 2. Ngữ cảnh hệ thống

### 2.1 Tác nhân

| Tác nhân | Làm gì trong P0 | Chạm hệ thống qua |
|---|---|---|
| Người dùng | Tạo project, submit `WorkflowRun`, xem run, event, evidence | Trình duyệt hoặc vỏ desktop, listener UI |
| Chủ node | Enroll node cá nhân của mình, đăng nhập CLI agent trên máy mình, xác nhận quyền repo cho từng project | `wb-daemon` CLI trên node; web UI |
| Người duyệt | Duyệt hoặc từ chối bước cần duyệt (AC-17, đã duyệt Q-09) | Web UI |
| Admin cài đặt | Tạo tài khoản, enroll node dùng chung, đặt API key của nhà cung cấp, bật hoặc tắt `cli-login` | Web UI; một lệnh quản trị lúc cài đặt |
| Operator | Chạy compose, sao lưu, nâng cấp, cấu hình edge proxy | Máy chủ control plane |

Admin cài đặt và operator thường là cùng một người trong P0. Họ là hai vai trò vì quyền khác nhau: admin cài đặt dùng API (có audit), operator dùng shell trên máy chủ.

### 2.2 Hệ thống ngoài

| Hệ thống | Ai gọi tới | Ghi chú |
|---|---|---|
| Nhà cung cấp mô hình (Anthropic API, OpenAI) | Chỉ tiến trình agent trong sandbox, qua egress proxy | Control plane không bao giờ gọi mô hình trong P0 |
| CLI agent (`claude`, `codex`) và nơi lưu đăng nhập của CLI | Worker spawn CLI; CLI tự đọc đăng nhập của nó | Cài và đăng nhập bởi chủ node; platform không đọc, không lưu credential này (ADR-0007) |
| Git host (GitHub, GitLab, ...) | Daemon trên node dùng chung, lúc chuẩn bị workspace (mục 5.4) | Đề xuất của kiến trúc sư |
| Container runtime (Docker hoặc Podman) | Daemon, qua socket cục bộ | Chỉ cho hồ sơ `container` (ADR-0003) |
| Edge proxy, proxy công ty | Đứng trên đường mạng | Mục 6 |

### 2.3 Sơ đồ ngữ cảnh

```mermaid
flowchart LR
  U[Người dùng / Người duyệt / Admin] -->|HTTPS: JSON + SSE| UI
  subgraph CP[Control plane - Linux]
    UI[listener UI]
    NG[listener node - gRPC mTLS]
    S[(PostgreSQL)]
    A[(thư mục artifact)]
  end
  D[Tauri - vỏ desktop] -->|tải UI từ control plane| UI
  subgraph N1[Node cá nhân - macOS/Linux]
    DM1[wb-daemon] --> W1[wb-worker + agent CLI trong sandbox]
    W1 --> EP1[egress proxy]
  end
  subgraph N2[Node dùng chung - Linux]
    DM2[wb-daemon] --> W2[wb-worker + agent CLI trong container]
    W2 --> EP2[egress proxy]
  end
  DM1 -->|daemon quay ra| NG
  DM2 -->|daemon quay ra| NG
  EP1 -->|allowlist| LLM[Nhà cung cấp mô hình]
  EP2 -->|allowlist| LLM
  DM2 -->|clone| GIT[Git host]
```

Hai quy tắc được đọc ra từ sơ đồ:
- Không có mũi tên nào đi từ control plane vào node. Control plane cũng không cần mạng ra Internet trong P0.
- Lưu lượng tới mô hình luôn rời hệ thống từ node, đi qua egress proxy.

## 3. Cái gì chạy ở đâu

| Thành phần | Chạy ở | Dạng phân phối | Chạy dưới user |
|---|---|---|---|
| `wb-server` (control plane) | Linux, container | Image OCI chứa binary và bản build tĩnh của `apps/web` | Non-root trong container |
| PostgreSQL | Cùng máy chủ, container | Image chính thức | Theo image |
| `wb-daemon` trên node cá nhân | macOS (arm64, x86_64), Linux (x86_64, aarch64) | Archive theo OS và kiến trúc, chứa `wb-daemon` và `wb-worker` | Chính user chủ node: launchd LaunchAgent (macOS), `systemd --user` (Linux) |
| `wb-daemon` trên node dùng chung | Linux | Cùng archive | User riêng `wb-daemon`, `systemd` system unit |
| `wb-worker` hồ sơ `process` | Cùng node, trong sandbox OS | Binary nằm cạnh `wb-daemon` | Kế thừa user của daemon, bị sandbox thu hẹp |
| `wb-worker` hồ sơ `container` | Container trên node | Image theo adapter, chứa `wb-worker` (Linux) và CLI agent; tag trùng phiên bản daemon | Non-root trong container |
| Tiến trình agent (`claude`, ...) | Con của worker, cùng sandbox | Cài bởi chủ node (`process`) hoặc có sẵn trong image (`container`) | Như worker |
| Vỏ desktop Tauri | Máy người dùng (macOS, Linux, Windows) | Gói cài theo OS | User thường |

Luật (đề xuất của kiến trúc sư):
- `wb-daemon` từ chối chạy với quyền root. Daemon của node cá nhân chạy dưới user chủ node vì đăng nhập CLI thuộc về user đó (ADR-0007).
- Daemon spawn `wb-worker` bằng đường dẫn tuyệt đối trong thư mục cài đặt của chính nó, không tìm trong `PATH`.
- Daemon chạy bên trong container không được hỗ trợ trong P0. Lý do: daemon cần socket của container runtime, và mount socket đó vào container tương đương trao quyền root của host.
- Rootless Podman là runtime khuyến nghị cho node dùng chung. Thêm user `wb-daemon` vào nhóm `docker` tương đương root trên host; tài liệu cài đặt phải ghi rõ rủi ro này.

## 4. Topology triển khai (P0: self-hosted, AD-007)

P0 có đúng một kiểu triển khai control plane: `self-hosted`. Có hai vị trí control plane: local và hosted. Cả hai dùng cùng một file compose; chỉ khác vài biến cấu hình và chỗ publish cổng.

P0 chạy đúng một bản `wb-server`. Thiết kế dispatch bằng `SKIP LOCKED` (ADR-0005) không chặn chạy nhiều bản về sau, nhưng P0 không test nhiều bản (đề xuất của kiến trúc sư).

### 4.1 Local: control plane trên máy dev

Đã duyệt (Q-12, 2026-12-14): không có control plane nhúng; máy dev chạy compose; Tauri chỉ là client.

```mermaid
flowchart TB
  subgraph DEV[Máy dev - macOS hoặc Linux]
    B[Trình duyệt / Tauri] -->|http://127.0.0.1:8080| SRV
    subgraph COMPOSE[compose]
      SRV[wb-server] --> PG[(postgres)]
    end
    DMN[wb-daemon - node personal] -->|gRPC mTLS 127.0.0.1:8443| SRV
    DMN --> WK[wb-worker trong sandbox process]
    WK --> EGP[egress proxy] --> NET((Nhà cung cấp mô hình))
  end
```

- Compose chỉ publish cổng lên `127.0.0.1`. Không có cổng nào mở ra mạng LAN.
- Daemon trên cùng máy vẫn đi qua listener node với mTLS (proposed, ADR-0002 điểm 7). Không có đường tắt nào riêng cho local.
- Một tài khoản admin, cùng cơ chế đăng nhập với hosted (đã duyệt Q-22).
- Windows làm máy dev: chạy compose (Docker Desktop hoặc Podman) và Tauri được. Node trên Windows theo mục 4.3.
- macOS làm máy dev: sơ đồ trên (worker trong sandbox `process`) chỉ đúng cho Linux. Trên macOS không có hồ sơ `process` (SP-01 kết cục 3 cho `cli-login`, PM chấp nhận 2026-12-15; `api-key` chưa quyết), nên worker chỉ chạy trong `container` với `api-key` khi admin bật `WB_API_KEY_TO_PERSONAL_NODES`, và còn chờ S-09 (mục 4.3, 4.4).

### 4.2 Hosted: một máy chủ Linux

```mermaid
flowchart LR
  subgraph HOST[Máy chủ Linux]
    E[edge proxy - TLS] -->|HTTP| SRV[wb-server :8080]
    L4[TCP passthrough hoặc mở trực tiếp] --> SRV2[wb-server :8443 mTLS]
    SRV --- PG[(postgres - mạng nội bộ compose)]
  end
  USERS[Trình duyệt / Tauri] -->|HTTPS 443| E
  P[Node cá nhân - máy dev] -->|gRPC mTLS| L4
  SH[Node dùng chung - Linux] -->|gRPC mTLS| L4
  P -.->|có thể qua proxy công ty| L4
```

- **Listener UI** đứng sau edge proxy, và edge proxy kết thúc TLS. Edge proxy là L7 cũng được, vì xác thực của UI là session cookie (mục 08), không phải chứng chỉ client.
- **Listener node** phải đến được `wb-server` mà TLS còn nguyên. Edge chỉ được làm TCP passthrough (L4), hoặc cổng được mở trực tiếp. Lý do: mTLS kiểm chứng chỉ client tại `wb-server`; một edge kết thúc TLS sẽ nuốt chứng chỉ đó.
- Hệ quả: các edge L7 kết thúc TLS (Cloudflare proxy, ALB ở chế độ HTTPS, Azure AGC) không được hỗ trợ cho listener node trong P0. Điều này thu hẹp ghi chú Cloudflare trong ADR-0002 (đề xuất của kiến trúc sư; xem phần "Đề xuất mới").
- Chứng chỉ server của listener node do CA nội bộ ký. Không cần chứng chỉ công khai cho cổng này.

### 4.3 Loại node và hệ điều hành

Đã duyệt (Q-10, 2026-12-14): control plane chạy Linux trong container; daemon và worker hỗ trợ macOS và Linux; Windows không chạy agent trong P0, trừ khi qua container.

| Node | Hồ sơ cô lập có được | Ghi chú |
|---|---|---|
| Node cá nhân macOS | `container` nếu có Docker hoặc Podman (chờ S-09); không có `process` | SP-01 kết cục 3 cho `cli-login`, PM chấp nhận 2026-12-15 (08 §7, ADR-0003 điểm 6). `process` cho `api-key` với Keychain đóng: chưa kiểm, chưa quyết; tới lúc đó daemon macOS không báo `process` |
| Node cá nhân Linux | `process` (Landlock, seccomp, netns); `container` nếu có runtime | |
| Node dùng chung Linux | Chỉ `container` | ADR-0003 điểm 2 |
| Node dùng chung macOS | Không hỗ trợ trong P0 | Đề xuất của kiến trúc sư: container trên macOS cần VM, và chạy dịch vụ hệ thống trên Mac dùng chung không phải đích của P0 |
| Host Windows (cá nhân hoặc dùng chung) | Chỉ `container` | Xem dưới |

Windows (đề xuất của kiến trúc sư): P0 không có binary daemon cho Windows. Trên host Windows:
- Chạy bản Linux của `wb-daemon` trong một distro WSL2.
- Container runtime cũng nằm trong WSL2: Podman, Docker Engine, hoặc Docker Desktop có bật tích hợp WSL.
- Node báo capability OS `linux` kèm dấu hiệu WSL2.
- Daemon chỉ quảng bá hồ sơ `container` trên WSL2, đúng Q-10.

Mở hồ sơ `process` trên WSL2 để sau P0, vì Landlock trong kernel WSL2: **Chưa xác minh**.

### 4.4 BYOM theo loại node

Theo ADR-0007 (cơ chế: proposed) và Q-15, Q-19 (đã duyệt 2026-12-14). Q-19 đã duyệt nghĩa là: P0 xây cả hai đường, và `cli-login` tắt được bằng cấu hình. Q-19 không phải là ý kiến pháp lý.

| Node | Hồ sơ | `cli-login` | `api-key` | Kết quả P0 |
|---|---|---|---|---|
| Cá nhân macOS | `process` | Không: hồ sơ không có (SP-01 kết cục 3, PM chấp nhận 2026-12-15; 08 §7) | Chưa kiểm, chưa quyết (08 §7) | Không chạy |
| Cá nhân macOS | `container` | Không: đăng nhập nằm trong login Keychain (SP-01 §10.6) | Chỉ khi admin bật | Mặc định từ chối (fail closed); đường duy nhất trên Mac, còn chờ S-09 |
| Cá nhân Linux | `process` | Có, mặc định | Tắt mặc định | Chạy được |
| Cá nhân Linux | `container` | Không trong P0 (mount nơi lưu đăng nhập vào container: chưa thiết kế) | Chỉ khi admin bật | Mặc định từ chối |
| Cá nhân Windows (WSL2) | `container` | Không trong P0 | Chỉ khi admin bật | Mặc định từ chối |
| Dùng chung Linux | `container` | Không bao giờ | Có | Chạy được |

Cách đọc các hàng "mặc định từ chối":
- Trên node cá nhân, repo là thư mục trên máy, và chủ node phải xác nhận nó ở cả hai hồ sơ. Chưa xác nhận thì không chạy, kể cả trong `container`. (Sửa 2026-12-25, PM, "Duyệt lần 48", ADR-0003 lần bốn; trước đây dòng này cho repo chưa xác nhận chạy trong `container`.)
- Với cấu hình mặc định, node cá nhân không có credential nào dùng được trong container, nên task bị từ chối thay vì chạy yếu hơn.
- Admin muốn mở các ô này thì bật `WB_API_KEY_TO_PERSONAL_NODES` (mục 9.1). Rủi ro được chấp nhận theo ADR-0007: chủ node đọc được môi trường tiến trình trên máy mình.

`cli-login` của Codex chưa bật cho tới khi đọc điều khoản OpenAI (ADR-0007 điểm 4).

## 5. Đường mạng và vùng tin cậy

### 5.1 Vùng tin cậy

| Vùng | Gồm | Tin gì | Giữ bí mật gì |
|---|---|---|---|
| Z0 Client | Trình duyệt, Tauri | Không tin; mọi request được xác thực và phân quyền ở control plane | Session cookie |
| Z1 Control plane | `wb-server`, Postgres, thư mục artifact, khoá chủ | Lõi tin cậy | Khoá chủ, khoá CA nội bộ, API key đã mã hoá, băm mật khẩu |
| Z2 Host của node | `wb-daemon`, egress proxy, spool | Tin trong phạm vi chứng chỉ node. Node cá nhân chỉ được giao task của chính chủ | Khoá riêng của node; credential CLI (không bao giờ rời node) |
| Z3 Sandbox | `wb-worker`, tiến trình agent, workspace | Hành vi không tin cậy; nội dung repo là dữ liệu | Không giữ giá trị secret nào của platform: key `api-key` nằm trong relay của daemon (ADR-0016, proposed, ĐX-59). Credential `cli-login` của chủ node mà sandbox buộc phải mở cho CLI |
| Z4 Bên ngoài | Nhà cung cấp mô hình, git host, registry | Không tin | Không có |

```mermaid
flowchart LR
  Z0[Z0 Client] -- "B1: HTTPS (hosted) / HTTP loopback (local), session cookie" --> Z1[Z1 Control plane]
  Z2[Z2 Host node] -- "B2: gRPC mTLS, daemon quay ra" --> Z1
  Z2 -- "B3: IPC cục bộ, chỉ policy snapshot" --> Z3[Z3 Sandbox]
  Z3 -- "B4: chỉ qua egress proxy, allowlist host" --> Z4[Z4 Bên ngoài]
  Z2 -- "B5: clone git (node dùng chung)" --> Z4
```

### 5.2 Luật cho từng ranh giới

- **B1 (client tới control plane)**: chỉ listener UI. Hosted bắt buộc HTTPS: `wb-server` từ chối khởi động nếu `WB_PUBLIC_URL` không phải `https://` mà host không phải loopback (đề xuất của kiến trúc sư; fail closed). Xác thực, CSRF, cookie: mục 08.
- **B2 (node tới control plane)**: chỉ daemon quay số (proposed, ADR-0002). Chứng chỉ client bắt buộc cho mọi RPC, trừ đúng một RPC enroll (mục 7). Đường đi có thể qua proxy công ty bằng HTTP CONNECT; connector này là spike của P0 (ADR-0002).
- **B3 (daemon tới worker)**: IPC cục bộ (mục 04 sở hữu). Worker chỉ nhận policy snapshot và đầu vào của đúng một execution.
- **B4 (sandbox ra ngoài)**: mạng ra chỉ qua egress proxy. Allowlist lấy từ policy snapshot. Mặc định allowlist chỉ có host của nhà cung cấp mô hình (mục 08); ở chế độ `api-key`, đường tới nhà cung cấp đi qua relay credential của daemon thay cho `CONNECT` (ADR-0016).
- **B5 (daemon tới git host)**: chỉ trên node dùng chung, lúc chuẩn bị workspace (mục 5.4).

Luật về giá trị secret, xuyên ranh giới (đề xuất của kiến trúc sư; mục 06 và 08 chốt hình dạng):
- Giá trị secret (API key, token git) không bao giờ nằm trong bảng `command` (outbox), event, spool hay file trên đĩa của node.
- Command `DISPATCH_TASK` chỉ mang tham chiếu `SecretRef`.
- Daemon lấy giá trị secret bằng một lời gọi riêng trên B2 (`FetchSecret`) ngay trước spawn hoặc trước clone. Lời gọi này chỉ hợp lệ với cặp (execution, `fence`) đang giữ lease trên đúng node gọi, một lần mỗi fence (mục 06 §13, 08 §9).
- Daemon giữ giá trị trong bộ nhớ tới khi worker thoát (key `api-key`: trong relay credential của egress proxy, không đưa vào sandbox, ADR-0016) hoặc tới khi clone xong (token git), rồi ghi đè. Giá trị không vào môi trường của worker, trừ giai đoạn tạm của ADR-0016 điểm 6.
- Lý do: outbox là bảng bền và được sao lưu. Ghi key vào đó là lưu key dạng rõ.

### 5.3 Listener và cổng (mục này sở hữu)

| Listener | Tiến trình | Cổng mặc định | Giao thức | Local | Hosted |
|---|---|---|---|---|---|
| listener UI | `wb-server` | 8080 | HTTP/1.1 và HTTP/2: JSON, SSE, file tĩnh, `/healthz`, `/readyz`, `/metrics` (bearer token `WB_METRICS_TOKEN`, mục 09 §9) | Publish `127.0.0.1:8080` | Sau edge proxy có TLS; operator có thể chặn `/metrics` ở edge và cho Prometheus gọi thẳng |
| listener node | `wb-server` | 8443 | gRPC trên HTTP/2, TLS do `wb-server` kết thúc, mTLS | Publish `127.0.0.1:8443` | Mở trực tiếp hoặc TCP passthrough |
| Postgres | `postgres` | 5432 | Giao thức Postgres | Không publish | Không publish; chỉ mạng nội bộ của compose |
| egress proxy | `wb-daemon` | Không có cổng mạng | Loopback hoặc unix socket, chỉ sandbox thấy (mục 04, 08 chốt) | | |
| IPC daemon và worker | `wb-daemon` | Không có cổng mạng | Mục 04 | | |

Node không mở cổng nào nhận kết nối từ mạng. Tauri không mở cổng nào. P0 không có listener metric riêng: `/metrics` nằm trên listener UI, xác thực bằng bearer token tĩnh (mục `09-error-handling-observability.md` §9). Spike SP-03 xác minh `tonic` 0.14 hỗ trợ client auth tuỳ chọn (macOS arm64; còn chạy lại trên Linux), nên bảng này không thêm listener chỉ cho `Enroll` (mục 7, ADR-0014). Listener đó chỉ quay lại nếu lần chạy trên Linux cho kết quả khác.

### 5.4 Repo đi tới node như thế nào (đề xuất của kiến trúc sư)

Kịch bản tham chiếu cần một repo. Chuẩn bị workspace thuộc mục 04; mục này chỉ chốt đường mạng và nơi giữ credential.
- **Node cá nhân**: repo là đường dẫn cục bộ trên node, nằm trong phạm vi chủ node đã xác nhận cho project (ADR-0003), ở cả `process` lẫn `container` (PM, "Duyệt lần 48", 2026-12-25). Không có lưu lượng git qua mạng do platform gây ra.
- **Node dùng chung**: daemon clone một URL git HTTPS vào workspace trước khi spawn worker.
  - Daemon chạy git ngoài sandbox của agent, trong hồ sơ hạn chế, qua egress proxy chỉ cho đúng host; luật đầy đủ (chỉ `https`, kiểm dải riêng, cấu hình git cố định, không redirect, credential helper theo host, runtime rootless) ở `08-security-sandbox.md` §9a.
  - Token git (nếu có) là một `SecretRef` theo project, đặt qua route ở `02-component-module-boundary.md` mục 6.2, và được lấy theo luật ở mục 5.2.
  - Token git chỉ đưa cho tiến trình git của daemon, không vào môi trường worker.
  - Hệ quả: agent trên node dùng chung không có credential git, nên không `git push` được. Điều này thu hẹp giới hạn "fencing không che side effect bên ngoài" của ADR-0005.

Clone repo không tin cậy bằng git vẫn là bề mặt tấn công; mục 08 §9a và hàng B5 của §14 xử lý nó.

## 6. Giao diện người dùng tới control plane

### 6.1 Trình duyệt

`wb-server` phục vụ bản build tĩnh của `apps/web` trên cùng origin với API (listener UI). Hệ quả: không có CORS, cookie same-site, một đường xác thực duy nhất. Cách phục vụ (từ WB-005): thư mục `WB_WEB_DIR` (mục 9.1) nạp vào bộ nhớ lúc khởi động, qua fallback của router, ngoài bảng route C5 (ADR-0024). Route API và SSE: `02-component-module-boundary.md` mục 6.

### 6.2 Vỏ desktop Tauri (đề xuất của kiến trúc sư)

Có hai cách.

**A. Tải UI từ control plane** (chọn; ADR-0012, proposed). Lần đầu chạy, Tauri hỏi URL công khai của control plane. Sau đó cửa sổ chính mở origin đó, nên UI và API cùng origin như trình duyệt.
- Tauri chỉ đóng gói một trang "kết nối" nhỏ.
- Không cấp IPC Tauri nào cho origin từ xa (danh sách capability rỗng).
- Vỏ desktop không giữ secret.

**B. Đóng gói bản build `apps/web` trong Tauri** (cách mà ADR-0006 điểm 1 mô tả). Origin của webview là origin riêng của Tauri, nên mọi lời gọi API thành cross-origin. Phải có CORS cho origin của Tauri và cookie `SameSite=None; Secure`, hoặc thêm một đường xác thực bằng token. Phiên bản UI cũng có thể lệch phiên bản server.

Lý do chọn A:
- A có một đường xác thực và không lệch phiên bản.
- B có rủi ro WKWebView trên macOS chặn cookie cross-origin (**Chưa xác minh**, không có trong research).
- Đảo được: chuyển sang B về sau chỉ đổi cấu hình đóng gói và thêm CORS.
- Mặc định "không cấp IPC Tauri cho URL từ xa": **Chưa xác minh** trên Tauri v2; phải kiểm khi dựng vỏ.

A thu hẹp ADR-0006 điểm 1 ("bọc bản build của `apps/web`"); quyết định ghi ở ADR-0012 (accepted, điều kiện spike SP-07; PM duyệt 2026-12-14, ĐX-05). Hai điểm **Chưa xác minh** ở trên là spike SP-07 của mục 10.

## 7. Enroll một node

Đã duyệt (Q-11, 2026-12-14): enrollment token dùng một lần, CSR, CA nội bộ, chứng chỉ hạn ngắn. Vòng đời đầy đủ: mục 04. PKI (hạn chứng chỉ, nơi giữ khoá CA, thu hồi): mục 08. RPC: mục 06. Phần dưới đây chỉ chốt điểm vào mạng và cách tin nhau ở lần đầu.

1. Người dùng tạo token trong web UI.
   - Node `personal`: chủ node tự tạo; node gắn với chủ đó.
   - Node `shared`: chỉ admin cài đặt tạo được.
   - Token có hạn ngắn (mặc định 60 phút, đề xuất) và được audit.
2. Token là một chuỗi chứa ít nhất: địa chỉ listener node (`WB_NODE_GATEWAY_URL`), dấu vân tay SHA-256 của chứng chỉ CA nội bộ, và phần bí mật dùng một lần. Định dạng chính xác: mục 08. UI hiển thị token đúng một lần.
3. Trên node, người dùng chạy `wb-daemon enroll` và dán token vào stdin (hoặc `--token-file`); token không bao giờ nằm trong argv (ADR-0017 điểm 6). Daemon sinh khoá riêng tại chỗ và tạo CSR.
4. Daemon kết nối listener node. Daemon chấp nhận server chỉ khi chuỗi chứng chỉ của server có gốc khớp dấu vân tay trong token, hostname khớp `WB_NODE_GATEWAY_URL` và EKU là `serverAuth` (verifier chuẩn của `rustls`, ADR-0017 điểm 3). Lúc này daemon chưa có chứng chỉ client.
5. Listener node chấp nhận handshake TLS không có chứng chỉ client (client auth tuỳ chọn ở tầng TLS). Tầng ứng dụng chỉ cho phép RPC enroll khi không có chứng chỉ; mọi RPC khác bị từ chối.
   - Điều này nới ADR-0002 điểm 2 ("chứng chỉ client bắt buộc"): bắt buộc chuyển từ tầng TLS lên tầng ứng dụng, cho mọi RPC trừ enroll. Bộ lọc là một tower layer (`Server::layer`), không phải `tonic` interceptor (interceptor không thấy tên method phía server). Một lỗi trong layer đó mở toàn bộ service cho client không chứng chỉ, nên layer phải fail closed (allowlist sinh từ descriptor, so đường dẫn đầy đủ, chỉ có `Enroll`) và có test riêng.
   - Đã xác minh bởi SP-03 với `tonic` 0.14.10 (`docs/p0/spikes/sp-03-tonic-tls.md`; macOS arm64, còn chạy lại trên Linux): một cổng nhận client có và không có chứng chỉ; handler đọc chứng chỉ peer bằng `Request::peer_certs()`, layer đọc được trước router. Chứng chỉ gắn với kết nối, không với từng request.
   - "Tuỳ chọn" nghĩa là "không có hoặc hợp lệ": chứng chỉ client sai (CA khác, hết hạn, EKU sai) bị từ chối ở TLS, kể cả khi gọi `Enroll`. Vì vậy `wb-daemon enroll` (gồm `--force`) luôn kết nối KHÔNG kèm identity cũ.
   - Phương án thay (listener thứ ba chỉ cho enroll) không cần, trừ khi lần chạy trên Linux cho kết quả khác.
   - Quyết định ghi ở ADR-0014 (accepted, điều kiện spike SP-03: đạt trên macOS arm64, còn chạy lại trên Linux trước khi đóng M0; PM duyệt 2026-12-14, ĐX-03; nó thu hẹp ADR-0002 điểm 2 mà Q-11 đã duyệt). security-reviewer phải xem layer lọc RPC.
6. Control plane kiểm token (còn hạn, chưa dùng), đánh dấu đã dùng, rồi mới parse CSR, ký (chỉ lấy public key), trả chứng chỉ client và chứng chỉ CA, rồi tạo hàng `ExecutionNode`. Node `shared` ở `pending` tới khi admin kích hoạt (ADR-0017 điểm 5).
7. Daemon ghi khoá, chứng chỉ và CA vào thư mục dữ liệu (quyền `0600`). Từ đây daemon chạy `wb-daemon run` qua mTLS đầy đủ.

```mermaid
sequenceDiagram
  actor O as Chủ node / Admin
  participant UI as Web UI
  participant S as wb-server
  participant D as wb-daemon
  O->>UI: tạo enrollment token (personal hoặc shared)
  UI->>S: tạo token
  S-->>UI: token {gateway URL, CA fingerprint, bí mật}
  O->>D: wb-daemon enroll (token qua stdin)
  D->>D: sinh khoá riêng, CSR
  D->>S: TLS không chứng chỉ client, chỉ RPC enroll (token, CSR)
  S->>S: kiểm và đánh dấu token, ký CSR, tạo ExecutionNode
  S-->>D: chứng chỉ client + CA
  D->>S: kết nối mTLS, mở bidi stream (ADR-0002)
```

Vô hiệu node: admin hoặc chủ node bấm vô hiệu trong UI. Lần kết nối kế tiếp bị từ chối, và stream đang mở bị đóng (ADR-0002 điểm 2).

## 8. Cấu hình compose tối thiểu (mục này sở hữu)

Dạng bảng; file compose thật là việc của ticket triển khai.

| Service | Image | Cổng | Volume | Biến và secret |
|---|---|---|---|---|
| `postgres` | Postgres chính thức, major 17 (tối thiểu 15: migration 0001 dùng `NULLS NOT DISTINCT` và tự từ chối bản cũ hơn; WB-001 §2.11). Bản vá và digest do ticket compose (M1) ghim | Không publish | `wb-pg-data` | Mật khẩu từ file secret của compose |
| `wb-server` | Image của repo, tag = phiên bản phát hành | `8080`, `8443` (local: chỉ publish lên `127.0.0.1`) | `wb-artifacts` tại `/var/lib/wb/artifacts` | Biến ở mục 9.1; khoá chủ từ file secret của compose |

- Migration chạy bằng một service một lần `wb-migrate` (cùng image, lệnh `wb-server migrate`, chỉ nó nhận `WB_MIGRATION_DATABASE_URL` của role chủ sở hữu), xong rồi thoát. Role ứng dụng `wb_app` (chỉ `LOGIN`) phải có trước khi `wb-migrate` chạy; role chủ sở hữu sở hữu database và không phải superuser (07 §5). `wb-server` phụ thuộc service đó hoàn tất (`service_completed_successfully`), chỉ có `WB_DATABASE_URL` của role ứng dụng (từ 2026-12-22 qua `WB_DATABASE_URL_FILE`, §9.1), kiểm phiên bản schema rồi mới mở listener (mục 07 §5, §7).
- Edge proxy không nằm trong compose của P0; operator tự đặt.
- Trạng thái ở M1 (`compose.yaml` của WB-004, ADR-0021): project `wb`; `postgres` ghim `postgres:17.12-trixie` theo digest; `wb-server` chỉ publish `127.0.0.1:${WB_HOST_PORT:-8080}`, chưa có cổng `8443`, volume `wb-artifacts` hay khoá chủ; mật khẩu ở `./secrets/` (thư mục 700, file 644). Image chứa bản build web ở `/srv/web` và compose đặt `WB_WEB_DIR=/srv/web` cho `wb-server`, nên stack compose phục vụ UI trên cùng cổng (WB-007 phần B, ADR-0025).
- Sao lưu là một bộ ba, phải lấy cùng thời điểm: dump Postgres, volume `wb-artifacts`, và khoá chủ. Khoá chủ cất riêng, không để chung với bản dump. Mất khoá chủ thì không đọc lại được API key đã mã hoá.

Cách lưu artifact: mặc định là thư mục trên máy control plane, địa chỉ theo hash nội dung (mục 07 §8; ĐX-34).

## 9. Bề mặt cấu hình của P0

Luật (đề xuất của kiến trúc sư):
- Biến môi trường và file cấu hình chỉ chứa cấu hình hạ tầng và công tắc bảo mật của cả cài đặt.
- Những thứ thuộc tenant nằm trong DB, chỉ đổi qua API và có audit: người dùng, project, execution policy, API key, node.
- Cấu hình cục bộ của daemon chỉ được thu hẹp những gì control plane cấp, không bao giờ nới ra.

### 9.1 `wb-server` (biến môi trường)

| Biến | Mặc định | Ý nghĩa |
|---|---|---|
| `WB_DATABASE_URL` | không có, bắt buộc | Chuỗi kết nối Postgres của role ứng dụng (chỉ DML, mục 07 §5). Lệnh `serve` và `admin create` đọc. M1 không có TLS tới Postgres (WB-003 T-11, mạng nội bộ của compose): `sslmode=require` bị từ chối lúc khởi động, lỗi nêu tên `sslmode`; `verify-ca`, `verify-full` và giá trị lạ không parse được, cũng bị từ chối; `disable`, `prefer` hoặc không ghi `sslmode` đều nối bằng văn bản rõ, và dòng log khởi động ghi rõ TLS tắt. Lỗi không bao giờ in URL (có mật khẩu); log chỉ ghi host, cổng và tên DB. Server ping DB một lần lúc khởi động, không tới được thì thoát 1 |
| `WB_DATABASE_URL_FILE` | không có | Thêm 2026-12-22 (WB-008 8A-37, PM duyệt). Đường dẫn tuyệt đối tới file chứa chuỗi kết nối ở dòng trên. `serve` và `admin create` cần **đúng một** trong hai biến; có cả hai hoặc không có biến nào thì thoát 1. File phải là file thường, group và người khác không ghi được, tối đa 4096 byte, tối đa một LF ở cuối. Lỗi nêu tên biến, không in đường dẫn hay nội dung. Compose dùng biến này với secret `wb_database_url`, nên URL không còn trong môi trường của tiến trình 1. Với cả hai cách, `serve` từ chối role là superuser hoặc có thể thành superuser, tạo được role, sở hữu database, schema chứa `audit_record` hoặc `audit_record`, hoặc sửa hay xoá được `audit_record` (8A-38) |
| `WB_MIGRATION_DATABASE_URL` | không có | Chuỗi kết nối của role chủ sở hữu. Chỉ lệnh `wb-server migrate` (và lệnh break-glass của ĐX-64, PM duyệt 2026-12-14) đọc biến này; server đang phục vụ từ chối khởi động nếu thấy nó trong môi trường của mình |
| `WB_MASTER_KEY_FILE` | không có; bắt buộc từ ticket đầu tiên dùng khoá chủ (M1 không đọc, WB-003 T-12) | Đường dẫn file khoá chủ cho envelope encryption (ADR-0007). Dùng file (secret của compose) thay vì biến chứa thẳng giá trị, vì biến môi trường lộ qua `docker inspect`. KMS để sau |
| `WB_AUDIT_KEY_FILE` | không có; bắt buộc khi bật chuỗi audit (sau DoD, ĐX-62) | File khoá HMAC của chuỗi audit (mục 08 §12). Cất riêng khỏi bản dump DB. M1 không đọc: chuỗi tạm không khoá (ADR-0020) |
| `WB_RECONNECT_BACKOFF_MAX_MS`, `WB_HEARTBEAT_MS`, `WB_LEASE_HEARTBEATS`, `WB_EVIDENCE_WAIT_LEASES`, `WB_EVIDENCE_WAIT_MAX`, `WB_RECONCILE_TIMEOUT_LEASES`, `WB_RECONCILE_TIMEOUT_MAX`, `WB_KILL_GRACE_MS`, `WB_EVENT_ACK_TIMEOUT_MS` | `60000`, `15000`, `3`, `4`, `24h`, `2`, `30m`, `15000`, `30000` | Tham số thời gian của mục 05 §10. `WB_RECONNECT_BACKOFF_MAX_MS` và `WB_EVENT_ACK_TIMEOUT_MS` được gửi xuống daemon trong `Welcome` (ADR-0018), `WB_KILL_GRACE_MS` trong `CANCEL_EXECUTION` và `DISPATCH_TASK`, nên test rút được thời gian của daemon mà không cần cấu hình node |
| `WB_NODE_EVENT_RATE`, `WB_MAX_INFLIGHT_EVENTS`, `WB_NODE_BOOT_STREAMS_PER_HOUR`, `WB_NODE_QUARANTINE_PER_HOUR`, `WB_NODE_QUOTA_WINDOW` | `2000`, `5000`, `20`, `1000`, `1h` | Điều khiển luồng và quota theo node (mục 06 §5.1); `WB_MAX_INFLIGHT_EVENTS` gửi xuống daemon trong `Welcome`. Test rút cửa sổ còn 60 s |
| `WB_PUBLIC_URL` | không có, bắt buộc với `serve` (`admin create` và `migrate` không cần: `admin create` tự đặt giá trị giữ chỗ, `migrate` không đọc; ghi rõ 2026-12-15, WB-003 A-2) | URL người dùng mở. Dùng cho cookie và kiểm `Host`, `Origin` (mục 08 §11). Luật HTTPS ở mục 5.2. Từ M1 (WB-003 3A-03): dạng `https://host[:cổng]`, hoặc `http://` chỉ khi host là `127.0.0.1` hay `localhost`; không path ngoài `/`, không query, không user info; sai thì `serve` thoát 1 |
| `WB_HTTP_ADDR` | `127.0.0.1:8080` (đổi 2026-12-15 sau review phần A của WB-003; trước là `0.0.0.0:8080`) | Địa chỉ bind của listener UI. Chạy native mặc định chỉ nghe loopback; container và compose đặt rõ `0.0.0.0:8080` (WB-004) |
| `WB_WEB_DIR` | không có (không có UI; đường dẫn lạ trả 404 JSON như trước); `compose.yaml` đặt `/srv/web` | Đường dẫn tuyệt đối tới bản build của `apps/web` (`apps/web/dist`), chỉ `serve` đọc (WB-005, ADR-0024). Lúc khởi động, trước khi mở DB và bind: nạp `index.html` (bắt buộc, tối đa 1 MiB) và mọi file thường trong `assets/` (phẳng, tối đa 2000 file, tổng 64 MiB) vào bộ nhớ; sau đó không đọc đĩa nữa, đổi bản build phải khởi động lại. Từ chối khởi động, thoát 1, lỗi nêu tên biến, khi: rỗng hoặc không tuyệt đối, thiếu `index.html`, có symlink, hard link hoặc thư mục con trong `assets/`, tên file ngoài mẫu, phần mở rộng ngoài bảng kiểu (`.map` cũng bị từ chối). Header của response tĩnh: mục 08 §11 |
| `WB_GRPC_ADDR` | `127.0.0.1:8443` (đổi 2026-12-22, WB-008, cùng lý do với `WB_HTTP_ADDR`; trước là `0.0.0.0:8443`) | Địa chỉ bind của listener node; container và compose đặt rõ `0.0.0.0:8443` |
| `WB_NODE_CONNECTIONS_PER_ADDRESS` | `32` (1 đến 256) | Số kết nối node mở cùng lúc từ một địa chỉ (IPv6: một /64), WB-008 8B-16. Tổng mọi địa chỉ luôn là 256, nên đặt 256 là tắt giới hạn theo địa chỉ. Tính hai chỗ cho mỗi daemon (kết nối cũ có thể còn giữ chỗ khi daemon nối lại): tăng khi hơn khoảng 15 daemon tới server qua một địa chỉ chung (NAT, edge L4, cổng publish của container). Sau một địa chỉ chung, một client không có chứng chỉ có thể chiếm hết chỗ của địa chỉ đó; đặt 256 thì nó chiếm được cả listener |
| `WB_NODE_GATEWAY_URL` | không có, bắt buộc | Địa chỉ daemon quay tới. Được ghi vào token và vào SAN của chứng chỉ server |
| `WB_ARTIFACT_DIR` | `/var/lib/wb/artifacts` | Thư mục artifact |
| `WB_CLI_LOGIN_ENABLED` | `true` | Công tắc `cli-login` cho cả cài đặt (ADR-0007, Q-19) |
| `WB_API_KEY_TO_PERSONAL_NODES` | `false` | Cho phép gửi API key của cài đặt tới node cá nhân (ADR-0007) |
| `WB_API_KEY_RELAY_VERIFIED` | `false` | Operator bật khi SP-02 câu 10 đạt trên phiên bản CLI ghim. Tắt: `api-key` chỉ cho người submit có `secret.write`, key trong môi trường worker. Bật: key chỉ qua relay credential (ADR-0016 điểm 6, mục 08 §4) |
| `WB_LOG_LEVEL`, `WB_LOG_FORMAT` | `info`, `json` | Nội dung log: mục 09. Giá trị: `error`, `warn`, `info`, `debug`, `trace`; `json` hoặc `text` |
| `WB_METRICS_TOKEN` | trống | Bearer token cho `/metrics` (mục 09 §9). Trống thì `/metrics` trả 404. Không trống thì phải dài ít nhất 32 ký tự, nếu không `serve` thoát 1 và nêu tên biến (WB-003, 2026-12-15). Token chỉ mở metric (không có id run hay dữ liệu tenant, mục 09 §7), nên biến môi trường chấp nhận được |
| `WB_SESSION_ABSOLUTE_TTL_SECONDS` | `43200` | Hạn tuyệt đối của session (12 giờ), số nguyên 1 đến 604800 (WB-003 T-3; mục 08 §11) |
| `WB_SESSION_IDLE_TTL_SECONDS` | `1800` | Hạn nhàn rỗi của session (30 phút), số nguyên 1 đến 86400, không lớn hơn hạn tuyệt đối (WB-003 T-3) |
| `WB_LOGIN_FAIL_LIMIT` | `5` | Số lần đăng nhập sai liên tiếp của một email trước khi bị chậm dần (WB-003 T-6; mục 08 §11). Số nguyên 1 đến 1000000; bộ test nâng lên, trừ test của 3A-17 |
| `WB_LOGIN_ADDR_PER_MINUTE` | `20` | Số lần thử đăng nhập tối đa của một địa chỉ trong 60 giây (WB-003 T-6). Số nguyên 1 đến 1000000 |
| `WB_FAILPOINTS` | trống | Chỉ có trong bản build với feature `failpoints` (mục 10 §7.3, FJ-5); bản phát hành không đọc biến này. Danh sách tên failpoint cách nhau bằng dấu phẩy (WB-003 T-14). Từ 2026-12-15: feature này không biên dịch được ở bản release (`compile_error!` khi tắt `debug_assertions`); `serve` của bản có feature ghi một dòng log `warn` liệt kê failpoint đang bật |

Ở M1 server chỉ đọc các biến của hợp đồng 2.3 trong `docs/specs/WB-003-tasks.md`, cộng `WB_WEB_DIR` từ WB-005; các biến khác của bảng này vào cùng ticket dùng chúng, biến `WB_` lạ bị bỏ qua. Lỗi cấu hình nêu tên biến, không bao giờ in giá trị. `serve` và `admin create` thoát 1 nếu thấy `WB_MIGRATION_DATABASE_URL` trong môi trường của mình (WB-003 3A-01).

Lệnh của `wb-server` (WB-003 T-5, PM duyệt 2026-12-15): `serve` (chạy server), `migrate`, `admin create --email <email> --display-name <tên>`, `openapi`, `--version`. Không có tham số hoặc tham số lạ: in cách dùng ra stderr, thoát 2. Mã thoát: 0 thành công, 1 lỗi lúc chạy hoặc cấu hình, 2 sai cách dùng. Thêm 2026-12-24 (WB-009; đã dựng, chưa nghiệm thu): `break-glass redact` và `break-glass search` (mục 08 §12a). Trên compose chúng chạy trong container một lần của `wb-migrate`, không trong container của `serve`.

Tạo admin đầu tiên (đã duyệt Q-22; căn chỉnh 2026-12-15 theo WB-003 T-5, cùng mục 08 §11 và ADR-0010): operator chạy `wb-server admin create` trong container. Mật khẩu không bao giờ nằm trong tham số dòng lệnh. Khi stdin là terminal, lệnh hỏi mật khẩu hai lần, không hiện ký tự gõ, hai lần khác nhau thì từ chối; khi stdin không phải terminal (script, pipe), lệnh đọc đúng một dòng từ stdin. Lệnh tạo một user `active` có `is_installation_admin`, ghi audit `user.created` với `actor_type` `system`. Admin cài đặt chỉ tạo được bằng lệnh này (WB-003 PM-4 (a)); API chỉ tạo user thường. Không in mật khẩu hay token cài đặt ra log, vì luật "không secret trong log" (đề xuất của kiến trúc sư).

### 9.2 `wb-daemon` (file `daemon.toml` trong thư mục dữ liệu của daemon)

Ghi chú 2026-12-24 (WB-009, sửa cùng ngày theo WB-010 phần B): từ phần B daemon đọc `daemon.toml` nếu có, và chỉ hai khoá: `max_workers` và `[adapters.<frameworkId>] binary`. Các khoá khác trong bảng là thiết kế cho các ticket sau. Ngoài file này, cấu hình chỉ có `--data-dir`, biến `WB_DAEMON_DATA_DIR` và những gì `enroll` ghi lại. System unit phải ghi rõ `--data-dir /var/lib/wb-daemon`, và `enroll` dùng cùng thư mục đó, vì systemd được cho là đặt `HOME` cho user của unit nên mặc định dưới đây không áp dụng (chưa kiểm).

| Khoá | Ý nghĩa |
|---|---|
| `control_plane.url` | Lấy từ token lúc enroll |
| `upstream_proxy` | URL proxy công ty (tuỳ chọn). Dùng cho đường B2, và làm upstream của egress proxy |
| `max_workers` | Số worker đồng thời; được báo lên làm capacity. 1 đến 64, mặc định 1. Đọc từ WB-010 phần B |
| `[adapters.<frameworkId>] binary` | Đường dẫn tuyệt đối của CLI agent (PH-03, ĐX-45). Không đặt thì daemon không báo adapter đó và không tự tìm. Đọc từ WB-010 phần B. Phần B chỉ đọc khoá này và `max_workers`; khoá khác làm daemon từ chối khởi động |
| `isolation.allowed` | Tập con của các hồ sơ mà node đáp ứng. Chỉ thu hẹp được |
| `container.socket` | Socket của Docker hoặc Podman (tuỳ chọn) |
| `container.images` | Bảng `frameworkId` sang tham chiếu image cho hồ sơ `container` (`02-component-module-boundary.md` mục 8.1). Image nên ghim bằng digest |
| `workspace_root`, `data_dir` | Nơi đặt workspace; nơi đặt khoá, chứng chỉ, spool |

Thư mục dữ liệu mặc định: `~/Library/Application Support/wb-daemon` (macOS), `$XDG_STATE_HOME/wb-daemon`, không có biến đó thì `$HOME/.local/state/wb-daemon` (Linux, user), `/var/lib/wb-daemon` (Linux, system unit, khi cả hai biến không có đường dẫn tuyệt đối). Heartbeat, lease, trần backoff kết nối lại và các mốc thời gian khác do control plane quyết và gửi trong `Welcome`, không nằm trong file này (ADR-0002, ADR-0005, ADR-0018). P0 không có khoá `transport`: chỉ có đường stream (ADR-0019, proposed, ĐX-63).

Bổ sung 2026-12-25 (WB-010 phần C; file và hướng dẫn cài làm ở C-02 và C-09): node Linux muốn có hồ sơ `process` cần `wb-worker` nằm cạnh `wb-daemon`, và trên Ubuntu 24.04 cần một bước của người quản trị máy: cài một lần, bằng quyền root, file AppArmor `wb-daemon.apparmor` cho đúng đường dẫn `/usr/local/bin/wb-daemon` (ADR-0029 điểm 4). Binary ở đường dẫn khác không được file này cho phép. Khoá `upstream_proxy` ở bảng trên vẫn chưa được đọc: có nó thì daemon từ chối khởi động.

Bổ sung 2026-12-25 (WB-010 phần D, trạng thái ở `docs/specs/WB-010.md`): hồ sơ `container` dùng các khoá `[container] socket`, `[container] accept_rootful` (mặc định `false`) và `[adapters.<frameworkId>] image`. Khoá `image` thay cho `container.images` ở bảng trên, và chỉ nhận id của image (`sha256:` và 64 chữ số hex), không nhận tên hay tag. Một adapter có `binary` hoặc `image`, không có cả hai. Chi tiết: `docs/specs/WB-010-tasks-d.md` 1.7.

## 10. Phiên bản và nâng cấp trong P0 (đề xuất của kiến trúc sư)

Một số phiên bản `MAJOR.MINOR.PATCH` chung cho `wb-server`, `wb-daemon`, `wb-worker`, bản build web và image.

Luật lệch phiên bản. Đây là cách chứng minh AP-10: control plane và node nâng cấp độc lập trong một khoảng cho phép.
- `wb-server` ở phiên bản `N.M` nhận daemon cùng `MAJOR` và có `MINOR` là `M` hoặc `M-1`. Daemon ngoài khoảng này bị từ chối ngay ở handshake, kèm lý do, và UI hiện lý do đó.
- Handshake mang phiên bản binary và phiên bản schema của giao thức. Quy tắc phiên bản schema: `06-event-protocol.md`.
- `wb-worker` luôn cùng phiên bản với daemon spawn nó. Hai binary đi chung một archive; image `container` dùng tag bằng phiên bản daemon. Daemon kiểm phiên bản worker lúc khởi động. (Ghi chú 2026-12-24: WB-010 phần B chưa làm bước kiểm này; daemon chỉ kiểm `ipc_version` trong `Hello` của mỗi worker. Ghi chú 2026-12-25: bước này làm ở phần C, C-10. Khi có mục `[adapters.*]`, daemon chạy `wb-worker --version` lúc khởi động; lệch phiên bản thì không báo adapter và hồ sơ nào, và `status` nêu lý do.)

Thứ tự nâng cấp:
1. Sao lưu bộ ba (mục 8).
2. Nâng `wb-server`. Trước khi khởi động server, lệnh `wb-server migrate` (role chủ sở hữu) chạy migration đánh số, chỉ tiến (ADR-0004), dưới một advisory lock của Postgres. `wb-server` từ chối khởi động nếu schema trong DB khác phiên bản binary cần. Không hạ cấp `wb-server` sau khi migration đã chạy; muốn lùi thì khôi phục bản sao lưu. Workflow đang chạy sống qua restart (AC-10, mục 05).
3. Nâng từng daemon: drain trước (ngừng nhận dispatch mới, chờ worker đang chạy tới hạn; ngữ nghĩa do mục 04 chốt), rồi thay binary và khởi động lại. Spool giữ nguyên qua restart (ADR-0005).
4. Vỏ Tauri không cần nâng cùng lúc, vì UI tải từ control plane (mục 6.2).

P0 không có tự cập nhật cho daemon hay Tauri.

## 11. Đề xuất mới trong mục này (đã gộp vào `00-gaps.md`: ĐX-03, ĐX-04, ĐX-05, ĐX-06, ĐX-07, ĐX-08, ĐX-12, ĐX-37; ADR-0011, ADR-0012, ADR-0014)

- Listener node chỉ hỗ trợ đường TLS passthrough. Edge L7 kết thúc TLS không được hỗ trợ cho daemon trong P0 (mục 4.2). Mục này thu hẹp ghi chú Cloudflare trong ADR-0002.
- RPC enroll là RPC duy nhất chạy được khi chưa có chứng chỉ client. Daemon tin server ở lần đầu nhờ dấu vân tay CA trong token (mục 7). Đề xuất này nới ADR-0002 điểm 2 (mTLS bắt buộc ở tầng TLS chuyển thành bắt buộc ở tầng ứng dụng); security-reviewer phải xem bộ lọc RPC (tower layer, SP-03).
- Node dùng chung chỉ chạy Linux trong P0 (mục 4.3).
- Giá trị secret không bao giờ đi qua outbox, event hay spool. Daemon lấy giá trị theo yêu cầu, gắn với lease và `fence` (mục 5.2).
- Tauri tải UI từ control plane thay vì đóng gói bản build (mục 6.2). Mục này thu hẹp ADR-0006.
- Windows: daemon Linux chạy trong WSL2, chỉ hồ sơ `container`. Daemon chạy trong container không được hỗ trợ (mục 3, 4.3).
- Node dùng chung clone repo bằng daemon; token git không vào worker (mục 5.4).
- Luật lệch phiên bản N và N-1, cùng thứ tự nâng cấp (mục 10). P0 chạy một bản `wb-server`.

## Quyết định mở

- Mở hồ sơ `process` trên WSL2: chờ kiểm Landlock trong kernel WSL2 (**Chưa xác minh**). Không chặn P0.
- `cli-login` trong `container` trên node cá nhân Linux (mount nơi lưu đăng nhập của CLI): chưa thiết kế, không làm trong P0. Mở lại nếu người dùng cần chạy repo không tin cậy bằng gói thuê bao.
- Hỗ trợ edge L7 cho listener node (chuyển danh tính chứng chỉ client qua header từ edge tin cậy): chỉ làm khi có khách hàng bắt buộc dùng Cloudflare hoặc ALB.
