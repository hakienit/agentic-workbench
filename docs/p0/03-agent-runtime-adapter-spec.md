# 03. Agent runtime contract và adapter spec

Phiên bản: bản nháp phase 1, 2026-12-14; thuộc baseline v1.0 đã duyệt 2026-12-14. Nhãn "proposed" của ADR-0008 đến ADR-0019 và "chờ PM" của mục ĐX nhóm (i) còn sót trong mục này có trước lần duyệt nhóm (i); trạng thái hiện hành là dòng Status của ADR và `00-overview.md` §3. Thuật ngữ theo glossary của `00-overview.md`. Nguồn: `source-details.md` §2 (gọi tắt "source"), research §4, ADR-0001, ADR-0003, ADR-0005, ADR-0007.

Mục này sở hữu: trait `AgentFrameworkAdapter` và các kiểu đi kèm, trường `AgentExecutionInput/Output`, giao thức adapter (stdio giữa worker và tiến trình agent), luật subagent, contract test trên bản ghi NDJSON. Mục này không làm: nội dung sandbox (`08-security-sandbox.md`), spawn và giám sát worker, IPC daemon và worker (`04-daemon-worker-process.md`), bảng chuyển trạng thái (`05-workflow-state-machine-durable-execution.md`), envelope và tên RPC (`06-event-protocol.md`), bảng lỗi và retry (`09-error-handling-observability.md`).

## 0. Quyết định nền

- Đã duyệt (2026-12-14): D-04 (trait giữ hình dạng source, trong worker, mỗi triển khai nói stdio với tiến trình agent con), D-05 (`AgentFrameworkId` thêm `claude-code`, `codex`; `acp` là triển khai adapter, không phải `frameworkId`), D-06 (trường thêm vào input), D-07 (subagent có bản ghi `AgentExecution` con), Q-13 (subagent P0 là subagent nội bộ framework trong cùng worker), Q-09 (thêm AC-17 với đúng một loại cổng duyệt: lệnh shell cần duyệt), Q-23 (hai hàng lỗi bổ sung).
- ADR-0001 phần 2 và 3 đã accepted theo Q-24 (D-04, D-05); phần 4 và 5 vẫn "proposed"; mục này viết theo đó. Mục 11.4 thu hẹp phần 4 (ĐX-25 trong `00-gaps.md`).
- Mọi kiểu con mà source bỏ ngỏ (`AgentError`, `ToolDefinition`, `Permission`, `ResourceUsage`, `AgentExecutionContext`, `AdapterHealth`) là **đề xuất của kiến trúc sư**.
- Luật bằng chứng: chi tiết giao thức của Claude Code và ACP chỉ được coi là sự kiện khi research §4 nêu. Mọi chi tiết khác mang nhãn **Chưa xác minh**. Nguồn sự thật cuối cùng là bản ghi NDJSON thu từ đúng phiên bản CLI đã ghim (mục 13).

## 1. Vị trí trong hệ thống

```mermaid
flowchart LR
  D[wb-daemon] -- "IPC (mục 04)" --> RT
  subgraph SB[Sandbox của execution - mục 08]
    subgraph W[wb-worker]
      RT[worker runtime: EventSink, ToolGate, ArtifactSink, SubagentRegistry]
      AD[AgentFrameworkAdapter: claude_code hoặc acp]
      RT --> AD
    end
    AG[Tiến trình agent: claude, codex-acp, agent ACP tự viết]
    AD -- "giao thức adapter: stdin/stdout" --> AG
    AG -- "tool có sẵn của framework" --> FS[(workspace)]
    AG -- "mạng" --> EP[egress proxy của daemon]
  end
```

Luật:
- Worker runtime là mã của platform. Adapter là mã của platform. Tiến trình agent là mã của bên thứ ba, hành vi không tin cậy (ADR-0001 Consequences).
- Adapter không thấy daemon, mạng, Postgres hay command. Adapter chỉ thấy `AgentExecutionInput` và `AgentExecutionContext`.
- Adapter được biên dịch tĩnh vào `wb-worker`. Không có nạp plugin động trong P0 (tránh anti-pattern trừu tượng hoá sớm). Thêm adapter là thêm module trong `wb-worker::adapter` và một dòng đăng ký.

## 2. Trait `AgentFrameworkAdapter`

Hình dạng giữ đúng source (D-04). Viết bằng Rust; tên đổi sang snake_case theo quy ước Rust.

```rust
#[async_trait::async_trait]
pub trait AgentFrameworkAdapter: Send + Sync {
    /// Một giá trị AgentFrameworkId; một triển khai có thể đăng ký nhiều lần với frameworkId khác nhau.
    fn framework_id(&self) -> AgentFrameworkId;

    /// Kiểm tra thuần, không IO, không spawn. Chạy trong worker trước execute.
    fn validate(&self, input: &AgentExecutionInput) -> Result<(), AgentError>;

    /// Chạy một AgentExecution tới khi xong. Luôn trả Output; không panic, không trả Err.
    /// Lỗi được chuẩn hoá vào Output.error.
    async fn execute(&self, input: AgentExecutionInput, ctx: AgentExecutionContext) -> AgentExecutionOutput;

    /// Yêu cầu dừng có ân hạn. Trả về ngay; execute kết thúc với status Cancelled.
    async fn cancel(&self, execution_id: ExecutionId) -> Result<(), AgentError>;

    /// Không chạy mô hình, không đọc credential. Chi phí thấp, gọi được nhiều lần.
    async fn health_check(&self) -> AdapterHealth;
}
```

Bổ sung 2026-12-24 (WB-010 phần A, `docs/specs/WB-010-tasks.md` 2.4, 2.8; chưa xây): bản đầu dùng `async fn` có sẵn của Rust thay `async_trait`, vì chỉ có một adapter; xét lại ở SP-05. Tripwire của mục 6 chờ lời từ chối của chính CLI tối đa 2 s rồi mới kill. `framework_detail` chỉ nằm trong transcript. Việc worker tự kiểm lại result theo schema (mục 11.1) chưa làm ở phần A, quyết trước AT-11 (h).

Đăng ký trong P0 (đề xuất của kiến trúc sư):

| `frameworkId` | Triển khai adapter | Tiến trình agent | Chế độ credential cho phép | Trạng thái |
|---|---|---|---|---|
| `claude-code` | `claude_code` | `claude` nguyên bản đã cài trên node hoặc trong image | `cli-login`, `api-key` | giao trong P0 (AC-07) |
| `codex` | `acp` | `codex-acp` (cần Node) | chỉ `api-key` (ADR-0007 điểm 4) | spike |
| `custom` | `acp` | lệnh nằm trong allowlist cấu hình của node | `api-key` hoặc không cần credential | spike |
| `native`, `langgraph`, `crewai`, `openai-agents` | không có | | | giữ chỗ (D-05) |

Với `custom`, `AgentDefinition` chỉ được chọn một lệnh có tên trong allowlist `[adapters.custom]` của daemon. Lý do: lệnh tuỳ ý trong định nghĩa agent là thực thi mã tuỳ ý trên node.

Ai gọi gì:
- `health_check`: daemon chạy `wb-worker --capabilities` (tên lệnh theo `02-component-module-boundary.md`; lịch chạy ở mục 04). Worker gọi `health_check` của từng adapter đã đăng ký. Kết quả thành capability của node.
- `validate`, `execute`, `cancel`: worker runtime gọi trong một attempt. Một worker chỉ gọi `execute` đúng một lần.
- Control plane không có mã adapter. Control plane chỉ kiểm hình dạng `AgentDefinition` (mục 07) và khớp capability (mục 05).

## 3. Kiểu dữ liệu

Kiểu nằm trong `wb-domain` (không IO) để control plane dựng input và worker dùng chung một định nghĩa; bản trên dây là protobuf của mục 06.

### 3.1 `AgentExecutionInput`

```rust
pub struct AgentExecutionInput {
    // Trường của source (§2)
    pub execution_id: ExecutionId,
    pub task_id: TaskId,
    pub agent_definition_id: AgentDefinitionId,
    pub prompt: String,                       // văn bản task do người dùng hoặc workflow đưa; không chứa secret
    pub context: serde_json::Map<String, Value>, // dữ liệu, không phải chỉ thị; tối đa 256 KiB
    pub tools: Vec<ToolDefinition>,           // suy ra từ policy snapshot (D-06)
    pub permissions: Vec<Permission>,         // suy ra từ policy snapshot (D-06)
    pub timeout_ms: u64,
    // Thêm theo D-06 (đã duyệt)
    pub attempt: u32,
    pub fence: u64,
    pub policy_snapshot_id: PolicySnapshotId,
    pub workspace_path: PathBuf,              // gốc workspace của attempt; daemon điền trước khi gửi Start (bố cục: mục 04 §5)
    pub credential_mode: CredentialMode,      // CliLogin | ApiKey
    // Thêm mới, ngoài D-06: khác biệt D-09 (PM duyệt 2026-12-14, ĐX-01, `00-gaps.md`)
    pub agent_definition: AgentDefinitionSpec,
}

pub struct AgentDefinitionSpec {
    pub version: u32,                         // phiên bản đóng băng lúc tạo AgentExecution (E2 của mục 05)
    pub framework_id: AgentFrameworkId,
    pub model: Option<String>,                // None = mặc định của framework
    pub system_prompt: Option<String>,
    pub max_turns: Option<u32>,
    pub output_schema: Option<Value>,         // JSON Schema của result
    pub subagents: Vec<SubagentSpec>,         // một cấp; SubagentSpec không có trường subagents
    pub framework_options: serde_json::Map<String, Value>, // riêng từng adapter, adapter validate
}

pub struct SubagentSpec { pub name: String, pub description: String, pub prompt: String, pub tools: Vec<String> }
```

Luật:
- `tools` và `permissions` là phép chiếu của policy snapshot, do control plane tính khi tạo `AgentExecution` (E2 của mục 05), cùng bước đóng băng snapshot (mục 08 §3). Dispatcher chỉ chép chúng vào `DISPATCH_TASK`. Worker không tự thêm. Mục 08 sở hữu schema snapshot; nếu tên trường ở đây lệch với mục 08 thì mục 08 thắng.
- Snapshot là nguồn quyền duy nhất khi áp; sandbox, proxy và cổng shell đọc snapshot. Phép chiếu không bao giờ mở rộng quyền (WB-001 §10, D30):
  - `policySnapshotId` và `credentialMode` của input phải bằng `id` và `credential.mode` của snapshot đi kèm. Chuyển đổi proto kiểm việc này.
  - `authorization.policySnapshotId` của command, nếu có, cũng phải bằng `id` của snapshot.
  - Worker runtime kiểm `tools` và `permissions` là tập con của snapshot trước `validate`. Bảng của phép chiếu ở mục 08 §3 (2026-12-24); luật kiểm của worker ở `docs/specs/WB-010-tasks.md` 2.3.
- `context` chứa tham chiếu project (ví dụ `repo.path`, `repo.commit`, `project.name`). Adapter đưa `context` vào prompt trong khối có nhãn "dữ liệu"; không bao giờ ghép làm chỉ thị hệ thống.
- `agent_definition` là thêm mới: source chỉ có `agentDefinitionId`, mà adapter cần nội dung định nghĩa (model, subagent, schema output) và worker không truy cập control plane. Phương án thay là để daemon gửi định nghĩa trong IPC rồi adapter đọc qua context; cách đó giấu một đầu vào thật khỏi hợp đồng, nên không chọn.

### 3.2 `AgentExecutionOutput` (giữ đúng source, G-04)

```rust
pub struct AgentExecutionOutput {
    pub execution_id: ExecutionId,
    pub status: OutputStatus,          // Completed | Failed | Cancelled
    pub result: Option<Value>,         // văn bản: {"text": "..."}; có output_schema: object đã kiểm schema
    pub error: Option<AgentError>,     // có khi và chỉ khi status = Failed
    pub usage: Option<ResourceUsage>,
}
```

Luật:
- `result` đi trong `output` của `EXECUTION_COMPLETED`, nên theo giới hạn 64 KiB của `06-event-protocol.md` mục 10. Lớn hơn thì worker ghi toàn bộ vào `out/result.json` (evidence) và `result` chỉ giữ `{"evidencePath": "result.json", "truncated": true}`, hoặc `{"truncated": true}` khi `result.json` chưa được khai báo. Hash của `result.json` chỉ có trong `EVIDENCE_CREATED` và trong hàng evidence (ADR-0033 điểm 13). Worker luôn ghi `out/result.json`, kể cả khi result nhỏ.
- Evidence và subagent không nằm trong Output. Chúng đi qua `EVIDENCE_CREATED` và `AGENT_DELEGATED` (G-04).
- Output là báo cáo của worker. Control plane quyết trạng thái `AgentExecution` và `WorkflowTask` (AP-01; mục 05).

### 3.3 Kiểu con (đề xuất của kiến trúc sư)

**`ToolDefinition`**: một tool agent được thấy.

```rust
pub struct ToolDefinition {
    pub name: String,                 // tên chuẩn của platform: fs.read, fs.write, shell.exec, net.fetch, agent.delegate, platform.<tên>
    pub kind: ToolKind,               // FrameworkBuiltin | Platform
    pub framework_names: Vec<String>, // tên trong framework, do adapter điền (Claude Code: "Read", "Bash", ...)
    pub description: Option<String>,
    pub input_schema: Option<Value>,  // bắt buộc với Platform
    pub timeout_ms: Option<u64>,
    pub approval: ApprovalMode,       // Never | Required (P0: chỉ shell.exec dùng Required)
}
```

Tên chuẩn là từ vựng đóng của platform. Adapter giữ bảng ánh xạ tên chuẩn sang tên của framework. Tool của framework không có trong bảng ánh xạ thì bị từ chối (fail closed).

**`Permission`**: một luật đã phẳng hoá từ policy snapshot.

```rust
pub struct Permission {
    pub resource: ResourceKind, // Filesystem | Network | Shell | Tool | Secret
    pub target: String,         // đường dẫn (tương đối workspace, hoặc tuyệt đối), host:cổng, lệnh chính xác, tên tool chuẩn, tên SecretRef; cách viết: mục 08 §3, phép chiếu
    pub access: Access,         // Read | Write | Execute | Connect | Use
    pub effect: Effect,         // Allow | Deny | Ask
}
```

Deny thắng Allow; không có luật khớp nghĩa là Deny. `Ask` nghĩa là cần duyệt; P0 chỉ dùng `Ask` cho `Shell` (Q-09). Permission dùng cho hai việc: adapter dịch sang cấu hình của framework, và `ToolGate` quyết định cho tool của platform (mục 6). Ranh giới thật vẫn là sandbox (mục 08).

**`AgentError`**

```rust
pub struct AgentError {
    pub code: AgentErrorCode,
    pub message: String,                    // đã redact, tối đa 2 KiB, đọc được cho người
    pub retryable: bool,                    // gợi ý của adapter; quyết định retry thuộc mục 05, 09
    pub framework_detail: Option<FrameworkDetail>, // mã và trích đoạn gốc, đã redact, tối đa 4 KiB; không dùng để rẽ nhánh
}
```

Tên trên dây dùng dạng có dấu chấm, cùng kiểu với các mã mà `08-security-sandbox.md` đã dùng (`tool.timeout`, `limit.wall_clock`, `policy.unsupported`). Mục 09 sở hữu danh mục mã đầy đủ; bảng dưới là phần của adapter.

| `AgentErrorCode` | Tên trên dây | Khi nào | Hàng trong bảng lỗi (source §4, G-23) | `retryable` mặc định |
|---|---|---|---|---|
| `InvalidInput` | `input.invalid` | `validate` thất bại | Framework exception | false |
| `PolicyUnsupported` | `policy.unsupported` | snapshot đòi thứ adapter không cưỡng chế được (ví dụ `shell.mode = approval` khi không có cổng duyệt, mục 6) | Vi phạm policy (bổ sung, Q-23) | false |
| `RuntimeUnavailable` | `runtime.unavailable` | không tìm thấy CLI, phiên bản dưới mức ghim, thiếu runtime Node/Python | Framework exception | true (node khác) |
| `CredentialUnavailable` | `credential.unavailable` | CLI báo chưa đăng nhập, key bị từ chối | Framework exception | false (cần người) |
| `ProviderUnavailable` | `provider.unavailable` | nhà cung cấp mô hình lỗi 5xx, quá tải, rate limit | LLM provider unavailable | true |
| `ToolTimeout` | `tool.timeout` | một tool vượt `timeout_ms` của nó | Tool timeout | true |
| `ExecutionTimeout` | `limit.wall_clock` | cả execution vượt `timeout_ms` | Tool timeout (cùng cách xử lý: huỷ và báo cáo) | false |
| `PolicyViolation` | `policy.violation` | tripwire thấy tool bị cấm được dùng, hoặc sandbox chặn hành động bắt buộc | Vi phạm policy (bổ sung, Q-23) | false |
| `AgentNoResult` | `agent.no_result` | hết `max_turns`, output sai schema, agent từ chối | Agent không đạt kết quả (bổ sung, Q-23) | true |
| `ProtocolError` | `protocol.error` | tiến trình agent nói sai giao thức adapter | Framework exception | false |
| `FrameworkCrashed` | `framework.crashed` | tiến trình agent thoát bất thường | Framework exception | true |

Cancelled không phải lỗi: `status = Cancelled`, `error = None`. Worker crash, worker mồ côi, node tắt và lỗi sandbox không có mã ở đây vì adapter không tự báo được; daemon hoặc worker runtime báo bằng mã của tầng thực thi (`04-daemon-worker-process.md` mục 11).

**`ResourceUsage`**

```rust
pub struct ResourceUsage {
    pub wall_clock_ms: u64,              // worker đo, từ spawn agent tới khi agent thoát
    pub cpu_ms: Option<u64>,             // worker đo qua rusage của tiến trình con sau wait
    pub max_rss_bytes: Option<u64>,      // như trên
    pub models: Vec<ModelUsage>,         // framework báo; rỗng nếu framework không báo
    pub cost_micro_usd: Option<u64>,     // con số framework tự báo; không phải hoá đơn
    pub turns: Option<u32>,
    pub tool_calls: u32,                 // worker đếm từ AGENT_TOOL_CALL
    pub tool_calls_denied: u32,
    pub subagents: u32,
    pub attribution: UsageAttribution,   // Exact | ParentTotalOnly | Unavailable
}
pub struct ModelUsage { pub model: String, pub input_tokens: u64, pub output_tokens: u64,
                        pub cache_read_tokens: Option<u64>, pub cache_write_tokens: Option<u64> }
```

Số tiền là số nguyên micro-USD, không dùng float. Với `cli-login`, con số tiền do CLI tự ước lượng; UI phải ghi rõ "framework báo".

**`AgentExecutionContext`**: dịch vụ worker runtime cấp cho adapter.

```rust
pub struct AgentExecutionContext {
    pub correlation_id: CorrelationId,
    pub events: EventSink,          // adapter phát AgentEvent có kiểu; sink điền envelope (streamId, seq, fence, id)
    pub tools: ToolGate,            // quyết định cho tool của platform, ghi AGENT_TOOL_CALL, xử lý Waiting
    pub artifacts: ArtifactSink,    // quét out/ và phát EVIDENCE_CREATED (mục 8a; đường đi tiếp: mục 04 §13)
    pub subagents: SubagentRegistry,// cấp id execution con, ghi AGENT_DELEGATED
    pub spawner: AgentSpawner,      // dựng lệnh spawn: env trắng, process group riêng, cwd, kill khi drop
    pub cancel: CancellationToken,  // bị kích khi cancel() hoặc hết hạn
    pub deadline: Instant,          // từ timeout_ms
}
```

Adapter chỉ phát được các `AgentEvent` sau: `AgentStarted`, `ToolCall`, `Delegated`, `AgentCompleted`, `Progress`. Các event còn lại của worker do worker runtime phát: `EXECUTION_STARTED`; `APPROVAL_REQUIRED` và `EXECUTION_WAITING` (qua `ToolGate`); `EVIDENCE_CREATED` (qua `ArtifactSink`); `EXECUTION_COMPLETED`, `EXECUTION_FAILED`, `EXECUTION_CANCELLED` (từ Output). Tên và payload theo bảng từ vựng của `06-event-protocol.md` mục 4. Adapter không thể tự phát trạng thái kết thúc. Đây là cách cưỡng chế ranh giới "framework không tự kết luận thành công" của goal §5.

**`AdapterHealth`**

```rust
pub struct AdapterHealth {
    pub framework_id: AgentFrameworkId,
    pub implementation: &'static str,     // "claude_code" | "acp"
    pub status: HealthStatus,             // Healthy | Degraded | Unavailable
    pub runtime_version: Option<String>,  // ví dụ phiên bản claude
    pub protocol: String,                 // "claude-stream-json" | "acp/1"
    pub credential_modes: Vec<CredentialMode>, // chế độ adapter cho phép trên node này; không khẳng định đã đăng nhập
    pub capabilities: Vec<AdapterCapability>,  // Subagents | StructuredOutput | InBandApproval | TokenUsage
    pub detail: Option<String>,
    pub checked_at: Timestamp,
    pub repo_config_paths: Vec<String>,    // mục 11.6
    pub read_only_home_files: Vec<String>, // thêm 2026-12-25, WB-010 phần C; thiếu = rỗng
}
```

`readOnlyHomeFiles` (thêm 2026-12-25, WB-010 phần C): các file trong `HOME` của agent, đường dẫn tương đối với `HOME`, mà sandbox đặt sẵn thành file rỗng chỉ đọc. Lý do: `HOME` ghi được, và CLI đọc settings cấp user ở đó, nên agent có thể tự ghi settings cho mình. Daemon nhận danh sách này từ adapter vì nó không được biết tên của framework.

`Degraded` khi phiên bản runtime mới hơn phiên bản cao nhất đã có bản ghi contract test. Dispatcher vẫn giao được cho node `Degraded`; UI hiện cảnh báo. `Unavailable` thì node không quảng bá `frameworkId` đó.

## 4. Giao thức adapter: luật chung cho mọi triển khai

Giao thức cụ thể là của framework (stream-json của Claude Code, ACP). P0 không tự định nghĩa giao thức agent riêng; `custom` đi qua ACP (D-05). Luật dưới đây áp cho mọi triển khai:

1. **Tiến trình.** `AgentSpawner` spawn agent trong process group riêng (`setsid`), cwd là thư mục repo của workspace, môi trường xoá sạch rồi chỉ thêm danh sách trắng (bảng ở mục 11.2). Tiến trình agent thừa hưởng sandbox của worker (ADR-0003 điểm 1).
2. **Prompt không nằm trong argv.** Prompt và context đi qua stdin. Lý do: argv hiện trong `ps` cho mọi user trên máy.
3. **stdout chỉ chứa giao thức.** Mỗi frame là một dòng JSON (NDJSON hoặc JSON-RPC theo dòng). Dòng dài quá 4 MiB là `ProtocolError`. Dòng không phải JSON là `ProtocolError`.
4. **Message lạ.** Loại message không biết thì bỏ qua và đếm (tương thích về sau). Thiếu message bắt buộc (ví dụ không có message kết thúc khi tiến trình thoát mã 0) là `ProtocolError`.
5. **stderr là telemetry.** Worker đọc stderr, redact, cắt ở 1 MiB mỗi execution, ghi vào log của worker. stderr không bao giờ thành event.
6. **Bản ghi thô.** Worker ghi toàn bộ stdout của agent, đã redact, vào `out/transcript.ndjson` (evidence). Event log chỉ giữ tóm tắt; bản ghi đầy đủ là evidence. Lý do: giữ event log nhỏ mà vẫn truy vết được.
7. **Redact trước khi phát.** Worker redact payload trước khi đưa vào `EventSink`: giá trị secret của execution (so khớp chính xác) và mẫu khoá phổ biến. Daemon và control plane redact thêm lần nữa (ADR-0005 điểm 8).
8. **Giới hạn kích thước event** theo `06-event-protocol.md` mục 10: một event tối đa 64 KiB; trích tham số và kết quả trong `AGENT_TOOL_CALL` tối đa 8 KiB mỗi trường. Phần bị cắt mang `truncated = true` và `originalBytes`; bản đầy đủ nằm trong transcript.

## 5. Vòng đời `AgentExecution` nhìn từ worker

Máy trạng thái `AgentExecution` (Created, Queued, Assigned, Running, Waiting, Completed, Failed, Cancelled) do control plane sở hữu; bảng chuyển trạng thái chuẩn ở mục 05. Worker và adapter chỉ thấy phần từ Running trở đi và chỉ **báo tín hiệu**; control plane chuyển trạng thái khi ingest event.

| Tín hiệu | Ai phát | Event | Ý nghĩa cho `AgentExecution` (mục 05 chốt) |
|---|---|---|---|
| Dispatcher giao | control plane | `TASK_DISPATCHED` | Queued sang Assigned |
| Daemon nhận | daemon | `TASK_ACCEPTED` hoặc `TASK_REJECTED` | Giữ Assigned, hoặc về Queued |
| Worker sẵn sàng, sandbox tự kiểm qua | worker runtime | `EXECUTION_STARTED` | Assigned sang Running |
| Agent khởi tạo xong | adapter | `AGENT_STARTED` (framework, phiên bản, model) | không đổi |
| Tool call, subagent, tiến độ | adapter, `ToolGate` | `AGENT_TOOL_CALL`, `AGENT_DELEGATED`, `EXECUTION_PROGRESS` | không đổi |
| Chờ duyệt | `ToolGate` | `APPROVAL_REQUIRED` rồi `EXECUTION_WAITING` | Running sang Waiting (E6) |
| Đã có quyết định duyệt hoặc hết hạn duyệt | control plane | `APPROVAL_GRANTED` hoặc `APPROVAL_REJECTED` trên stream của run; command `RESOLVE_APPROVAL` xuống worker | Waiting sang Running (E7) |
| Agent ghi file evidence | `ArtifactSink` | `EVIDENCE_CREATED` | không đổi; tạo evidence `pending` (mục 07) |
| Agent ra kết quả | adapter | `AGENT_COMPLETED` | không đổi |
| Output trả về | worker runtime | mọi `EVIDENCE_CREATED` (mục 3.3, `ArtifactSink`), rồi `EXECUTION_COMPLETED`, `_FAILED` hoặc `_CANCELLED` (kèm usage) | sang trạng thái kết thúc tương ứng |
| Worker chết không kịp báo | daemon | `EXECUTION_FAILED` (mục 04) | Failed |

`EXECUTION_PROGRESS.kind` là từ vựng đóng của platform, định nghĩa ở `06-event-protocol.md` §4: `turn` (hết một lượt), `usage` (usage tạm, tối đa một lần mỗi 10 s), và `policy.denied` (chỉ daemon phát, trên stream của daemon, khi egress proxy từ chối; `08-security-sandbox.md` §12). Không có `kind` nào mang trạng thái của framework.

**Trạng thái riêng của framework không vào domain.** Session id của Claude, compaction, stop reason của ACP, plan của ACP chỉ nằm trong `framework_detail` của payload và trong transcript. Orchestrator, dispatcher và UI không rẽ nhánh theo `framework_detail`. Kiểm tra bằng contract test (mục 13): xoá `framework_detail` khỏi mọi event của bản ghi thì chuỗi chuyển trạng thái của control plane không đổi.

```mermaid
sequenceDiagram
  participant D as wb-daemon
  participant R as worker runtime
  participant A as adapter
  participant P as tiến trình agent
  D->>R: Start (input, policy snapshot)
  R->>R: tự kiểm sandbox, validate
  R-->>D: EXECUTION_STARTED
  R->>A: execute(input, ctx)
  A->>P: spawn, prompt qua stdin
  P-->>A: init
  A-->>D: AGENT_STARTED
  P-->>A: tool_use, kết quả tool, ...
  A-->>D: AGENT_TOOL_CALL, AGENT_DELEGATED, EXECUTION_PROGRESS
  P-->>A: kết quả cuối, thoát
  A-->>D: AGENT_COMPLETED
  A->>R: AgentExecutionOutput
  R->>R: ghi out/result.json, quét out/
  R-->>D: EVIDENCE_CREATED (mỗi file một event)
  R-->>D: EXECUTION_COMPLETED (output, usage)
```

(Mũi tên event đi qua `EventSink` rồi IPC; mục 04 mô tả đoạn đó.)

## 6. Mediation của tool call

Có hai loại tool, cưỡng chế khác nhau. Không được nói "worker chặn mọi tool call" vì CLI tự chạy tool có sẵn của nó trong tiến trình của nó.

**Loại 1: tool có sẵn của framework** (Claude Code: đọc file, ghi file, Bash, fetch web, Task).
- Cưỡng chế chính: sandbox (filesystem, mạng qua egress proxy) và giới hạn tài nguyên. Mục 08 sở hữu.
- Cấu hình tĩnh: adapter dịch `tools` và `permissions` thành cấu hình cho phép và cấm của framework lúc spawn. Đây là lớp giảm nhiễu, không phải ranh giới.
- Quan sát: mỗi tool call thấy trong luồng giao thức thành đúng một `AGENT_TOOL_CALL`, phát khi biết kết quả (payload theo mục 06: tên, trích tham số và kết quả, quyết định, thời lượng). Tool call chưa có kết quả khi agent dừng được phát lúc kết thúc với kết quả `interrupted`. Ngoại lệ (2026-12-24): lời gọi delegate đã có `system/task_started` được ghi bằng `AGENT_DELEGATED`, không có thêm `AGENT_TOOL_CALL`; lời gọi delegate không có `task_started` (bị từ chối, lỗi, dở dang) có một `AGENT_TOOL_CALL` như mọi tool khác.
- Tripwire (sửa 2026-12-24, WB-010, đã qua rà soát bảo mật): nếu worker thấy một tool call mà policy cấm, worker chờ lời từ chối của chính CLI cho đúng lời gọi đó, tối đa 2 s. Có từ chối: ghi `denied`, agent chạy tiếp. Tool đã chạy hoặc hết 2 s: kill process group của agent, Output `Failed` với `PolicyViolation`. Lời từ chối chỉ nhận qua trường có cấu trúc (`system/permission_denied`, hoặc `tool_result_meta[].permission_decision.decision = reject`), không bao giờ qua văn bản. Kill ngay khi `system/init` có tool hoặc server MCP mà worker không khai, hoặc khi delegate sai luật (mục 7). Chi tiết: `docs/specs/WB-010-tasks.md` 2.8. Tripwire phát hiện sau khi agent đã gửi yêu cầu; nó không thay sandbox.

**Loại 2: tool của platform** (tên `platform.*`).
- Worker phục vụ qua một server MCP nhỏ (`wb-worker mcp`, tiến trình con mà CLI spawn, nối về worker runtime qua socket trong `run/` của workspace). Research §4 nêu MCP là cách phù hợp để mở tool của platform cho agent.
- Mỗi lời gọi đi qua `ToolGate.check`: đối chiếu `permissions`, áp `timeout_ms`, phát `AGENT_TOOL_CALL` kèm quyết định (`allowed`, `denied`). Lời gọi cần duyệt phát thêm `APPROVAL_REQUIRED` và `EXECUTION_WAITING` trước khi chờ.
- Socket này là đường dẫn trên filesystem trong cùng sandbox, khác kênh IPC với daemon (stdio, không có đường dẫn; mục 04 §4.1). Agent tự nối vào socket đó cũng chỉ nhận đúng quyết định policy như CLI; socket không cấp thêm quyền. Gate giới hạn tần suất yêu cầu duyệt (tối đa một yêu cầu đang chờ mỗi execution).
- P0 chỉ có tool của platform phục vụ cho cổng duyệt (dưới đây). Không thêm tool platform nào khác khi chưa có nhu cầu.

**Cổng duyệt lệnh shell (Q-09, AC-17)**

Thứ tự ưu tiên, chọn sau spike S-03a (mục 11.5):
1. **Duyệt trong luồng.** Claude Code có cơ chế gọi một tool MCP để hỏi quyền khi chạy không tương tác: `--permission-prompt-tool mcp__<server>__<tool>`, cờ ẩn khỏi `--help` nhưng chạy trên 2.1.346 (SP-02 câu 2, 7). Vào: `{"tool_name","input","tool_use_id"}`; ra (text JSON trong content MCP): `{"behavior":"allow","updatedInput":<input>}` hoặc `{"behavior":"deny","message":"..."}`. Lời gọi giữ mở 930 s không bị cắt. Worker chỉ tool đó vào `ToolGate`. Giới hạn SP-02 tìm thấy: CLI chỉ gọi cổng cho lệnh nó leo thang; lệnh nó tự cho phép (ví dụ `echo ...`) chạy mà không qua cổng. Vì vậy adapter dịch mọi luật `Ask` của snapshot thành `permissions.ask` trong file `--settings` của worker (đã thấy đạt với `Bash(echo *)`). Luật rộng như `"Bash"` chưa thử, nên phủ đầy đủ của luật `Ask` **chưa chứng minh**; nếu không đạt thì chuyển sang đường lùi A (R3 của `docs/p0/contracts/change-procedure.md`). Lệnh shell khớp luật `Ask` thì gate sinh `approvalRequestId`, tính `commandSha256` trên argv chính xác và `cwd` (trước redact), phát `APPROVAL_REQUIRED` (`kind = shell_command`, lệnh đã redact, `cwd`, `commandSha256`) và `EXECUTION_WAITING`, rồi giữ lời gọi MCP mở tới khi có quyết định. Lệnh dài hơn giới hạn preview (8 KiB) bị từ chối ngay, không xin duyệt, vì người duyệt không thấy được toàn bộ.
2. **Đường lùi A.** Tắt Bash có sẵn; worker phục vụ tool platform `platform.shell_exec` chạy lệnh bên trong sandbox sau khi gate cho phép hoặc được duyệt. Cờ cấu hình MCP của CLI có và chạy (`--mcp-config`, `--strict-mcp-config`, `--tools`; SP-02 câu 2, 3); một tool MCP thường giữ 930 s không bị cắt và CLI phát `tool_progress` mỗi 30 s trong lúc chờ.
3. **Đường lùi B.** Shell bị cấm với `claude-code`; `validate` từ chối snapshot có `shell.mode = approval` với `policy.unsupported`; AC-17 được chứng minh bằng bước duyệt ở mức `WorkflowTask` trước khi dispatch. Mục 05 §7 hiện để cổng duyệt mức workflow ngoài P0; chọn B thì phải đưa nó vào P0 (ĐX-09 trong `00-gaps.md`, PM duyệt có điều kiện 2026-12-14: chỉ khi S-03a trượt). Đây cũng là mặc định mà `08-security-sandbox.md` (Quyết định mở 1) ghi. Chọn B nghĩa là `InBandApproval` không có trong capability của adapter.

Hành vi khi Waiting (mọi phương án duyệt trong luồng):
- Tín hiệu Waiting do gate của worker phát, không do bộ dịch luồng: trong lúc lời gọi `--permission-prompt-tool` chờ, luồng stdout của CLI **không có event nào** (SP-02 câu 7: im lặng 930 s). Gate phát `APPROVAL_REQUIRED` và `EXECUTION_WAITING` ngay khi nhận lời gọi MCP. Lệnh CLI tự cho phép không bao giờ tới gate, nên không bao giờ sinh Waiting; vì thế luật `Ask` phải được dịch như ở phương án 1.
- Worker sống và giữ lease: heartbeat của daemon vẫn liệt kê cặp (execution, fence), nên lease được gia hạn (ADR-0005 điểm 5). Worker chiếm một suất capacity trong lúc chờ.
- Quyết định đi xuống bằng command `RESOLVE_APPROVAL` (đề xuất của mục 06 §7, thay `REQUEST_APPROVAL` của source), daemon chuyển vào worker qua IPC (mục 04 §4.2). Gate chỉ nhận quyết định có `approvalRequestId`, `fence` và `commandSha256` khớp lời gọi đang chờ, và chỉ chạy đúng argv có hash đó (mục 05 §7).
- Hạn duyệt do control plane giữ (timer `approval_expiry`, `approval.timeout_ms` mặc định 15 phút, mục 05). Hết hạn thì control plane phát `APPROVAL_REJECTED` (`reason = expired`) và gửi `RESOLVE_APPROVAL` với `rejected`. Worker không có đồng hồ duyệt riêng; nó chỉ chờ quyết định hoặc tới `deadline` của execution.
- Bị từ chối: gate trả "từ chối" cho agent. Agent tự xử lý việc bị từ chối; execution không tự Failed.
- Control plane restart trong lúc chờ không ảnh hưởng worker; command quyết định được giao lại từ outbox sau khi kết nối lại (AC-17 "sống sót qua restart").
- Hết `timeout_ms` của execution trong lúc chờ: huỷ như mục 8, `ExecutionTimeout`.

## 7. Subagent (Q-13, D-07)

Luật P0:
1. **Một cấp.** Parent được gọi subagent; subagent không được gọi tiếp. Adapter cấu hình framework chỉ cho parent dùng `agent.delegate`. Nếu adapter vẫn thấy một lần delegate có parent là subagent: tripwire, kill agent, `PolicyViolation`. SP-02 câu 6: Claude Code **mặc định cho subagent gọi tiếp** (`spawn_depth: 2`, `subagent_stats.spawned_by_subagents: 1`). Vì vậy "một cấp" không đến từ mặc định của CLI mà từ hai việc của adapter: luôn khai `tools` của mỗi subagent không có tool delegate (`Agent`; hiệu lực mới thấy qua lời tự báo của mô hình, chưa thấy danh sách tool của con), và tripwire khi `system/task_started.spawn_depth >= 2` hoặc khi một `tool_use` tên `Agent` có `parent_tool_use_id` khác `null`.
2. **Không vượt quyền parent.** Subagent chạy trong cùng tiến trình agent, cùng sandbox, cùng `ToolGate`, cùng policy snapshot. Tool của `SubagentSpec.tools` chỉ được là tập con của tool của parent; `validate` từ chối nếu không. Điều này đúng theo cấu trúc, không cần cơ chế cưỡng chế riêng.
3. **Parent tổng hợp.** Kết quả của subagent về parent bên trong framework. Chỉ Output của parent là kết quả của `AgentExecution`. Không có subagent nào được tự trả kết quả cho platform.
4. **Chỉ subagent khai báo.** Subagent phải nằm trong `agent_definition.subagents`. Subagent do repo định nghĩa (ví dụ thư mục `.claude/agents` của repo) không được nạp; đó là nội dung repo, là dữ liệu. Cưỡng chế: daemon dời file cấu hình agent của repo khi chuẩn bị workspace (mục 11.2, danh sách ở mục 11.6).

Bản ghi `AgentExecution` con (D-07):
- Worker không ghi DB. Khi thấy một lần delegate, `SubagentRegistry` cấp id con và phát `AGENT_DELEGATED { childExecutionId, parentExecutionId, purpose, subagentName?, delegationRef? }` (payload của 06 §4, chủ của C3). SP-02 câu 1 đã có kết quả: có định danh ổn định, R2 không kích hoạt. **Đã duyệt (PM, 2026-12-15, câu trả lời "Duyệt R2: thêm subagentName và delegationRef")**: hai trường tuỳ chọn `subagentName` (= `system/task_started.subagent_type`) và `delegationRef` (= `id` của `tool_use` delegate tên `Agent`), thay đổi cộng thêm của C1 và C3, không tăng `schemaVersion` (06 §4, §9). Adapter điền mỗi trường khi biết giá trị và giá trị qua kiểm của 06 §4; không biết, hoặc giá trị nguồn không qua kiểm, thì bỏ trường đó (vắng), không làm hỏng event. Adapter vẫn giữ bảng `delegationRef` sang id con của nó để gắn message sau (đoạn dưới).
- Worker sinh id con (UUIDv7, theo quy ước id của `07-schema-data-ownership.md` mục 1) đúng một lần, ghi vào event. Gửi lại at-least-once là gửi lại chính event đã spool, nên id không đổi; control plane dedupe event theo `(streamId, sequence)` và insert bản ghi con `ON CONFLICT DO NOTHING`. Adapter giữ bảng `delegationRef` sang id con để gắn các message sau của subagent; `delegationRef` là id của lời gọi delegate trong framework. Claude Code (SP-02 câu 1): `id` của `tool_use` tên `Agent`, cũng là `system/task_started.tool_use_id`, `parent_tool_use_id` của mọi message của con, `system/task_notification.tool_use_id` và `tool_use_id` của `tool_result` delegate; id thứ hai ổn định là `task_id` (= `agentId`). AC-08 khẳng định theo định danh, không theo thứ tự message.
- Control plane tạo bản ghi con khi ingest `AGENT_DELEGATED`: cùng `task_id`, `node_id`, `worker_id` với parent; có `parent_execution_id`, `attempt` của parent; không lease, không fence riêng, không dispatch (ADR-0005 điểm 5). Control plane từ chối `AGENT_DELEGATED` có parent là một subagent (lỗi toàn vẹn, audit).
- Event của con đi trên stream của worker parent, với `executionId` = id con (ADR-0005 điểm 1). `AGENT_STARTED` và `AGENT_COMPLETED` của con đánh dấu đầu và cuối.
- Parent kết thúc trong khi con chưa kết thúc: parent Failed hoặc Cancelled thì con nhận cùng trạng thái; parent Completed thì con còn Running sang Cancelled (khớp `05-workflow-state-machine-durable-execution.md` mục 4). Con đã có `AGENT_COMPLETED` giữ trạng thái của nó.
- Parent có attempt mới: con của attempt cũ giữ nguyên làm lịch sử, đã kết thúc theo luật trên; attempt mới sinh con mới với id mới.

Usage theo subagent:
- `ResourceUsage` của parent là tổng của cả execution (gồm subagent). Với Claude Code (SP-02 câu 5, sửa câu cũ "lấy từ báo cáo cuối"): `result.usage` của CLI **chỉ là của parent**; `result.modelUsage` là parent cộng mọi subagent, theo từng mô hình. Vì vậy `models` của parent lấy từ `result.modelUsage`, không từ `result.usage`.
- Usage của con chỉ ghi khi biết tổng cộng dồn của riêng con; khi đó `attribution = Exact`. Claude Code có số gắn `tool_use_id` của delegate (`tool_use_result.usage`, `task_notification.usage`), nhưng đó là **ảnh chụp của request API cuối của con**, không phải tổng. Tổng của con có được bằng cách cộng `message.usage` của các message mang `parent_tool_use_id` của con (riêng `output_tokens` trong message đang stream là số một phần; đối chiếu `output_tokens` với `modelUsage` chưa xong). Con chạy nền không có `tool_use_result.usage`. Không đổi trường nào của `ResourceUsage`.
- **Sửa 2026-12-24 (WB-010 phần A): `claude-code` không bao giờ báo `Exact` khi có subagent.** Tổng cộng từ message của con là sai trong cả hai bản ghi. Output token của con theo `modelUsage` trừ `usage` của mọi `result`: `subagent` 596 - 257 = 339, message của con chỉ cộng được 16; `subagent-forward-text` 422 - 273 - 3 = 146, message chỉ cộng được 18. Hai nguyên nhân: `message.usage.output_tokens` là số lúc bắt đầu stream, và không có `--forward-subagent-text` thì request cuối của con không có message nào. Luật thay thế: có ít nhất một `AGENT_DELEGATED` thì usage của con để trống và parent ghi `ParentTotalOnly` với `models` từ `modelUsage`; không có delegate thì parent ghi `Exact`; `result` không có `modelUsage` (hoặc không có `result`) thì `models` rỗng và `Unavailable`. `modelUsage` là số cộng dồn: lấy của `result` cuối, không cộng các `result`. Vì vậy R4 **đã xảy ra**, đường lùi của nó được dùng, hợp đồng không đổi (`docs/p0/contracts/change-procedure.md`).

## 8. Cancellation và timeout

- `cancel(execution_id)` kích `CancellationToken` rồi thực hiện dừng có ân hạn theo giao thức (Claude Code: SIGINT; ACP: thông báo huỷ của giao thức). Hàm trả về ngay.
- Thang leo thang do `AgentSpawner` thực hiện trên cả process group của agent, nên tool là cháu (lệnh shell, server MCP) cũng chết:
  1. tín hiệu dừng của giao thức, chờ `cancel_grace` (= `graceMs` của `CANCEL_EXECUTION`, lấy từ `cancel.grace_ms` của task, mặc định 30 s, mục 05 §6.1);
  2. SIGTERM cho process group, chờ `kill_grace / 3` (`killGraceMs` của `CANCEL_EXECUTION`, mặc định 15 s, nên 5 s; mục 05 §5);
  3. SIGKILL cho process group.
  Worker luôn kết thúc thang trước khi daemon kill sandbox ở `cancel_grace + kill_grace` (04 §12), nên agent bỏ qua SIGINT vẫn ra event kết thúc của chính worker.
- Claude Code khi huỷ (SP-02 câu 8): sau SIGINT, CLI phát `result` với `subtype:"error_during_execution"`, `is_error:true`, `terminal_reason` là `aborted_tools` (đang chạy tool hoặc chờ duyệt) hoặc `aborted_streaming` (đang sinh chữ), trong vài chục ms, rồi **thoát mã 0**; tiến trình con của tool không còn. SIGTERM: thoát 143, không có `result`. Luật của adapter: đã gửi tín hiệu dừng và `terminal_reason` thuộc `aborted_*` thì là Cancelled, không phải lỗi; đã gửi tín hiệu dừng và thoát không có `result` cũng là Cancelled. Mã thoát 0 không có nghĩa thành công; adapter không suy ra kết quả từ mã thoát.
- Hết `deadline` (`timeout_ms`): cùng thang với `grace_ms` và `kill_grace_ms` mà `DISPATCH_TASK` mang, Output `Failed` với `ExecutionTimeout`.
- Khi huỷ, worker vẫn ghi transcript và evidence đã có (đánh dấu `partial`), rồi phát `EXECUTION_CANCELLED`. Evidence một phần có ích cho người điều tra.
- Adapter không biết lý do huỷ. Worker runtime biết (message `Cancel` của IPC, mục 04 §4.2): lý do `user` ra `EXECUTION_CANCELLED`; lý do `timeout` (timer `execution_timeout` của control plane, mục 05 E11) ra `EXECUTION_FAILED` với `limit.wall_clock`; lý do `node_shutdown` ra `EXECUTION_FAILED` với `node.shutdown`. Hai lý do sau không phải người dùng huỷ, nên orchestrator áp luật lỗi và retry (mục 04 §14.2, 09).
- Nếu chính worker treo, daemon là tầng cuối (kill sandbox của worker); mục 04 mô tả. Ngữ nghĩa huỷ ở mức workflow thuộc mục 05.

## 8a. Evidence do agent tạo

- Agent biết nơi ghi qua hai đường: biến môi trường `WB_OUTPUT_DIR` (đường dẫn tuyệt đối của `out/`), và một dòng adapter thêm vào cuối prompt, trong khối "chỉ dẫn của platform": "Ghi mọi file kết quả vào <đường dẫn tuyệt đối của out/>". Cwd của agent là `repo/`, nên không dùng đường dẫn tương đối.
- Worker không theo dõi `out/` trong lúc chạy. Khi `execute` trả Output (mọi status), worker runtime ghi `out/result.json` và `out/transcript.ndjson`, rồi quét `out/` một lần: mỗi file thường (không theo symlink, trong giới hạn `limits.maxArtifactBytes`) được redact nếu là văn bản, băm SHA-256, và phát một `EVIDENCE_CREATED` với `logicalPath` tương đối với `out/`. Sau đó mới phát event kết thúc.
- `required_evidence` của task (mục 05 §6) là danh sách `logicalPath` tương đối với `out/`. Ví dụ kịch bản tham chiếu: `report.md`.
- Đường upload tiếp theo thuộc mục 04 §13.

## 9. Chuẩn hoá lỗi

- Adapter dịch mọi lỗi của framework sang một `AgentErrorCode` (bảng mục 3.3). Bảng dịch là một hàm thuần trên (mã thoát, message kết thúc, dòng lỗi giao thức), có test trên bản ghi.
- Lỗi không phân loại được thành `FrameworkCrashed` nếu tiến trình chết, ngược lại thành `ProtocolError`. Không có mã "unknown".
- Claude Code (SP-02 mục 5): `result.subtype` **không** đủ để nhận lỗi. Lỗi xác thực, 429 và mô hình không tồn tại đều ra `subtype:"success"` với `is_error:true`, thoát mã 1, stderr rỗng. Bảng dịch phân loại theo `is_error`, `api_error_status`, `terminal_reason` (`api_error`, `max_turns`, `budget_exhausted`, `aborted_*`) và trường `error` của message assistant giả (`model:"<synthetic>"`):
  - `error:"authentication_failed"` (key sai, chưa đăng nhập): `CredentialUnavailable`;
  - `error:"rate_limit"` hoặc `api_error_status` 429, 5xx: `ProviderUnavailable`;
  - `error:"model_not_found"` (`api_error_status` 404): không có hàng sạch trong bảng mục 3.3. Kiến trúc sư đề xuất ánh xạ tạm sang `InvalidInput` (không retry, người sửa định nghĩa agent), không thêm mã mới vì thêm mã chạm 09 và C2; chốt khi viết bộ dịch;
  - `subtype` `error_max_turns` hoặc `error_max_budget_usd` (thoát 1): `AgentNoResult`;
  - `error_during_execution` sau tín hiệu dừng của worker: Cancelled (mục 8).
- `message` viết cho người, đã redact. Chi tiết gốc chỉ trong `framework_detail`.
- `retryable` là gợi ý. Lớp retry (hạ tầng, framework, agent reasoning) và số lần do mục 09 và policy của task quyết.

## 10. Báo cáo usage

- Worker đo: thời gian đồng hồ, CPU và RSS tối đa của tiến trình agent (rusage của con sau `wait`), số tool call và số bị từ chối, số subagent.
- Framework báo: token theo model, số lượt, tiền tự ước lượng (nếu có).
- Usage cuối nằm trong Output và trong payload event kết thúc. Usage tạm (`EXECUTION_PROGRESS kind = usage`) tuỳ chọn, tối đa một lần mỗi 10 s.
- Kịch bản tham chiếu đòi "thời lượng, thông tin framework, resource usage": thời lượng và usage từ event kết thúc; thông tin framework từ `AGENT_STARTED`.

## 11. Adapter `claude-code` (đạt AC-06, AC-07, AC-08)

### 11.1 Lệnh spawn

Phần đã có nguồn (research §4, SP-02): `claude -p --output-format stream-json --verbose`, ra NDJSON; `--json-schema` có tồn tại (thêm `structured_output` vào `result`); SIGINT kết thúc lượt sạch (phát `result` rồi thoát 0, mục 8); `system/init` có mảng `capabilities` (28 chuỗi trên 2.1.346).

Quyết định:
- Không dùng `--include-partial-messages`: P0 không cần stream từng token lên UI, và cờ này làm luồng lớn hơn nhiều.
- Có `output_schema` thì thêm `--json-schema`; worker kiểm lại result theo schema, sai thì `AgentNoResult`.
- Prompt qua stdin (luật mục 4.2).
- Cờ đã xác nhận trên `claude` 2.1.346 (SP-02 câu 2, 3; `docs/p0/spikes/sp-02-claude-cli.md` mục 6): `--model`, `--max-turns`, `--tools`, `--allowedTools`, `--disallowedTools`, `--permission-prompt-tool`, `--mcp-config` với `--strict-mcp-config` (chỉ MCP từ file của worker, bỏ `.mcp.json` của repo), `--agents` (định nghĩa subagent qua dòng lệnh), `--setting-sources`, `--settings`, `--no-session-persistence`, `--json-schema`. `--max-turns` và `--permission-prompt-tool` **không có trong `--help`** nhưng chạy; adapter ghim chúng theo phiên bản và contract test phải bắt khi chúng biến mất (lỗi `unknown option`, thoát 1, không có luồng).
- Tên tool delegate: `init.tools` ghi `Task`, `tool_use.name` ghi `Agent`. Danh sách cho phép, tripwire và bộ dịch coi hai tên là một.
- Không bật sandbox riêng của Claude Code. Sandbox của platform là ranh giới; cách xử lý lồng nhau theo kết quả spike Seatbelt (ADR-0003 điểm 6). SP-01 đã xác nhận Seatbelt không lồng được (mục 08 §7), nên sandbox riêng của CLI luôn tắt trong worker. Phần CLI thật của SP-01 (2026-12-15, `claude` 2.1.346, ghi chú §10.4): CLI chạy bình thường khi sandbox riêng tắt (mặc định), và khi bật mà hỏng thì tự tắt rồi chạy tiếp. Worker đặt `sandbox.enabled: false` tường minh và không bật `sandbox.failIfUnavailable` (bật cùng `allowUnsandboxedCommands: false` dưới profile của ta thì lệnh Bash đã thử bị từ chối).

### 11.2 Hai chế độ credential (ADR-0007; chuỗi rủi ro ở ADR-0003)

| | `api-key` | `cli-login` |
|---|---|---|
| Cờ | `--bare` | không `--bare` (research §4: `--bare` không dùng đăng nhập gói) |
| Credential | Key không vào sandbox (ADR-0016, proposed, ĐX-59): `ANTHROPIC_BASE_URL` trỏ relay credential của daemon trong sandbox, `ANTHROPIC_API_KEY` là giá trị giữ chỗ mỗi execution; relay gắn key thật. SP-02 câu 10: `ANTHROPIC_BASE_URL` được tôn trọng với `--bare` **chỉ khi settings của user không nạp** (`env` trong `~/.claude/settings.json` thắng biến của tiến trình, kể cả khi `--bare`); `HOME` trống riêng execution của chế độ này thoả điều kiện đó. Đường inference thấy: `HEAD /api/hello`, `POST /v1/messages?beta=true`; đường sau một lần thành công chưa thấy. Việc bật `WB_API_KEY_RELAY_VERIFIED` vẫn chờ chủ của ADR-0016; tới lúc đó, key thật trong môi trường worker và chỉ người có `secret.write` chạy được chế độ này | Chỉ Linux: trên macOS credential nằm trong login Keychain và PM chấp nhận kết cục 3 (`08-security-sandbox.md` §7), nên không có `cli-login`. CLI tự đọc đăng nhập của nó; sandbox chỉ mở đúng chỗ lưu đó, chỉ cho ghi file credential hoặc token (`08-security-sandbox.md` §6.1); `ANTHROPIC_API_KEY` bị xoá khỏi môi trường để CLI không ưu tiên key |
| `HOME` | `workspace/home` (trống, riêng execution) | macOS: không áp dụng (không có `cli-login`). Linux: `workspace/home` với thư mục cấu hình CLI bind mount chỉ đọc, file credential đọc ghi (08 §6.1) |
| Biến thêm | `DISABLE_AUTOUPDATER=1`, `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` | `DISABLE_AUTOUPDATER=1` (CLI không tự thay binary), `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`. SP-02 câu 11, 12: cả hai tên có trong binary 2.1.346; biến thứ hai bỏ host nhật ký `http-intake.logs.us5.datadoghq.com`, `api.anthropic.com` vẫn được gọi; biến thứ nhất chưa chạy đối chứng |
| Hook `.claude/settings.json` và `.mcp.json` của repo | Biện pháp cứng chung cho cả hai chế độ: daemon dời các file trong danh sách mục 11.6 ra khỏi `repo/`, sang `repo-agent-config/` cạnh `repo/` trong thư mục attempt, khi chuẩn bị bản sao workspace (`08-security-sandbox.md` mục 13, `04-daemon-worker-process.md` mục 9), nên CLI không tìm thấy chúng. Thêm: `--bare` được giả định là bỏ qua chúng (`--help` nói vậy với `CLAUDE.md`; chưa quan sát) | Research §4, SP-02 câu 3: không `--bare` và nguồn `project` bật thì hook chạy và `.mcp.json` tự kết nối mà không hỏi ở chế độ `-p`; việc dời file làm điều đó vô hại khi danh sách đủ. Thêm: (1) chỉ cho workload tin cậy trên node cá nhân của chính chủ (ADR-0003 điểm 2, ADR-0007 điểm 2); (2) sandbox chặn ghi ngoài workspace và mạng ngoài allowlist; (3) luôn bật `--setting-sources user` kèm `--strict-mcp-config` (SP-02 câu 3: hook, `.claude/agents` và `.mcp.json` của repo không nạp; `--safe-mode` cho cùng kết quả). `--strict-mcp-config` cũng bỏ server MCP cấp user: chỉ server trong `--mcp-config` của worker được nạp |
| Settings, hook, MCP cấp user của chủ node | không | settings và hook có chạy; là cấu hình của chính chủ, vẫn bị sandbox giới hạn. MCP cấp user không nạp (`--strict-mcp-config`) |
| Node | `shared`; `personal` chỉ khi admin bật (ADR-0007 điểm 3) | chỉ `personal`, chỉ task của chủ node |

Bổ sung 2026-12-25 (WB-010 phần C): trong hồ sơ `process` trên Linux, `.claude/settings.json` trong `HOME` của chế độ `api-key` là một file rỗng chỉ đọc. Adapter khai báo tên file đó qua `readOnlyHomeFiles` (mục 3.3); việc khai báo làm ở C-04.

Hai hệ quả quyết định khả năng của chế độ `api-key`:
- `--bare` có còn cho dùng subagent không. SP-02 câu 4 (`claude` 2.1.346): **không**. Với mọi bộ tool đã thử (mặc định, `--tools default`, `--tools Read,Task,Agent`), request gửi đi không có tool delegate, dù `--agents` vẫn hiện trong `init.agents`. Bằng chứng là danh sách tool gửi tới stub; chưa thấy phản hồi của mô hình vì không có API key thử. Điều kiện của ĐX-10 (PM duyệt có điều kiện 2026-12-14) vì vậy được quan sát: AC-08 chứng minh được với `cli-login` trên node cá nhân (sau SP-01 chỉ còn node Linux, và `cli-login` trên Linux còn chờ SP-02 câu 11, 13); với `api-key` (node dùng chung) **chưa chốt**, cần một API key thử để xác nhận bằng phản hồi của mô hình. Tới lúc đó collaboration test chạy với `cli-login`.
- `--bare` có còn tự nạp project context (file hướng dẫn của repo) không. Chưa quan sát (SP-02 giới hạn 1). Kịch bản tham chiếu không phụ thuộc điều này: agent đọc project context bằng tool đọc file, coi là dữ liệu. Đây cũng là hành vi mong muốn theo luật "nội dung repo là dữ liệu".

Môi trường của tiến trình agent (danh sách trắng): `PATH` tối thiểu, `LANG`, `HOME` (theo bảng), `TMPDIR=workspace/tmp`, `WB_OUTPUT_DIR`, biến proxy trỏ tới relay của egress proxy (mục 04, 08), base URL và giá trị giữ chỗ với `api-key` (không có giá trị secret, trừ giai đoạn tạm của ADR-0016 điểm 6), `DISABLE_AUTOUPDATER=1`, `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` (thêm sau SP-02 câu 12; allowlist mạng vẫn cần `api.anthropic.com`, mục 08 §8). Môi trường của daemon không bao giờ lọt vào.

### 11.3 Ánh xạ NDJSON sang event

Cột "Nguồn" ghi chi tiết nào research hoặc SP-02 (`claude` 2.1.346, `docs/p0/spikes/sp-02-claude-cli.md` mục 3.1, 5; bản ghi ở `spikes/sp-02-claude-cli/fixtures/2.1.346/`) đã nêu. Mọi bản ghi SP-02 thu qua proxy viết lại request của chủ máy (SP-02 mục 1), nên số token trong đó không phải của đường thẳng tới nhà cung cấp; contract test dùng chúng cho hình dạng message, không cho số.

| Message của stream-json | Event platform | Nguồn |
|---|---|---|
| `system` subtype `init` | `AGENT_STARTED` (`claude_code_version`, `model`, `tools`, `capabilities`). `capabilities` chỉ được chép, không kiểm (sửa 2026-12-24: không chuỗi nào trong bản ghi là thứ adapter dùng). `system/init` thứ hai trong cùng luồng (đánh thức sau con chạy nền) được nhận, không phát lại `AGENT_STARTED` | research §4; SP-02 3.1 |
| message assistant có khối `tool_use` | chưa phát event; adapter ghi nhớ lời gọi (`id`, `name`, input cắt và băm); tripwire kiểm ở đây | SP-02 3.1 |
| `tool_use` tên `Agent` (`init.tools` ghi `Task`), ngay sau là `system/task_started` | `AGENT_DELEGATED` + `AGENT_STARTED` cho con; `delegationRef` = `tool_use.id`; tripwire nếu `spawn_depth >= 2` (mục 7) | SP-02 3.1, 3.6 |
| message có `parent_tool_use_id` khác `null` | event gắn `executionId` của con có `delegationRef` đó | SP-02 3.1 |
| message user có khối `tool_result` | một `AGENT_TOOL_CALL` (tham số, trích kết quả, thời lượng, quyết định từ `tool_result_meta[].permission_decision`); với delegate: `AGENT_COMPLETED` của con (`system/task_notification` mang `status`) | SP-02 3.1 |
| `system/permission_denied` | quyết định `denied` của `AGENT_TOOL_CALL` tương ứng | SP-02 5 |
| hết một lượt assistant | không có message "hết lượt" riêng; `EXECUTION_PROGRESS kind = turn` (gộp, tối đa một event mỗi 2 s) tính theo message `assistant`. Chốt 2026-12-24: một lượt là một `message.id` mới của parent; phát khi lượt mới tới và đã qua ít nhất 2 s từ `AGENT_STARTED` của parent hoặc từ event `turn` trước, không dùng timer; chỉ mang `turns` và `toolCalls`, không mang token vì `message.usage` là số một phần; chỉ đứng giữa `AGENT_STARTED` và `AGENT_COMPLETED` của parent | SP-02 3.1 |
| `result` với `is_error:false` | `AGENT_COMPLETED` của parent; `result`, `structured_output`, `num_turns`, `total_cost_usd`, usage (mục 7) vào Output. Khi còn con chạy nền (`system/background_tasks_changed.tasks` không rỗng), `result` đầu không phải kết thúc: luồng có hai `result` | SP-02 3.1 |
| `result` với `is_error:true` | theo bảng dịch mục 9 (không dựa vào `subtype`) | SP-02 5 |
| parent kết thúc, mọi cách (chốt 2026-12-24) | đúng một `AGENT_COMPLETED` của parent khi `AGENT_STARTED` của nó đã phát, kể cả lỗi, huỷ, tripwire và crash của CLI; `status` và `usage` bằng Output của adapter; là event cuối của adapter. Chưa có `AGENT_STARTED` thì không phát. Con chưa xong không có `AGENT_COMPLETED` (mục 7) | |
| loại khác (`rate_limit_event`, `system/thinking_tokens`, `system/status`, `system/hook_*`, `tool_progress`, `system/ui_invalidate`, `system/task_progress`, `system/task_updated`) | bỏ qua, đếm | luật mục 4.4; SP-02 3.1 |
| tiến trình thoát, không có `result` | sau tín hiệu dừng của worker: Cancelled (mục 8); ngược lại `FrameworkCrashed`. Cờ không tồn tại: thoát 1, stderr `error: unknown option`; cũng ra `FrameworkCrashed` (sửa 2026-12-24: adapter không nhận stderr) | SP-02 3.8, 5 |

**Mức tin cậy (rà soát bảo mật 2026-12-24).** Mọi event `AGENT_*` là lời khai của agent, không phải bằng chứng: mã do một lệnh được phép khởi động có thể ghi vào stdout của CLI, nên làm giả được message, kể cả lời từ chối, kết quả tool và `result`. Tripwire và quyết định trong `AGENT_TOOL_CALL` phát hiện sai lệch của một CLI trung thực; chúng không chặn được mã thù địch. Chỉ sandbox và egress proxy là ranh giới (mục 08 §5). Không quyết định nào về quyền được dựa vào các event này.

### 11.4 Health check và phiên bản

- `health_check` chạy `claude --version` trong cùng hồ sơ cô lập, không mạng. Không chạy mô hình, không đọc credential.
- Khác ADR-0001 điểm 4 một chút (đề xuất của kiến trúc sư): ADR-0001 cho `healthCheck` đọc `capabilities` của `system/init`. Muốn có `system/init` phải bắt đầu một phiên thật. Sửa 2026-12-24 (WB-010): bản đầu không kiểm `capabilities` của CLI; phiên bản đã ghim và tripwire trên `init.tools`, `init.mcp_servers` thay việc đó. `AdapterHealth.capabilities` của `claude-code` không có `Subagents` khi chỉ có `api-key`, vì `--bare` không có tool delegate (mục 11.2); chỉ thêm khi một lần chạy thật chứng minh, hoặc khi có `cli-login`. Từ M4, dispatcher chỉ giao định nghĩa có subagent cho node báo `Subagents`.
- Trạng thái đăng nhập `cli-login` không được kiểm trước, vì platform không đọc credential (ADR-0007). Chưa đăng nhập thì lần chạy đầu thất bại với `CredentialUnavailable`, không retry, UI bảo chủ node đăng nhập CLI.
- Adapter khai báo phiên bản tối thiểu (chốt khi S-03a đạt; ứng viên là 2.1.346, phiên bản SP-02 đã chạy và có bản ghi). Dưới mức đó: `Unavailable`. Mới hơn bản ghi contract test cao nhất: `Degraded`.

### 11.5 Spike S-03a (gộp vào spike Seatbelt của ADR-0003 điểm 6, cùng phiên làm việc)

Trên phiên bản `claude` sẽ ghim, thu bản ghi NDJSON thật và trả lời:
1. Tên và hình dạng các message ở bảng 11.3; có định danh ổn định cho lời gọi delegate và dấu "thuộc subagent" không.
2. Các cờ ở mục 11.1 có tồn tại và hoạt động trong chế độ `-p` không.
3. Có cách bỏ qua settings và `.mcp.json` của project khi không `--bare` không.
4. `--bare` có còn subagent và project context không.
5. Usage có được báo riêng theo subagent không.
6. Subagent có gọi tiếp subagent được không.
7. Một lời gọi MCP bị giữ mở 15 phút có bị CLI cắt không (cổng duyệt).
8. Sau SIGINT, CLI có phát `result` trước khi thoát không.
9. CLI mở những file cấu hình nào của repo (danh sách mục 11.6), có nạp bản trong thư mục con không, và có chạy được khi cwd là bản sao workspace đã dời các file đó không.
10. `ANTHROPIC_BASE_URL` có được tôn trọng với `--bare` không, và CLI gọi những đường HTTP nào tới nhà cung cấp (danh sách đường inference cho relay, ADR-0016). Câu này cũng là SP-02 câu 10 của mục 10.
11. Tên biến tắt tự cập nhật (`DISABLE_AUTOUPDATER`) và vị trí file credential của `cli-login` trên Linux.
12. Tên biến tắt traffic không thiết yếu (`CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC`) và host mà CLI vẫn gọi khi bật nó.
13. Ở `cli-login`: CLI đọc và ghi đúng những file nào dưới thư mục cấu hình của chủ node trong một lần chạy `-p` (credential, settings, `~/.claude.json`, lịch sử, project, memory); có chạy được khi chỉ file credential ghi được và mọi thứ khác chỉ đọc hoặc không thấy; và `CLAUDE_CONFIG_DIR` trỏ thư mục riêng mỗi execution chỉ chứa (bằng mount hoặc quyền, không chép) file credential có được tôn trọng không (08 §6.1, §6.2, §7).

Kết quả là ghi chú cộng bộ bản ghi đầu tiên cho contract test, không phải mã giao. Đã chạy 2026-12-15 trên `claude` 2.1.346, macOS arm64: `docs/p0/spikes/sp-02-claude-cli.md`, trạng thái **một phần** (câu 1, 2, 8 đạt; 10 nửa đạt; 9, 11, 13 còn thiếu phần chạy ngoài đường dẫn scratchpad, trên Linux, hoặc với API key thử). Các mục 6, 7, 8, 9, 11 ở trên đã sửa theo kết quả đó.

### 11.6 Danh sách file cấu hình agent của repo (mục này sở hữu, theo yêu cầu của mục 08 §13)

Khi `filesystem.repoAgentConfig = ignore`, daemon dời các đường dẫn sau, ở gốc repo và ở mọi thư mục con, ra khỏi `repo/` sang `repo-agent-config/` cạnh `repo/` trong thư mục attempt (giữ đường dẫn tương đối; luật mở không theo link, không vượt mount và `renameat` ở 04 §9.1). Đích nằm ngoài cây mà CLI duyệt từ cwd `repo/`, và repo không chiếm trước được tên đích. SP-02 câu 9 (`claude` 2.1.346): khi cwd là gốc repo git, `settings.json`, hook và `.claude/agents` của thư mục cha **không** nạp; còn file hướng dẫn thì CLI **dò ở mọi thư mục tổ tiên tới `/`** các tên `CLAUDE.md`, `.claude/CLAUDE.md`, `CLAUDE.local.md`, `AGENTS.md`, `.claude/AGENTS.md` (mới thấy dò, chưa thấy nạp, vì luật scratchpad của CLI chặn nạp trong phiên spike). Hệ quả (luật ở 04 §9.1): daemon không tạo các tên đó trong thư mục attempt và các thư mục do daemon tạo phía trên nó; file mang các tên đó ở thư mục tổ tiên ngoài vùng daemon quản lý là cấu hình của chủ node (hoặc của admin trên node dùng chung), không phải nội dung repo; `repo-agent-config/` là thư mục anh em, không nằm trên đường tổ tiên nên không bị dò. **Chưa xác minh**: CLI có nạp `CLAUDE.md` của `../repo-agent-config/` khi agent đọc file ở đó không (nếu có, S-03 phải chứng minh lại và daemon đổi sang đặt `repo-agent-config/` ngoài vùng sandbox đọc được), và `CLAUDE.md` ở thư mục con nạp khi nào. Phạm vi: chỉ file có sẵn lúc chuẩn bị workspace; agent tạo lại giữa lúc chạy thì không bị dời (08 §13 ghi giới hạn này):
- `claude-code`: `.claude/` (settings có hook, agents, commands, skills, `.claude/CLAUDE.md`, `.claude/AGENTS.md`), `.mcp.json`, `CLAUDE.md`, `CLAUDE.local.md`, `AGENTS.md` (thêm sau SP-02 câu 9: CLI dò tên này).
- `codex` (spike): `AGENTS.md`, `.codex/`.

Bổ sung 2026-12-25 (WB-010 phần C): trong hồ sơ `process` trên Linux, `repo-agent-config/` luôn bị che trong sandbox (08 §6.1), nên CLI không đọc được file nào ở đó. Câu "Chưa xác minh" về `../repo-agent-config/` ở trên vì vậy không còn quan trọng với hồ sơ này.

**Chưa xác minh**: danh sách đủ của từng CLI (SP-02 suy ra từ log và ảnh hưởng, không theo dõi được file mở), và CLI tìm file hướng dẫn ở thư mục con khi nào. S-03a ghi lại bằng cách theo dõi file mà CLI mở. Mỗi adapter khai báo danh sách này như một hằng. Daemon nhận danh sách qua kết quả `wb-worker --capabilities`, nên daemon không tự biết tên framework (luật của `02-component-module-boundary.md`).

## 12. Spike adapter `acp` (kiểm chứng abstraction)

Mục đích: chứng minh trait và kiểu ở mục 2, 3 không bị cắt theo hình Claude Code (anti-pattern trừu tượng hoá sớm; ADR-0001 điểm 5). Kết quả là ghi chú và mã spike; hợp đồng adapter v1 chỉ đóng băng sau khi spike có kết luận.

Phạm vi:
- Client ACP trong `wb-worker::adapter::acp`, dùng crate `agent-client-protocol`, ghim giao thức v1, không dùng v2 Preview (research §4).
- Đích 1: `codex` qua `codex-acp`, chỉ `api-key`.
- Đích 2: `custom`, một agent ACP nhỏ viết bằng SDK Python hoặc TypeScript, đọc một file trong workspace và trả lời.
- Hồ sơ cô lập `process` trên Linux (macOS `process` chỉ khi hồ sơ `api-key` được mở, `08-security-sandbox.md` §7). Không cần container.

Ánh xạ dự kiến (mọi tên method và loại thông báo: **Chưa xác minh**, research chỉ xác nhận JSON-RPC qua stdio và v1): khởi tạo phiên sang `AGENT_STARTED`; cập nhật phiên (đoạn tin nhắn, tool call, cập nhật tool call) sang `EXECUTION_PROGRESS` và `AGENT_TOOL_CALL`; yêu cầu quyền từ agent sang `ToolGate` (ACP có kênh hỏi quyền trong giao thức thì đây là chỗ thử cổng duyệt trong luồng); huỷ sang thông báo huỷ của giao thức; kết thúc lượt sang Output. Client không quảng bá khả năng đọc ghi file hay terminal phía client trong spike, để agent tự làm trong sandbox như Claude Code.

Tiêu chí "abstraction đã đứng vững" (mọi tiêu chí phải đúng):
1. Không đổi chữ ký nào của trait `AgentFrameworkAdapter`.
2. Không đổi trường bắt buộc nào của `AgentExecutionInput`, `AgentExecutionOutput`, kiểu con mục 3.3; không thêm `AgentErrorCode`.
3. Không thêm, bớt hay đổi nghĩa event type nào trong từ vựng của mục 06; không đổi bảng trạng thái của mục 05; không đổi `wb-domain`, `wb-server`, `wb-daemon`.
4. Thay đổi chỉ nằm trong module `adapter::acp`, bảng đăng ký, và cấu hình allowlist lệnh của daemon.
5. Cùng bộ contract test không phụ thuộc adapter (mục 13) chạy qua cho cả `claude-code` và `acp`: thứ tự event, huỷ trong ân hạn, tool bị cấm không chạy, ánh xạ lỗi, usage có hoặc ghi rõ là không có.
6. Usage thiếu token (nếu ACP v1 không báo) được biểu diễn bằng `models` rỗng và `attribution = Unavailable`, không cần trường mới.

Kết luận:
- Đạt cả sáu: đóng băng hợp đồng adapter v1.
- Chỉ cần thêm trường tuỳ chọn (không phá tương thích): đạt có sửa; ghi trường mới vào mục này, PM không cần duyệt lại.
- Phải đổi chữ ký trait, thêm trường bắt buộc, thêm event type hay đổi bảng trạng thái: abstraction không đứng vững. Sửa hợp đồng trước khi đóng băng, chạy lại contract test của `claude-code`, báo PM vì ảnh hưởng mục 05 hoặc 06.

Hộp thời gian đề xuất: 5 ngày công một kỹ sư, sau khi adapter `claude-code` qua contract test. Mục 10 xếp lịch (spike SP-05).

## 13. Contract test

- **Bản ghi.** NDJSON thật của từng phiên bản CLI đã hỗ trợ, đã redact, lưu trong thư mục fixture của `wb-worker`, đặt tên theo phiên bản và kịch bản: thành công, có subagent, tool bị cấm, chờ duyệt, huỷ giữa chừng, lỗi nhà cung cấp, hết lượt, thoát bất thường. Bản ghi ACP tương tự cho spike.
- **Agent giả.** Một binary chỉ dùng cho test, phát lại bản ghi theo đúng nhịp, phản ứng với SIGINT và với thông báo huỷ, và có chế độ treo hoặc chết giữa chừng. Mục 04 và 10 dùng lại binary này để tiêm lỗi.
- **Bộ test không phụ thuộc adapter.** Một hàm test nhận một adapter, chạy các kịch bản trên agent giả và kiểm:
  - thứ tự event `EXECUTION_STARTED` < `AGENT_STARTED` < ... < `AGENT_COMPLETED` < event kết thúc;
  - không có event `EXECUTION_*` kết thúc nào do adapter phát;
  - huỷ kết thúc trong `cancel_grace` + `kill_grace / 3` (cộng sai số lập lịch), và cả process group đã chết;
  - tool bị cấm dẫn tới `PolicyViolation`;
  - mỗi lỗi trong bản ghi ra đúng `AgentErrorCode`;
  - bỏ `framework_detail` không đổi chuỗi trạng thái;
  - payload không chứa giá trị secret đã gieo.
- **Test sống.** Chạy `claude` thật với `api-key` khi đổi phiên bản tối thiểu; không chạy trong mỗi CI. Phiên bản mới qua test sống thì bản ghi mới được thêm và mức `Degraded` dời lên.

## 14. Chứng minh

- AC-06: mục 2, 5, 11 (runtime integration test: worker chạy agent giả rồi `claude` thật qua adapter).
- AC-07: mục 11 và 13 (framework test trên bản ghi).
- AC-08: mục 7 và 11.3 (collaboration test: bản ghi có subagent sinh `AGENT_DELEGATED` và bản ghi con).
- AP-04, AN-06: mục 12.
- AN-01 và ranh giới goal §5: mục 3.3 (adapter không phát được event kết thúc), mục 5.
- Kịch bản tham chiếu, "thời lượng, thông tin framework, resource usage", "output cuối": mục 3.2, 10.

## Quyết định mở

1. Thêm `agent_definition` vào `AgentExecutionInput` (mục 3.1): khác biệt D-09, PM duyệt 2026-12-14 (ĐX-01 trong `00-gaps.md`).
2. Cách làm cổng duyệt lệnh shell với `claude-code` (mục 6): sau SP-02, duyệt trong luồng chạy được cho lệnh mà CLI leo thang (giữ 930 s); còn mở một điều kiện: luật `Ask` rộng (ví dụ `"Bash"`) có đưa mọi lệnh tới cổng không. Đạt thì chốt duyệt trong luồng; không đạt thì đường lùi A (R3).
3. Chế độ `api-key` có chứng minh được AC-08 không (mục 11.2): SP-02 thấy, theo danh sách tool gửi đi, `--bare` không gửi tool delegate, nên điều kiện của ĐX-10 được quan sát; AC-08 chứng minh bằng `cli-login` trên node cá nhân. Với `api-key` **chưa chốt** tới khi có API key thử xác nhận bằng phản hồi của mô hình.
4. Usage theo subagent (mục 7): đã đóng 2026-12-24. Đối chiếu `output_tokens` cho thấy tổng cộng từ message của con là sai, nên `claude-code` luôn dùng `ParentTotalOnly` khi có subagent (R4 đã xảy ra, không đổi hợp đồng).
5. Hai trường tuỳ chọn `subagentName`, `delegationRef` của `AGENT_DELEGATED` (R2, mục 7): đã đóng, PM duyệt 2026-12-15 ("Duyệt R2: thêm subagentName và delegationRef"); hình dạng ở 06 §4.
