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
  - Worker runtime kiểm `tools` và `permissions` là tập con của snapshot trước `validate`. Ticket worker (M2) làm việc này.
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
- `result` đi trong `output` của `EXECUTION_COMPLETED`, nên theo giới hạn 64 KiB của `06-event-protocol.md` mục 10. Lớn hơn thì worker ghi toàn bộ vào `out/result.json` (evidence) và `result` chỉ giữ `{"evidencePath": "result.json", "sha256": "...", "truncated": true}`. Worker luôn ghi `out/result.json`, kể cả khi result nhỏ.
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
    pub target: String,         // glob đường dẫn tương đối workspace, host, tiền tố lệnh, tên tool chuẩn, tên SecretRef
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
}
```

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
8. **Giới hạn kích thước event** theo `06-event-protocol.md` mục 10: một event tối đa 64 KiB; trích tham số và kết quả trong `AGENT_TOOL_CALL` tối đa 8 KiB mỗi trường. Phần bị cắt mang `truncated = true`, `originalBytes` và SHA-256 của bản đầy đủ; bản đầy đủ nằm trong transcript.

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
- Quan sát: mỗi tool call thấy trong luồng giao thức thành đúng một `AGENT_TOOL_CALL`, phát khi biết kết quả (payload theo mục 06: tên, trích tham số và kết quả, quyết định, thời lượng). Tool call chưa có kết quả khi agent dừng được phát lúc kết thúc với kết quả `interrupted`.
- Tripwire: nếu worker thấy một tool call mà policy cấm (cấu hình tĩnh lẽ ra phải chặn), worker kill process group của agent ngay, Output `Failed` với `PolicyViolation`. Tripwire phát hiện sau khi agent đã gửi yêu cầu; nó không thay sandbox.

**Loại 2: tool của platform** (tên `platform.*`).
- Worker phục vụ qua một server MCP nhỏ (`wb-worker mcp`, tiến trình con mà CLI spawn, nối về worker runtime qua socket trong `run/` của workspace). Research §4 nêu MCP là cách phù hợp để mở tool của platform cho agent.
- Mỗi lời gọi đi qua `ToolGate.check`: đối chiếu `permissions`, áp `timeout_ms`, phát `AGENT_TOOL_CALL` kèm quyết định (`allowed`, `denied`). Lời gọi cần duyệt phát thêm `APPROVAL_REQUIRED` và `EXECUTION_WAITING` trước khi chờ.
- Socket này là đường dẫn trên filesystem trong cùng sandbox, khác kênh IPC với daemon (stdio, không có đường dẫn; mục 04 §4.1). Agent tự nối vào socket đó cũng chỉ nhận đúng quyết định policy như CLI; socket không cấp thêm quyền. Gate giới hạn tần suất yêu cầu duyệt (tối đa một yêu cầu đang chờ mỗi execution).
- P0 chỉ có tool của platform phục vụ cho cổng duyệt (dưới đây). Không thêm tool platform nào khác khi chưa có nhu cầu.

**Cổng duyệt lệnh shell (Q-09, AC-17)**

Thứ tự ưu tiên, chọn sau spike S-03a (mục 11.5):
1. **Duyệt trong luồng.** Claude Code có cơ chế gọi một tool MCP để hỏi quyền khi chạy không tương tác (`--permission-prompt-tool`, **Chưa xác minh**). Worker chỉ tool đó vào `ToolGate`. Lệnh shell khớp luật `Ask` thì gate sinh `approvalRequestId`, tính `commandSha256` trên argv chính xác và `cwd` (trước redact), phát `APPROVAL_REQUIRED` (`kind = shell_command`, lệnh đã redact, `cwd`, `commandSha256`) và `EXECUTION_WAITING`, rồi giữ lời gọi MCP mở tới khi có quyết định. Lệnh dài hơn giới hạn preview (8 KiB) bị từ chối ngay, không xin duyệt, vì người duyệt không thấy được toàn bộ.
2. **Đường lùi A.** Tắt Bash có sẵn; worker phục vụ tool platform `platform.shell_exec` chạy lệnh bên trong sandbox sau khi gate cho phép hoặc được duyệt. Cần cờ cấu hình MCP của CLI (**Chưa xác minh**).
3. **Đường lùi B.** Shell bị cấm với `claude-code`; `validate` từ chối snapshot có `shell.mode = approval` với `policy.unsupported`; AC-17 được chứng minh bằng bước duyệt ở mức `WorkflowTask` trước khi dispatch. Mục 05 §7 hiện để cổng duyệt mức workflow ngoài P0; chọn B thì phải đưa nó vào P0 (ĐX-09 trong `00-gaps.md`, PM duyệt có điều kiện 2026-12-14: chỉ khi S-03a trượt). Đây cũng là mặc định mà `08-security-sandbox.md` (Quyết định mở 1) ghi. Chọn B nghĩa là `InBandApproval` không có trong capability của adapter.

Hành vi khi Waiting (mọi phương án duyệt trong luồng):
- Worker sống và giữ lease: heartbeat của daemon vẫn liệt kê cặp (execution, fence), nên lease được gia hạn (ADR-0005 điểm 5). Worker chiếm một suất capacity trong lúc chờ.
- Quyết định đi xuống bằng command `RESOLVE_APPROVAL` (đề xuất của mục 06 §7, thay `REQUEST_APPROVAL` của source), daemon chuyển vào worker qua IPC (mục 04 §4.2). Gate chỉ nhận quyết định có `approvalRequestId`, `fence` và `commandSha256` khớp lời gọi đang chờ, và chỉ chạy đúng argv có hash đó (mục 05 §7).
- Hạn duyệt do control plane giữ (timer `approval_expiry`, `approval.timeout_ms` mặc định 15 phút, mục 05). Hết hạn thì control plane phát `APPROVAL_REJECTED` (`reason = expired`) và gửi `RESOLVE_APPROVAL` với `rejected`. Worker không có đồng hồ duyệt riêng; nó chỉ chờ quyết định hoặc tới `deadline` của execution.
- Bị từ chối: gate trả "từ chối" cho agent. Agent tự xử lý việc bị từ chối; execution không tự Failed.
- Control plane restart trong lúc chờ không ảnh hưởng worker; command quyết định được giao lại từ outbox sau khi kết nối lại (AC-17 "sống sót qua restart").
- Hết `timeout_ms` của execution trong lúc chờ: huỷ như mục 8, `ExecutionTimeout`.

## 7. Subagent (Q-13, D-07)

Luật P0:
1. **Một cấp.** Parent được gọi subagent; subagent không được gọi tiếp. Adapter cấu hình framework chỉ cho parent dùng `agent.delegate`. Nếu adapter vẫn thấy một lần delegate có parent là subagent: tripwire, kill agent, `PolicyViolation`. (Claude Code có cho subagent gọi tiếp hay không: **Chưa xác minh**; S-03a kiểm.)
2. **Không vượt quyền parent.** Subagent chạy trong cùng tiến trình agent, cùng sandbox, cùng `ToolGate`, cùng policy snapshot. Tool của `SubagentSpec.tools` chỉ được là tập con của tool của parent; `validate` từ chối nếu không. Điều này đúng theo cấu trúc, không cần cơ chế cưỡng chế riêng.
3. **Parent tổng hợp.** Kết quả của subagent về parent bên trong framework. Chỉ Output của parent là kết quả của `AgentExecution`. Không có subagent nào được tự trả kết quả cho platform.
4. **Chỉ subagent khai báo.** Subagent phải nằm trong `agent_definition.subagents`. Subagent do repo định nghĩa (ví dụ thư mục `.claude/agents` của repo) không được nạp; đó là nội dung repo, là dữ liệu. Cưỡng chế: daemon dời file cấu hình agent của repo khi chuẩn bị workspace (mục 11.2, danh sách ở mục 11.6).

Bản ghi `AgentExecution` con (D-07):
- Worker không ghi DB. Khi thấy một lần delegate, `SubagentRegistry` cấp id con và phát `AGENT_DELEGATED { childExecutionId, parentExecutionId, purpose }` (payload của 06 §4, chủ của C3). `subagentName` và `delegationRef` thêm sau dưới dạng trường tuỳ chọn khi SP-02 câu 1 có kết quả (R2; thay đổi cộng thêm, PM quyết vì chạm 06); tới lúc đó adapter giữ `delegationRef` trong bảng nội bộ của nó (WB-001 W2, D3).
- Worker sinh id con (UUIDv7, theo quy ước id của `07-schema-data-ownership.md` mục 1) đúng một lần, ghi vào event. Gửi lại at-least-once là gửi lại chính event đã spool, nên id không đổi; control plane dedupe event theo `(streamId, sequence)` và insert bản ghi con `ON CONFLICT DO NOTHING`. Adapter giữ bảng `delegationRef` sang id con để gắn các message sau của subagent; `delegationRef` là id của lời gọi delegate trong framework (Claude Code: id của tool_use; **Chưa xác minh** là có định danh ổn định).
- Control plane tạo bản ghi con khi ingest `AGENT_DELEGATED`: cùng `task_id`, `node_id`, `worker_id` với parent; có `parent_execution_id`, `attempt` của parent; không lease, không fence riêng, không dispatch (ADR-0005 điểm 5). Control plane từ chối `AGENT_DELEGATED` có parent là một subagent (lỗi toàn vẹn, audit).
- Event của con đi trên stream của worker parent, với `executionId` = id con (ADR-0005 điểm 1). `AGENT_STARTED` và `AGENT_COMPLETED` của con đánh dấu đầu và cuối.
- Parent kết thúc trong khi con chưa kết thúc: parent Failed hoặc Cancelled thì con nhận cùng trạng thái; parent Completed thì con còn Running sang Cancelled (khớp `05-workflow-state-machine-durable-execution.md` mục 4). Con đã có `AGENT_COMPLETED` giữ trạng thái của nó.
- Parent có attempt mới: con của attempt cũ giữ nguyên làm lịch sử, đã kết thúc theo luật trên; attempt mới sinh con mới với id mới.

Usage theo subagent:
- `ResourceUsage` của parent là tổng của cả execution (gồm subagent), lấy từ báo cáo cuối của framework.
- Usage của con chỉ ghi khi framework báo riêng cho từng subagent; khi đó `attribution = Exact`. Nếu không, usage của con để trống và parent ghi `attribution = ParentTotalOnly`. Claude Code có báo usage riêng cho subagent hay không: **Chưa xác minh**. Nếu không, phần "usage theo từng subagent" trong lý do của D-07 chỉ đạt một nửa: truy vết đạt, usage không đạt.

## 8. Cancellation và timeout

- `cancel(execution_id)` kích `CancellationToken` rồi thực hiện dừng có ân hạn theo giao thức (Claude Code: SIGINT; ACP: thông báo huỷ của giao thức). Hàm trả về ngay.
- Thang leo thang do `AgentSpawner` thực hiện trên cả process group của agent, nên tool là cháu (lệnh shell, server MCP) cũng chết:
  1. tín hiệu dừng của giao thức, chờ `cancel_grace` (= `graceMs` của `CANCEL_EXECUTION`, lấy từ `cancel.grace_ms` của task, mặc định 30 s, mục 05 §6.1);
  2. SIGTERM cho process group, chờ `kill_grace / 3` (`killGraceMs` của `CANCEL_EXECUTION`, mặc định 15 s, nên 5 s; mục 05 §5);
  3. SIGKILL cho process group.
  Worker luôn kết thúc thang trước khi daemon kill sandbox ở `cancel_grace + kill_grace` (04 §12), nên agent bỏ qua SIGINT vẫn ra event kết thúc của chính worker.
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
- `message` viết cho người, đã redact. Chi tiết gốc chỉ trong `framework_detail`.
- `retryable` là gợi ý. Lớp retry (hạ tầng, framework, agent reasoning) và số lần do mục 09 và policy của task quyết.

## 10. Báo cáo usage

- Worker đo: thời gian đồng hồ, CPU và RSS tối đa của tiến trình agent (rusage của con sau `wait`), số tool call và số bị từ chối, số subagent.
- Framework báo: token theo model, số lượt, tiền tự ước lượng (nếu có).
- Usage cuối nằm trong Output và trong payload event kết thúc. Usage tạm (`EXECUTION_PROGRESS kind = usage`) tuỳ chọn, tối đa một lần mỗi 10 s.
- Kịch bản tham chiếu đòi "thời lượng, thông tin framework, resource usage": thời lượng và usage từ event kết thúc; thông tin framework từ `AGENT_STARTED`.

## 11. Adapter `claude-code` (đạt AC-06, AC-07, AC-08)

### 11.1 Lệnh spawn

Phần đã có nguồn (research §4): `claude -p --output-format stream-json --verbose`, ra NDJSON; `--json-schema` có tồn tại; SIGINT kết thúc lượt sạch; `system/init` có mảng `capabilities`.

Quyết định:
- Không dùng `--include-partial-messages`: P0 không cần stream từng token lên UI, và cờ này làm luồng lớn hơn nhiều.
- Có `output_schema` thì thêm `--json-schema`; worker kiểm lại result theo schema, sai thì `AgentNoResult`.
- Prompt qua stdin (luật mục 4.2).
- Thêm khi S-03a xác nhận (đều **Chưa xác minh**): `--model`, `--max-turns`, cờ cho phép và cấm tool, `--permission-prompt-tool`, cấu hình MCP chỉ từ file của worker và bỏ qua `.mcp.json` của repo, định nghĩa subagent qua dòng lệnh, chọn nguồn settings.
- Không bật sandbox riêng của Claude Code. Sandbox của platform là ranh giới; cách xử lý lồng nhau theo kết quả spike Seatbelt (ADR-0003 điểm 6). SP-01 đã xác nhận Seatbelt không lồng được (mục 08 §7), nên sandbox riêng của CLI luôn tắt trong worker; CLI có chạy khi tắt hay không còn chờ phần CLI thật của SP-01.

### 11.2 Hai chế độ credential (ADR-0007; chuỗi rủi ro ở ADR-0003)

| | `api-key` | `cli-login` |
|---|---|---|
| Cờ | `--bare` | không `--bare` (research §4: `--bare` không dùng đăng nhập gói) |
| Credential | Key không vào sandbox (ADR-0016, proposed, ĐX-59): `ANTHROPIC_BASE_URL` trỏ relay credential của daemon trong sandbox, `ANTHROPIC_API_KEY` là giá trị giữ chỗ mỗi execution; relay gắn key thật. **Chưa xác minh** `ANTHROPIC_BASE_URL` chạy với `--bare` trên phiên bản ghim (SP-02 câu 10); tới khi xác nhận, key thật trong môi trường worker và chỉ người có `secret.write` chạy được chế độ này | CLI tự đọc đăng nhập của nó; sandbox chỉ mở đúng chỗ lưu đó, chỉ cho ghi file credential hoặc token (`08-security-sandbox.md` §6.1, §6.2); `ANTHROPIC_API_KEY` bị xoá khỏi môi trường để CLI không ưu tiên key |
| `HOME` | `workspace/home` (trống, riêng execution) | macOS: `HOME` thật của chủ node, vì CLI tìm đăng nhập ở đó, với profile chỉ cho ghi file credential. Linux: `workspace/home` với thư mục cấu hình CLI bind mount chỉ đọc, file credential đọc ghi (08 §6.1) |
| Biến thêm | `DISABLE_AUTOUPDATER=1` | `DISABLE_AUTOUPDATER=1` (CLI không tự thay binary); cả hai **Chưa xác minh** tên biến trên phiên bản ghim |
| Hook `.claude/settings.json` và `.mcp.json` của repo | Biện pháp cứng chung cho cả hai chế độ: daemon dời các file trong danh sách mục 11.6 ra khỏi `repo/`, sang `repo-agent-config/` cạnh `repo/` trong thư mục attempt, khi chuẩn bị bản sao workspace (`08-security-sandbox.md` mục 13, `04-daemon-worker-process.md` mục 9), nên CLI không tìm thấy chúng. Thêm: `--bare` được giả định là bỏ qua chúng (**Chưa xác minh**) | Research §4: không `--bare` thì CLI chạy chúng mà không hỏi; việc dời file làm điều đó vô hại khi danh sách đủ. Thêm: (1) chỉ cho workload tin cậy trên node cá nhân của chính chủ (ADR-0003 điểm 2, ADR-0007 điểm 2); (2) sandbox chặn ghi ngoài workspace và mạng ngoài allowlist; (3) nếu S-03a xác nhận có cờ bỏ qua settings và MCP của project thì luôn bật |
| Settings, hook, MCP cấp user của chủ node | không | có chạy; là cấu hình của chính chủ, vẫn bị sandbox giới hạn |
| Node | `shared`; `personal` chỉ khi admin bật (ADR-0007 điểm 3) | chỉ `personal`, chỉ task của chủ node |

Hai hệ quả chưa xác minh, quyết định khả năng của chế độ `api-key`:
- `--bare` có còn cho dùng subagent không. Nếu không, AC-08 chỉ chạy được với `cli-login`, và node dùng chung không chứng minh được subagent.
- `--bare` có còn tự nạp project context (file hướng dẫn của repo) không. Kịch bản tham chiếu không phụ thuộc điều này: agent đọc project context bằng tool đọc file, coi là dữ liệu. Đây cũng là hành vi mong muốn theo luật "nội dung repo là dữ liệu".

Môi trường của tiến trình agent (danh sách trắng): `PATH` tối thiểu, `LANG`, `HOME` (theo bảng), `TMPDIR=workspace/tmp`, `WB_OUTPUT_DIR`, biến proxy trỏ tới relay của egress proxy (mục 04, 08), base URL và giá trị giữ chỗ với `api-key` (không có giá trị secret, trừ giai đoạn tạm của ADR-0016 điểm 6), `DISABLE_AUTOUPDATER=1`. Môi trường của daemon không bao giờ lọt vào.

### 11.3 Ánh xạ NDJSON sang event

Cột "Nguồn" ghi chi tiết nào research đã nêu. Dòng "Chưa xác minh" phải được chốt bằng bản ghi của phiên bản đã ghim trước khi viết bộ dịch.

| Message của stream-json | Event platform | Nguồn |
|---|---|---|
| `system` subtype `init` | `AGENT_STARTED` (phiên bản, model, danh sách tool, `capabilities`); kiểm `capabilities` cần thiết, thiếu thì `RuntimeUnavailable` | research §4 |
| message assistant có khối tool_use | chưa phát event; adapter ghi nhớ lời gọi (tên chuẩn, input cắt và băm); tripwire kiểm ở đây | Chưa xác minh |
| tool_use của tool delegate (Task) | `AGENT_DELEGATED` + `AGENT_STARTED` cho con | Chưa xác minh |
| message mang dấu "thuộc subagent" (trường kiểu `parent_tool_use_id`) | event gắn `executionId` của con | Chưa xác minh |
| message user có khối tool_result | một `AGENT_TOOL_CALL` (tham số, trích kết quả, thời lượng, quyết định); với delegate: `AGENT_COMPLETED` của con | Chưa xác minh |
| hết một lượt assistant | `EXECUTION_PROGRESS kind = turn` (gộp, tối đa một event mỗi 2 s) | Chưa xác minh |
| `result` thành công | `AGENT_COMPLETED` của parent; result, usage, số lượt, tiền tự báo vào Output | Chưa xác minh (tên trường) |
| `result` lỗi (hết lượt, lỗi khi chạy) | `AgentNoResult` hoặc `FrameworkCrashed` theo bảng dịch | Chưa xác minh |
| loại khác | bỏ qua, đếm | luật mục 4.4 |
| tiến trình thoát mã khác 0, không có `result` | `FrameworkCrashed`; nếu stderr cho thấy lỗi đăng nhập hoặc key thì `CredentialUnavailable` | Chưa xác minh (mẫu stderr) |

### 11.4 Health check và phiên bản

- `health_check` chạy `claude --version` trong cùng hồ sơ cô lập, không mạng. Không chạy mô hình, không đọc credential.
- Khác ADR-0001 điểm 4 một chút (đề xuất của kiến trúc sư): ADR-0001 cho `healthCheck` đọc `capabilities` của `system/init`. Muốn có `system/init` phải bắt đầu một phiên thật. Vì vậy `capabilities` được kiểm ở đầu mỗi `execute`; thiếu thì thất bại sớm với `RuntimeUnavailable`.
- Trạng thái đăng nhập `cli-login` không được kiểm trước, vì platform không đọc credential (ADR-0007). Chưa đăng nhập thì lần chạy đầu thất bại với `CredentialUnavailable`, không retry, UI bảo chủ node đăng nhập CLI.
- Adapter khai báo phiên bản tối thiểu (chốt sau S-03a). Dưới mức đó: `Unavailable`. Mới hơn bản ghi contract test cao nhất: `Degraded`.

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

Kết quả là ghi chú cộng bộ bản ghi đầu tiên cho contract test, không phải mã giao.

### 11.6 Danh sách file cấu hình agent của repo (mục này sở hữu, theo yêu cầu của mục 08 §13)

Khi `filesystem.repoAgentConfig = ignore`, daemon dời các đường dẫn sau, ở gốc repo và ở mọi thư mục con, ra khỏi `repo/` sang `repo-agent-config/` cạnh `repo/` trong thư mục attempt (giữ đường dẫn tương đối; luật mở không theo link, không vượt mount và `renameat` ở 04 §9.1). Đích nằm ngoài cây mà CLI duyệt từ cwd `repo/`, và repo không chiếm trước được tên đích. **Chưa xác minh** (SP-02 câu 9): CLI có tìm file cấu hình ở thư mục cha của cwd hay không, và có nạp `CLAUDE.md` của một thư mục ngoài cwd khi agent đọc file trong `../repo-agent-config/` không (nếu có, S-03 phải chứng minh lại và daemon đổi sang đặt `repo-agent-config/` ngoài vùng sandbox đọc được); nếu CLI tìm ở thư mục cha, nó thấy thư mục attempt, nơi không có file nào mang tên CLI tìm (các file đã dời nằm trong thư mục con `repo-agent-config/`, không phải tên mà CLI dò ở thư mục cha). Phạm vi: chỉ file có sẵn lúc chuẩn bị workspace; agent tạo lại giữa lúc chạy thì không bị dời (08 §13 ghi giới hạn này):
- `claude-code`: `.claude/` (settings có hook, agents, commands, skills), `.mcp.json`, `CLAUDE.md`, `CLAUDE.local.md`.
- `codex` (spike): `AGENTS.md`, `.codex/`.

**Chưa xác minh**: danh sách đủ của từng CLI, và CLI có tìm file hướng dẫn ở thư mục con hay thư mục cha không. S-03a ghi lại bằng cách theo dõi file mà CLI mở. Mỗi adapter khai báo danh sách này như một hằng. Daemon nhận danh sách qua kết quả `wb-worker --capabilities`, nên daemon không tự biết tên framework (luật của `02-component-module-boundary.md`).

## 12. Spike adapter `acp` (kiểm chứng abstraction)

Mục đích: chứng minh trait và kiểu ở mục 2, 3 không bị cắt theo hình Claude Code (anti-pattern trừu tượng hoá sớm; ADR-0001 điểm 5). Kết quả là ghi chú và mã spike; hợp đồng adapter v1 chỉ đóng băng sau khi spike có kết luận.

Phạm vi:
- Client ACP trong `wb-worker::adapter::acp`, dùng crate `agent-client-protocol`, ghim giao thức v1, không dùng v2 Preview (research §4).
- Đích 1: `codex` qua `codex-acp`, chỉ `api-key`.
- Đích 2: `custom`, một agent ACP nhỏ viết bằng SDK Python hoặc TypeScript, đọc một file trong workspace và trả lời.
- Hồ sơ cô lập `process` trên Linux hoặc macOS. Không cần container.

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
2. Cách làm cổng duyệt lệnh shell với `claude-code` (mục 6): duyệt trong luồng, đường lùi A hay B. Chốt sau S-03a.
3. Chế độ `api-key` có chứng minh được AC-08 không (`--bare` và subagent, mục 11.2). Chốt sau S-03a; nếu không, collaboration test chạy trên node cá nhân với `cli-login`.
4. Usage theo subagent (mục 7): phụ thuộc S-03a.
