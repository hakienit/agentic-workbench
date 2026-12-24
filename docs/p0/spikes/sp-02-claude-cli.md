# SP-02: sự kiện về Claude Code (S-03a)

Trạng thái: **một phần.** 13 câu của `docs/p0/03-agent-runtime-adapter-spec.md` §11.5 đã chạy trên `claude` 2.1.346 bằng tài khoản đăng nhập sẵn của máy (PM cho phép riêng cho SP-02, 2026-12-15). Có câu trả lời quan sát được cho 1 đến 8, 10 (nửa `--bare`), 12; trả lời một phần cho 9, 11, 13; ghi "chưa trả lời" kèm lý do ở mục 4. Quan trọng: **mọi lần chạy đăng nhập thật đi qua proxy viết lại request của chủ máy** (mục 1), nên số token và bản ghi là của đường đó. Mã spike ở `spikes/sp-02-claude-cli/` (bỏ đi, không phải mã sản phẩm); dữ liệu thô đã redact ở `spikes/sp-02-claude-cli/results/`; bản ghi cho contract test ở `spikes/sp-02-claude-cli/fixtures/2.1.346/`. Kế hoạch (`10-implementation-plan-acceptance-tests.md` §4) đặt tên ghi chú này là `sp-02-claude-code.md`; yêu cầu của phiên chạy là `sp-02-claude-cli.md`; file này theo yêu cầu của phiên chạy.

Máy: macOS (Darwin 27.2.0) arm64, ngày chạy 2026-12-15. Phiên bản ghim: **`claude` 2.1.346** (Mach-O arm64 gốc, cài qua npm toàn cục, `bin/claude.exe` 319 535 184 byte). Không chạy lại trên Linux.

## 1. Cách làm và giới hạn của bằng chứng

- **Tài khoản.** Chỉ dùng đăng nhập sẵn của máy, chỉ cho lệnh `claude -p`. Không đọc, in hay chép credential; không có email, tên tổ chức hay đường dẫn người dùng trong file nào của spike (xem "Redact" bên dưới). Không chạy `claude` trong `sandbox-exec`; SP-01 không bị chạm.
- **Chạy.** `spikes/sp-02-claude-cli/run.py` chạy đúng một lệnh `claude -p ...` mỗi lần, prompt qua stdin (03 §4.2), cwd là repo thử dưới thư mục tạm của phiên (`.../scratchpad/sp02-work/`), nhóm tiến trình riêng (`start_new_session`), SIGINT đặt lại về mặc định trong con, giới hạn thời gian mỗi lệnh, bộ đếm từ chối lần chạy thứ 61 (đếm cả lần lỗi tham số). **58 lần gọi `claude`** trong tổng 60 (đếm cả lần lỗi tham số và các lần đã bị ghi đè dữ liệu).
- **Môi trường của con là danh sách trắng:** `PATH`, `HOME`, `USER`, `LANG`, `TMPDIR`, `DISABLE_AUTOUPDATER=1`, và `ANTHROPIC_BASE_URL` thừa kế (đường provider của chủ máy, một proxy loopback tuân theo quy tắc "không đổi endpoint" của chủ máy, giữ nguyên; giá trị được thay bằng `<owner-base-url>`). **Giới hạn bằng chứng:** proxy đó viết lại request (mô hình thấy một tool do proxy thêm mà `init.tools` không liệt kê, ví dụ lần chạy `forbidden-tool-disallowed-rule` với `init.tools: []`), nên mọi số token, `cache_*`, thời gian và bản ghi của lần chạy đăng nhập thật được thu qua nó, không phải đường trực tiếp tới nhà cung cấp. Biến `CLAUDE_*` của phiên cha, trong đó có một token nhắn tin, không truyền xuống. Chỉ ghi tên biến (`env_names` trong `*.meta.json`).
- **Cờ nền** (`BASE` trong `run.py`): `-p --output-format stream-json --verbose --no-session-persistence --setting-sources project --strict-mcp-config --model haiku --system-prompt "..."`. Mục đích: `system/init` và câu trả lời không mang hook, plugin, connector, CLAUDE.md của chủ máy; ít token hơn. Mô hình: `claude-haiku-5-5` cho mọi câu, trừ một lần `--permission-mode plan` mà CLI tự dùng `claude-sonnet-5-5` (chạy đó tốn $0.015). Câu 7 và 8 dùng haiku.
- **Redact.** `redact.py` chạy trong tiến trình trước mọi lần ghi; không có bản thô trên đĩa. Thay: đường dẫn người dùng, thư mục tạm, email, UUID (`<uuid-N>`, ổn định trong một lần chạy), `toolu_`/`msg_`/`req_` (`toolu_<N>`, giữ quan hệ), `sk-ant-*`, `Bearer ...`, cổng loopback, trường tên `email`, `account`, `organization`, `credential_expires_at`, ...; trong `system/init` bỏ tên skill, slash command, plugin, connector claude.ai và `additional_directories` (giữ khoá); cắt output hook của chủ máy còn 60 ký tự. Log `--debug-file` đã lọc còn dòng cấu hình, mạng, hook, ghi file. Kiểm cuối: grep toàn bộ `results/` và `fixtures/` tên người dùng, tên dự án, email, `sk-ant-`: 0 kết quả.
- **Hai giới hạn do môi trường:**
  1. Bản thân CLI **không nạp `CLAUDE.md` dưới đường dẫn có hình `claude/s/<12 chữ số>/scratchpad`** (log: `[CLAUDE.md] not loading ...: it, or what it links to, is in a session's scratchpad ... To load it, move it out of that folder.`). Luật của phiên chạy bắt cwd nằm trong thư mục tạm đó, nên mọi phần của câu 3, 4, 9 cần nạp `CLAUDE.md` không quan sát được (ghi từng chỗ).
  2. Không có `fs_usage` hay `dtruss` (cần root). "Mở file" suy ra từ ảnh hưởng quan sát được (marker của hook, `init.agents`, `init.mcp_servers`, log `--debug-file`) và từ so sánh tên và mtime của `~/.claude` trước và sau (`--snap`, chỉ `os.stat`). Đó là "đã nạp (ảnh hưởng quan sát được)", không phải "đã mở".
- **Stub cục bộ.** Câu 4 và 10 dùng một server giả trên `127.0.0.1` ghi method, path, tên header và tên tool trong body, không ghi giá trị header hay body; chỉ `--bare` với key giả (`wb-placeholder-not-a-key`) trỏ vào đó, không bao giờ một lần chạy dùng đăng nhập thật.

## 2. Kết luận

| # | Câu hỏi (03 §11.5) | Kết quả | Bằng chứng ngắn |
|---|---|---|---|
| 1 | Hình dạng message; định danh delegate ổn định; dấu "thuộc subagent" | **CÓ** | Tool delegate tên `Agent` trong `tool_use` (`init.tools` ghi `Task`). `tool_use.id` giống `system/task_started.tool_use_id`, `parent_tool_use_id` của mọi message con, `system/task_notification.tool_use_id`, `tool_result.tool_use_id`; thêm `task_id` = `agentId`. Mục 3.1 |
| 2 | Cờ `--model`, `--max-turns`, cờ tool, MCP, nguồn settings, `--permission-prompt-tool` | **CÓ**, hai cờ ẩn khỏi `--help` | `--max-turns` và `--permission-prompt-tool` không có trong `claude --help` nhưng chạy và có tác dụng. Mục 3.2 |
| 3 | Bỏ qua settings và `.mcp.json` của project khi không `--bare` | **CÓ** | `--setting-sources user`, `--safe-mode` và `--restricted`: hook không chạy, `projagent` vắng, `.mcp.json` không nạp. Mặc định: hook chạy, `.mcp.json` tự `connected` không hỏi. `CLAUDE.md` chưa quan sát. Mục 3.3 |
| 4 | `--bare` còn subagent và project context | **KHÔNG còn subagent** (với các bộ tool đã thử: mặc định, `--tools default`, `--tools Read,Task,Agent`); project context chưa quan sát | `--bare` bỏ tool delegate: request tới stub chỉ có `Bash, Edit, Read`; `--tools default` vẫn vậy; `--tools Read,Task,Agent` chỉ `Read`. Khai `--agents` vẫn hiện trong `init.agents`. Mục 3.4 |
| 5 | Usage theo subagent | **MỘT PHẦN**: có số theo `tool_use_id`, nhưng là ảnh chụp của request cuối, không cộng dồn | `tool_use_result.usage`, `task_notification.usage` gắn `tool_use_id`; `result.usage` chỉ là parent; `modelUsage` gộp parent và mọi subagent. Mục 3.5 |
| 6 | Subagent gọi tiếp subagent | **CÓ, mặc định cho phép** | `spawn_depth: 2`, `subagent_stats.max_depth: 2`, `spawned_by_subagents: 1`. Khai `tools` của subagent không có `Agent`: con tự báo không có tool (chưa thấy danh sách tool của con). Mục 3.6 |
| 7 | Lời gọi MCP giữ mở 15 phút | **CÓ** (cho lệnh mà CLI leo thang lên cổng) | Giữ 930 s thành công cho cả tool permission-prompt và MCP thường. Lệnh chỉ đọc như `echo` CLI tự cho phép, không gọi cổng. Luồng im lặng trong lúc chờ (permission-prompt) hoặc `tool_progress` mỗi 30 s (MCP thường). Mục 3.7 |
| 8 | `result` sau SIGINT | **CÓ** | `result` subtype `error_during_execution`, `terminal_reason` `aborted_tools` hoặc `aborted_streaming`, exit 0, vài chục ms sau tín hiệu. SIGTERM: exit 143, không có `result`. Mục 3.8 |
| 9 | File cấu hình repo nào được nạp; thư mục con; cwd là bản sao đã dời file | **MỘT PHẦN** | Khi cwd là gốc git: settings, hook, agents của thư mục cha không nạp. `CLAUDE.md`, `AGENTS.md`: CLI dò mọi thư mục tổ tiên nhưng luật scratchpad chặn nạp; chưa quan sát nạp. Mục 3.9 |
| 10 | `ANTHROPIC_BASE_URL` với `--bare`; đường HTTP tới nhà cung cấp | **CÓ** (nửa `--bare`); nửa không `--bare` chưa kiểm | Tôn trọng, với điều kiện settings của user không nạp; `~/.claude/settings.json` `env` ghi đè biến tiến trình kể cả khi `--bare`. Đường: `HEAD /api/hello`, `POST /v1/messages?beta=true`. Mục 3.10 |
| 11 | Biến tắt tự cập nhật; nơi giữ credential `cli-login` trên Linux | **MỘT PHẦN** | `DISABLE_AUTOUPDATER` có trong binary, log ghi "auto-updater disabled"; chưa chạy đối chứng. Linux: chưa trả lời. macOS: không có file credential trong `~/.claude`. Mục 3.11 |
| 12 | Biến tắt traffic không thiết yếu; host còn gọi | **CÓ** | `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` bỏ `http-intake.logs.us5.datadoghq.com`; còn `api.anthropic.com`. Mục 3.12 |
| 13 | `cli-login` đọc và ghi file nào; chỉ file credential ghi được; `CLAUDE_CONFIG_DIR` riêng | **MỘT PHẦN** | Ghi gắn được với lần chạy: `plugins/store`, `sessions/` (lần chạy sạch), `session-env/<id>` (lần chạy có Bash); `~/.claude.json` ghi nguyên tử theo log nhưng không thấy ở mọi lần chạy. Đổi `HOME` hoặc `CLAUDE_CONFIG_DIR` thì mất đăng nhập. Phép thử "chỉ file credential" chưa trả lời. Mục 3.13 |

Theo tiêu chí "Đạt" của mục 10 §4 (câu 1, 2, 8, 9, 10, 11, 13 có câu trả lời và bản ghi): **chưa đạt.** Câu 1, 2, 8 đạt; câu 10 nửa đạt; câu 9, 11, 13 còn thiếu phần nêu ở mục 4. Bộ dịch ở 03 §11.3 viết được cho các dòng đã quan sát (mục 3.1 cuối); dòng "Chưa xác minh" còn lại là câu 9 (CLAUDE.md), 11 (Linux), 13.

### Rủi ro hợp đồng (change-procedure R2 đến R4)

| Rủi ro | Kết quả | Hệ quả |
|---|---|---|
| **R2** (`AGENT_DELEGATED`, câu 1) | **Không kích hoạt.** Có định danh ổn định. | Hai trường tuỳ chọn cộng thêm (06 §9; PM quyết vì chạm 06): `delegationRef` = `id` của `tool_use` tên `Agent` (cũng xuất hiện là `task_started.tool_use_id`, `parent_tool_use_id` của message con, `task_notification.tool_use_id`); `subagentName` = `task_started.subagent_type` (= `tool_use.input.subagent_type`). Id thứ hai ổn định: `task_id` = `agentId` (chuỗi 17 ký tự thập lục phân, ví dụ `a48069a4315e1f961`). AC-08 khẳng định theo định danh, không cần theo thứ tự. |
| **R3** (cổng duyệt, câu 7) | **Chưa kích hoạt, với một điều kiện: đường duyệt trong luồng chạy được cho lệnh mà CLI leo thang.** | `--permission-prompt-tool mcp__<server>__<tool>` có (ẩn khỏi `--help`). Vào: `{"tool_name","input","tool_use_id"}`. Ra (text JSON trong content MCP): `{"behavior":"allow","updatedInput":<input>}` hoặc `{"behavior":"deny","message":"..."}`. Giữ 930 s không bị cắt. Ba lưu ý: (a) trong lúc chờ **không có event nào** trong luồng stdout (im lặng 930 s), nên chuyển Pending sang WaitingForApproval phải do gate của worker phát từ chính lời gọi MCP; (b) **CLI không gọi cổng cho lệnh nó tự cho phép**: `echo readonly-test` chạy với `permission_decision {"decision":"accept","source":"config","reason_type":"subcommandResults"}` và stub nhận 0 lời gọi (`results/r3-readonly-via-prompt-tool`). Với luật `--settings '{"permissions":{"ask":["Bash(echo *)"]}}'` lời gọi tới stub (`results/r3-ask-rule-via-prompt-tool`). Vậy AC-17 (`shell.mode = approval`) đòi adapter dịch mọi luật `Ask` thành `permissions.ask` trong file `--settings` của worker; luật rộng hơn như `"Bash"` chưa thử, nên **phủ đầy đủ của luật Ask chưa chứng minh**; (c) hạn duyệt 900 s của control plane nhỏ hơn thời gian đã thử (930 s). Nếu (b) không đạt với luật rộng, đường lùi A vẫn là điều kiện kích hoạt R3. |
| **R4** (usage theo subagent, câu 5) | **Chưa kích hoạt nhưng `Exact` chưa chứng minh cho số cộng dồn.** | Có số theo subagent gắn `tool_use_id` của delegate, nhưng **là ảnh chụp của request API cuối của con**, không phải tổng: ở `subagent` con gọi API hai lần (cache tạo 2289 rồi 105 với cache đọc 2289); `tool_use_result.usage` là `{input 2, output 254, cache_creation 105, cache_read 2289}` và `totalTokens` 2650 là tổng của đúng bản ghi đó; `task_progress.usage.total_tokens` 2292 là trạng thái sau lần gọi đầu. Tổng cộng dồn của con cho `cache_creation` là 2394. Muốn số cộng dồn: cộng `message.usage` của các message có `parent_tool_use_id` (output là số một phần khi đang stream), hoặc lấy `result.modelUsage − result.usage` (cho **mọi** subagent cùng nhau, không tách từng con). Điều chỉnh 03 §7: `result.usage` của CLI **chỉ là parent**; `result.modelUsage` là parent cộng subagent theo mô hình. Chưa đối chiếu hết `output_tokens`. Đề xuất: `attribution = Exact` chỉ khi tổng được cộng từ message của con; nếu không, `ParentTotalOnly` kèm tổng chung từ `modelUsage`. **Đính chính 2026-12-24 (WB-010): đã đối chiếu `output_tokens`, tổng cộng từ message của con sai (16 so với 339, 18 so với 146), nên R4 đã xảy ra; dùng `ParentTotalOnly`, không đổi hợp đồng (03 §7).** |

## 3. Bằng chứng theo câu

Ký hiệu: `<uuid-N>`, `toolu_<N>`, `$WORK` là placeholder của redact. Lệnh đủ ở `cmd` trong `results/<tên>.meta.json`. "Fixture" là file trong `fixtures/2.1.346/`.

### 3.1 Câu 1: hình dạng message, định danh delegate

Các `type` thấy trong luồng (`--output-format stream-json --verbose`): `system/init`, `assistant`, `user`, `result`, `rate_limit_event`, `system/thinking_tokens`, `system/status`, `system/hook_started`, `system/hook_response`, `system/permission_denied`, `system/task_started`, `system/task_progress`, `system/task_updated`, `system/task_notification`, `system/background_tasks_changed`, `system/ui_invalidate`, `tool_progress`, và (khi `--include-partial-messages`) `stream_event`.

`system/init` (fixture `success`; khoá chính): `cwd`, `session_id`, `tools`, `mcp_servers`, `model`, `permissionMode`, `apiKeySource` (`none` với đăng nhập gói, `ANTHROPIC_API_KEY` với key), `claude_code_version` (`2.1.346`), `agents`, `capabilities` (28 chuỗi, ví dụ `interrupt_receipt_v1`, `mcp_call_check_permissions_v1`), `memory_paths`, `sandbox_enabled`.

Delegate (fixture `subagent`, foreground; dòng 4 đến 15):

```
assistant  {"type":"tool_use","id":"toolu_<1>","name":"Agent","input":{"description":"Count lines of a.txt","prompt":"...","subagent_type":"helper","run_in_background":false},"caller":{"type":"direct"}}   parent_tool_use_id=null
system/task_started {"task_id":"a48069a4315e1f961","run_id":"...","tool_use_id":"toolu_<1>","subagent_type":"helper","is_backgrounded":false,"spawn_depth":1,"task_type":"local_agent","accepts_messages":true,...}
user       (prompt của con)      parent_tool_use_id="toolu_<1>"
assistant  tool_use Read của con parent_tool_use_id="toolu_<1>"
user       tool_result của con   parent_tool_use_id="toolu_<1>"
system/task_progress     {"task_id":...,"tool_use_id":"toolu_<1>","last_tool_name":"Read","usage":{"total_tokens":2292,"tool_uses":1,"duration_ms":1052}}
system/task_updated      {"task_id":...,"patch":{"status":"completed","end_time":...}}
system/task_notification {"task_id":...,"tool_use_id":"toolu_<1>","status":"completed","summary":"3","output_file":"...","usage":{"total_tokens":2650,"tool_uses":1,"duration_ms":3112}}
user       tool_result của Agent  tool_use_id="toolu_<1>"  parent_tool_use_id=null
           tool_use_result {"status":"completed","agentId":"a48069a4315e1f961","agentType":"helper","toolsUsed":["Read"],"content":[{"type":"text","text":"3"}],"resolvedModel":"claude-haiku-5-5","totalDurationMs":3113,"totalTokens":2650,"totalToolUseCount":1,"usage":{...},"toolStats":{...}}
```

- Dấu "thuộc subagent" là `parent_tool_use_id` (khác `null`) trên `assistant` và `user`; giá trị là `id` của `tool_use` delegate.
- Không có `--forward-subagent-text`: message của con chỉ gồm prompt, `tool_use` và `tool_result`. Có cờ (fixture `subagent-forward-text`, `results/subagent-forward-fg.*`): thêm các message `assistant` `thinking` và `text` của con, cùng `parent_tool_use_id`. Cờ không làm con chạy nền.
- Con chạy nền (mô hình bỏ trống `run_in_background`; fixtures `subagent-forward-text`, `results/nested-subagent-readonly-tools.*`): `tool_use_result` là `{"isAsync":true,"status":"async_launched","agentId":...,"outputFile":...}`, `system/background_tasks_changed` liệt kê task, `task_started.is_backgrounded: true`, và **luồng có hai event `result`** (`result_index` 0 rồi 1). Trong `subagent-forward-text` cả hai đến cuối luồng, sau `task_notification`, một `system/init` thứ hai (dòng 18) và `assistant` `text` của lượt đánh thức (dòng 19); `result` đầu `num_turns: 2`, `result` sau `num_turns: 1`. Trong `results/nested-subagent-readonly-tools` `result` đầu đến ngay sau lời của parent, trước các message của con. Adapter không được coi `result` đầu là kết thúc khi còn task nền (`background_tasks_changed.tasks` không rỗng), và phải chấp nhận `system/init` thứ hai.
- Tên tool: `init.tools` ghi `Task`, `tool_use.name` ghi `Agent`. `--allowedTools Read Task` cho phép lời gọi `Agent`. Danh sách cho phép, tripwire và bộ dịch phải coi hai tên là một.
- Message mang `uuid`, `session_id`, `timestamp` hoặc `written_at`, `request_id` (assistant).

Bảng 03 §11.3 sau spike (cột "Quan sát" mới):

| Message stream-json | Quan sát |
|---|---|
| `system/init` | Có; `capabilities` là mảng chuỗi (28); `claude_code_version` |
| assistant có `tool_use` | Có; `message.content[].{type,id,name,input,caller}`; `parent_tool_use_id` |
| `tool_use` delegate | Tên `Agent`; ngay sau là `system/task_started` (`task_id`, `subagent_type`, `spawn_depth`, `is_backgrounded`) |
| message "thuộc subagent" | `parent_tool_use_id` = `id` của `tool_use` delegate |
| user có `tool_result` | `message.content[].{type:"tool_result",tool_use_id,content,is_error?}`; thêm top-level `tool_use_result` và `tool_result_meta[].permission_decision {decision, source, reason_type}` |
| delegate xong | `system/task_notification` (`status`, `summary`, `usage`); `tool_result` của `Agent` mang `tool_use_result` |
| hết lượt assistant | Không có event "hết lượt" riêng; `assistant` cuối cùng rồi `result`. Có `rate_limit_event` sau tool đầu |
| `result` thành công | `subtype:"success"`, `is_error:false`, `num_turns`, `stop_reason`, `terminal_reason:"completed"`, `result` (chuỗi), `usage`, `modelUsage`, `total_cost_usd`, `permission_denials[]`, `subagent_stats`, `structured_output` (khi `--json-schema`) |
| `result` lỗi | Mục 5 |
| loại khác | `rate_limit_event`, `system/thinking_tokens`, `system/status`, `system/hook_*`, `tool_progress`, `system/ui_invalidate` đều đếm và bỏ qua được |

### 3.2 Câu 2: cờ

Chi tiết ở mục 6. Hai cờ không có trong `--help` nhưng chạy: `--max-turns` (kết quả `error_max_turns`, mục 5) và `--permission-prompt-tool`. Mọi cờ khác ở 11.1 có trong `--help`.

### 3.3 Câu 3: bỏ qua settings và `.mcp.json` của project

Repo thử `repo3` có `.claude/settings.json` (hook `SessionStart` và `UserPromptSubmit` chạm file marker), `.claude/agents/projagent.md`, `.mcp.json` (server stdio chạm file log). Fixture/kết quả `results/q3-*`:

| Lệnh (thêm vào `-p ... --model haiku`) | Hook project | `projagent` | `.mcp.json` |
|---|---|---|---|
| `--setting-sources project` (không `--strict-mcp-config`) | chạy | có | `projstub` `status:"connected"`, `source:"project"`, tiến trình đã khởi động, không hỏi |
| `--setting-sources user` | không chạy | không | không nạp (chỉ server của user và connector) |
| `--safe-mode` | không chạy | không | không |
| `--restricted` | không chạy | không | không |
| `--setting-sources project --strict-mcp-config` | chạy | có | không nạp |

Kết luận: dùng `--setting-sources user` (hoặc `--safe-mode`) kèm `--strict-mcp-config` để bỏ hook, agents và `.mcp.json` của repo. Cẩn thận: **ở chế độ `-p`, `.mcp.json` của project tự chạy mà không hỏi** khi nguồn `project` bật (cho SEC-17). `CLAUDE.md` của repo: không quan sát được (giới hạn 1); cả `CLAUDE.md` lẫn `CLAUDE.local.md` đều có trong danh sách dò (mục 3.9).

### 3.4 Câu 4: `--bare`

`results/q4-q10-bare-stub-401`, `q10-bare-stub-projectsource`, `q4-bare-explicit-task-tool`: `--bare` với key giả, stub 401. `--agents` định nghĩa `helper`: `init.agents` có `helper`, nhưng `init.tools` là `["Bash","Edit","Read"]` và request tới stub có `tools: ["Bash","Edit","Read"]`. `--tools default` (`results/q4-bare-tools-default`): vẫn `["Bash","Edit","Read"]`. `--tools Read,Task,Agent`: `init.tools` và request chỉ `["Read"]`. **`--bare` không cung cấp tool delegate, nên không có subagent.** Hệ quả theo mục 10 §4: AC-08 chỉ chứng minh được với `cli-login` trên node cá nhân (ĐX-10). Chưa thấy phản hồi của mô hình (không có key thật); kết luận dựa vào danh sách tool gửi đi. "Project context": `--help` nói `--bare` bỏ `CLAUDE.md auto-discovery`; chưa quan sát (giới hạn 1).

### 3.5 Câu 5: usage theo subagent

Số thật từ `results/subagent.*` (parent và con đều haiku, con chạy trước mặt, gọi API hai lần). Của parent: `result.usage` `{input_tokens 4, cache_creation_input_tokens 4621, cache_read_input_tokens 4144}` khớp đúng cộng `message.usage` của các message parent (input 2+2, cache tạo 4144+477). Của con: hai request API, cache tạo 2289 rồi 105 (cache đọc 2289); `tool_use_result.usage` `{input_tokens 2, output_tokens 254, cache_creation_input_tokens 105, cache_read_input_tokens 2289}` với `totalTokens 2650` là tổng của đúng request cuối (2+254+105+2289), không phải của cả con; `system/task_progress.usage.total_tokens` 2292 là trạng thái sau request đầu; `task_notification.usage.total_tokens` 2650 bằng `totalTokens`. `result.modelUsage["claude-haiku-5-5"]` cộng parent và con (`cacheCreationInputTokens` 7015 = 4621 + 2289 + 105; `cacheReadInputTokens` 6433 = 4144 + 2289), nên `modelUsage − usage` bằng tổng của mọi subagent. Lặp lại ở `results/subagent-forward-fg.*` (con: 129 và cache đọc 2298 cho `totalTokens` 2667; `modelUsage.cacheCreationInputTokens` 4094 = 1667 + 2298 + 129). `output_tokens` trong message đang stream là số một phần (16 trong message `assistant` của con, 254 trong `tool_use_result.usage` của `subagent`); `modelUsage.outputTokens` (546 ở `subagent-forward-fg`) không khớp phép cộng đơn giản (199 của `result.usage` với 238 của `tool_use_result.usage`): chưa đối chiếu hết. Khi con chạy nền `tool_use_result` không có `usage`; chỉ còn `task_notification.usage.total_tokens`.

### 3.6 Câu 6: subagent gọi tiếp subagent

`results/nested-subagent*`:
- Con `outer` có `tools:["Agent","Read"]` hoặc không khai `tools`: gọi được con `inner`. `task_started` của `inner` có `spawn_depth: 2`; `result.subagent_stats`: `{"spawned":2,"max_depth":2,"spawned_by_subagents":1,"refused":{"depth_limit":0,...}}`. Lời gọi `Agent` của `outer` có `parent_tool_use_id` = id lời gọi của parent.
- Con `outer` khai `tools:["Read"]`: con trả `NO AGENT TOOL` và `spawned_by_subagents: 0`. Đây là **lời tự báo của mô hình** (prompt dặn nói đúng câu đó nếu không có tool), không phải danh sách tool của con; luồng không cho thấy tool set của con. Bằng chứng yếu hơn hai dòng trên.
Hệ quả: mặc định CLI cho phép lồng; một cấp của 03 §7 cần adapter luôn khai `tools` của subagent không có `Agent` (hiệu lực chưa chứng minh bằng danh sách tool), thêm tripwire (`task_started.spawn_depth >= 2` hoặc `tool_use` tên `Agent` có `parent_tool_use_id` khác `null`). `subagent_stats.refused.depth_limit` cho thấy có trần độ sâu; trần bao nhiêu: chưa thử.

### 3.7 Câu 7: lời gọi MCP giữ mở 15 phút

Stub MCP `spikes/sp-02-claude-cli/mcpstub.py` (stdlib, JSON-RPC theo dòng). Lệnh (rút gọn): `claude -p ... --tools Bash --mcp-config <stub, hold 930 s> --permission-prompt-tool mcp__stub__approve` với prompt buộc chạy `echo approved > out2.txt`.
- Tool permission-prompt (`results/q7-permission-prompt-hold-930s`, fixture `approval-held-15min`): stub nhận `{"tool_name":"Bash","input":{"command":"echo approved > out2.txt","description":"..."},"tool_use_id":"toolu_..."}` ở t=1.29 s, trả `allow` ở t=931.3 s. Luồng: `assistant` (tool_use Bash) lúc 1.46 s, `rate_limit_event`, **im lặng đến 932 s**, rồi `user` (tool_result `is_error:false`, `tool_result_meta.permission_decision {"decision":"accept","source":"user_temporary"}`), `assistant`, `result` success. Exit 0, 933.98 s.
- MCP thường (`results/q7-mcp-tool-hold-930s`, fixture `mcp-tool-held-15min-heartbeat`): tool `slow` giữ 930 s, thành công. Luồng có `{"type":"tool_progress","tool_use_id":"toolu_<1>-heartbeat-0","tool_name":"mcp__stub__slow","parent_tool_use_id":"toolu_<1>","elapsed_time_seconds":30,"heartbeat":true}` mỗi 30 s (30 event).
- Giữ ngắn 10 s để kiểm ống dẫn: `waiting-for-approval` (allow) và `approval-denied` (deny; kết quả `permission_denials` có lời gọi, model báo bị từ chối, `touch denied.txt` không tạo file).
Chưa thử: giữ lâu hơn 930 s; ảnh hưởng của biến `MCP_TOOL_TIMEOUT` (tên có trong binary, mô tả "Hard wall-clock limit per call"; giá trị mặc định chưa đọc). Cả hai lần không đặt biến đó và không bị cắt.

### 3.8 Câu 8: SIGINT

Các lần chạy `results/cancel-*`, cwd repo thử, tool dài là `python3 -c 'import time; time.sleep(7733)'` (Bash foreground của mô hình chặn `sleep` dài), SIGINT gửi 4 s sau khi thấy `tool_use` Bash:

| Lần chạy | Tín hiệu | Kết quả |
|---|---|---|
| trong lúc tool (fixture `cancel-sigint`) | SIGINT cho pid | `result` `subtype:"error_during_execution"`, `is_error:true`, `stop_reason:"tool_use"`, `terminal_reason:"aborted_tools"`, `result:null`; exit **0**; `result` đến 22 ms sau tín hiệu; tiến trình con `python3` không còn (pgrep) |
| trong lúc tool | SIGINT cho nhóm tiến trình | như trên |
| trong lúc sinh chữ (`--include-partial-messages`) | SIGINT cho pid | `error_during_execution`, `terminal_reason:"aborted_streaming"`, `stop_reason:null`, exit 0, `result` sau 15 ms |
| trong lúc chờ duyệt (fixture `cancel-while-waiting-approval`) | SIGINT cho pid | như trong lúc tool; `permission_denials` của `result` liệt kê lời gọi đang chờ; tiến trình stub MCP không còn; stub không ghi `notifications/cancelled` |
| trong lúc tool | SIGTERM cho pid | exit **143**, không có `result`; tiến trình con không còn |

Trước `result`, hai message `user`: `tool_result` ("The user doesn't want to proceed...") với `tool_result_meta[].non_execution_kind:"user-rejected"` và `call_ended:"stopped_during_run"` (hoặc `"stopped_before_run"` khi đang chờ duyệt), rồi `{"type":"text","text":"[Request interrupted by user for tool use]"}`. Adapter nhận Cancelled khi đã gửi SIGINT và `result.terminal_reason` thuộc `aborted_*`; cũng nhận Cancelled khi thoát không có `result` sau SIGINT (dòng trượt của mục 10 §4), vì SIGTERM cho đúng dạng đó. Hai điểm lệch với giả định của 03 §8: exit **0** khi bị huỷ (không phải mã lỗi), và `result.subtype` của huỷ là `error_during_execution`.

### 3.9 Câu 9: file cấu hình repo

- **Hook, `settings.json`, `.claude/agents` ở thư mục cha không nạp, khi cwd là gốc repo git.** Repo `attempt/repo` có cha `attempt/` mang `.claude/settings.json` (hook), `.claude/agents/parentagent.md`, `CLAUDE.md`: chạy cwd `attempt/repo`: không có marker hook, `init.agents` không có `parentagent`. Log `--debug-file` (`results/q9-cwd-attempt-repo.stderr.txt`) chỉ dò `$WORK/attempt/repo/.claude/settings.json` và `settings.local.json`. Chạy với cwd là bản sao không còn file cấu hình: bình thường (mọi lần chạy). Chưa thử: cwd là thư mục con của repo; `.claude/` ở thư mục con; `.mcp.json` ở thư mục cha.
- **`CLAUDE.md`:** log `fs.ancestors` dò, ở **mỗi thư mục tổ tiên đến gốc `/`** (8 thư mục ở đây), các tên `CLAUDE.md`, `.claude/CLAUDE.md`, `CLAUDE.local.md`, và cả **`AGENTS.md`, `.claude/AGENTS.md`**. Mọi ứng viên bị từ chối bởi luật scratchpad (giới hạn 1), nên việc nạp thật chưa thấy. Hệ quả cho 03 §11.6: `AGENTS.md` (và `.claude/AGENTS.md`) **chưa có** trong danh sách `claude-code`; CLI dò chúng, nên cần thêm (mới chỉ thấy dò, chưa thấy nạp; `.claude/CLAUDE.md` đã nằm trong `.claude/` của danh sách). Thư mục attempt (cha của `repo/`) không được chứa `CLAUDE.md`, `CLAUDE.local.md`, `AGENTS.md`, vì CLI dò lên đó. Thư mục anh em `repo-agent-config/` không nằm trên đường tổ tiên nên không bị dò.
- **Chưa trả lời:** `CLAUDE.md` ở thư mục con nạp khi nào; CLI có nạp `CLAUDE.md` của `../repo-agent-config/` khi agent đọc file ở đó. Cần chạy ngoài đường dẫn scratchpad (mục 4).

### 3.10 Câu 10: `ANTHROPIC_BASE_URL`

`results/q10-bare-stub-projectsource`: `--bare --setting-sources project`, `ANTHROPIC_API_KEY=wb-placeholder-not-a-key`, `ANTHROPIC_BASE_URL=http://127.0.0.1:<port>` (stub 401). Stub nhận (header chỉ tên): `HEAD /api/hello`, rồi `POST /v1/messages?beta=true` (header gồm `x-api-key`, `anthropic-version`, `anthropic-beta`, `x-claude-code-session-id`; body có `model` và `tools`). CLI báo `Invalid API key · Fix external API key` (401), exit 1.

Lưu ý quan trọng: ở `--bare` **không kèm** `--setting-sources project`, stub nhận 0 request. Log `settingsEnv keys`: có khoá `ANTHROPIC_BASE_URL`: `~/.claude/settings.json` của chủ máy có `env.ANTHROPIC_BASE_URL`, và giá trị đó thắng biến môi trường tiến trình, kể cả khi `--bare`. Request đi nơi khác (trả 401 thật, có `request_id`). Danh sách đường ở trên dừng ở lần 401 đầu tiên; đường sau đó (ví dụ khi thành công, `count_tokens`) chưa thấy. Kết luận: relay credential của ADR-0016 cần `--setting-sources project` (hoặc `HOME` trống) để biến môi trường có hiệu lực; `--bare` một mình không đủ.

Chưa kiểm: không `--bare` với `ANTHROPIC_BASE_URL` trỏ vào stub, vì đăng nhập gói sẽ gửi token thật tới stub. Gián tiếp: mọi lần chạy không `--bare` ở spike này đi qua `ANTHROPIC_BASE_URL` của chủ máy (proxy loopback của chủ máy) và chạy được. Các lời gọi **không phải inference không đi theo base URL**: `GET https://api.anthropic.com/v1/mcp_servers?limit=1000&include_additional_installs=true` (danh sách connector), `POST https://api.anthropic.com/api/event_logging/v2/batch`, bootstrap, đều ghi tên host cố định `api.anthropic.com` trong log, và proxy thấy `CONNECT api.anthropic.com:443` dù inference đi qua base URL loopback (mục 3.12). Với `--bare`, các lời gọi đó có phát hay không: chưa biết (chúng đi tới `api.anthropic.com`, stub không thấy).

### 3.11 Câu 11: biến tắt tự cập nhật; credential Linux

- `DISABLE_AUTOUPDATER` có trong binary (tìm chuỗi); với biến đặt, log ghi `Plugin autoupdate: skipped (auto-updater disabled)`. Không chạy đối chứng (không đặt biến): sẽ có nguy cơ tự cập nhật bản CLI của chủ máy ngoài `~/.claude`. Cần một bản cài thử riêng.
- Credential trên Linux: **chưa trả lời** (chạy trên macOS).
- macOS: không có file nào mang tên có `cred`, `auth`, `token`, `login` hay `keychain` trong `~/.claude` (`ls -A`, chỉ tên, không đọc). Đổi `HOME` (`results/q13-fresh-home`) hoặc đặt `CLAUDE_CONFIG_DIR` về thư mục trống (`results/q13-empty-config-dir`, fixture `not-logged-in`): cả hai mất đăng nhập, `Not logged in · Please run /login`. Nơi lưu thật (Keychain) không kiểm tra, theo luật không đọc credential. (Cập nhật 2026-12-15: SP-01 §10.6 xác nhận gián tiếp credential `cli-login` trên macOS nằm trong login Keychain; PM chấp nhận kết cục 3, macOS không có `cli-login`, 08 §7.)

### 3.12 Câu 12: biến tắt traffic không thiết yếu

Proxy CONNECT cục bộ trên loopback (`run.py --proxy`, `NO_PROXY=127.0.0.1,localhost` để inference qua proxy loopback của chủ máy không bị chặn), `HTTPS_PROXY` trỏ vào đó. Cả hai lần chạy thành công (`results/q12-*`):

| Cấu hình | Host đã `CONNECT` |
|---|---|
| mặc định | `api.anthropic.com:443`, `http-intake.logs.us5.datadoghq.com:443` |
| `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` | `api.anthropic.com:443` |

Biến có trong binary; log `[Bootstrap] Skipped: Nonessential traffic disabled`. Phần còn lại ở `api.anthropic.com` là danh sách connector `/v1/mcp_servers` (vẫn gọi cả khi `--strict-mcp-config`; log của lần chạy mặc định có `event_logging`, log của lần có biến không có). Inference (qua proxy loopback của chủ máy) không nằm trong bảng; host inference trực tiếp: chưa quan sát (không có lần chạy đăng nhập thật nào đi thẳng, vì đường provider của chủ máy được giữ nguyên). Mục 08 §8: allowlist chắc chắn cần `api.anthropic.com` (danh sách connector, nhật ký sự kiện); chưa chứng minh nó là host inference; `http-intake.logs.us5.datadoghq.com` chặn được bằng biến.

### 3.13 Câu 13: đọc và ghi dưới thư mục cấu hình

- **Ghi, gắn được với lần chạy.** Đối chứng không hoạt động: 12 s không gọi `claude` thì mtime của `~/.claude` và `~/.claude.json` đổi 0 mục. Lần chạy sạch (`results/snap-clean-run`, `--tools ""`, `--session-id` ghim): đổi 3 mục, `plugins/store`, một file `plugins/store/*.json`, `sessions` (thư mục). Lần chạy có Bash (`results/cancel-sigint-pid-during-tool`, `--session-id` ghim): thêm `session-env/<id ghim>` (mới) và `shell-snapshots`, nhưng lần chạy đó chạy cùng lúc hai tiến trình `claude` khác của chính spike (Q7), nên chỉ `session-env/<id ghim>` chắc chắn thuộc về nó. `~/.claude.json`: log `--debug-file` của `results/q9-debug-baseline` ghi `Writing to temp file: $HOME/.claude.json.tmp.<pid>.<hex>`, `Renaming ... to $HOME/.claude.json`, `File ... written atomically`; nhưng diff mtime không thấy nó ở lần chạy sạch, nên **CLI ghi file này ở một số lần chạy, không chắc mọi lần**. Với `--permission-mode plan`: `~/.claude/plans/<tên>.md` (một file plan; mục 4). Với `--no-session-persistence`: không thấy `projects/` hay `history.jsonl` đổi; chưa chạy bản có lưu phiên.
- **Đọc suy ra từ log** (không phải theo dõi mở file): `~/.claude/settings.json` (hook và `env` của chủ máy), `~/.claude/plugins/installed_plugins.json`, `~/.claude/skills`, `~/.claude/agents`, `~/.claude.json`, `/Library/Application Support/ClaudeCode/managed-settings.json` (không tồn tại). Đọc lịch sử, project, memory: không thấy trong log, cũng không loại trừ được.
- **`CLAUDE_CONFIG_DIR` trống** (`results/q13-empty-config-dir`): không đăng nhập. Sau lần chạy thư mục đó có `.claude.json`, `backups/`, `plugins/`, `sessions/` (CLI tự tạo). Phép thử "chỉ file credential ghi được, mọi thứ khác chỉ đọc hoặc không thấy" và "`CLAUDE_CONFIG_DIR` riêng chỉ chứa file credential": **chưa trả lời** (macOS không có file credential để mount; Linux chưa chạy; không được chép credential).

## 4. Chưa làm, cần PM hoặc môi trường khác

1. **Câu 9, phần `CLAUDE.md` (và câu 3, 4):** cần một repo thử ngoài đường dẫn có hình scratchpad (ví dụ `/private/tmp/sp02-outside/`). Cần PM nới luật "cwd chỉ trong thư mục tạm của phiên" cho đúng một thư mục này.
2. **Câu 11 (Linux), câu 13 (phép thử mount chỉ file credential):** cần máy hoặc VM Linux với CLI đã đăng nhập bằng tài khoản thử; cũng là phần quyết định của SP-01 chưa làm (chạy `claude` trong sandbox thật). **Không chạy `claude` trong `sandbox-exec`; SP-01 không bị chạm.**
3. **Câu 10, nửa không `--bare`:** cần tài khoản thử hoặc API key thử (đăng nhập gói sẽ gửi token tới stub). **Câu 4, đáp của mô hình dưới `--bare`:** cần API key thử.
4. **Câu 11, đối chứng `DISABLE_AUTOUPDATER`:** cần một bản cài CLI thử riêng.
5. **Dấu vết còn lại ngoài `~/.claude` do chính CLI ghi** (không sửa tay theo luật 2): `~/.claude/plans/create-a-file-named-woolly-sky.md` (366 byte, do `--permission-mode plan`), `~/.claude/session-env/<id>` và `~/.claude.json` (mọi lần chạy). PM quyết có dọn không.
6. **Giữ >930 s, `MCP_TOOL_TIMEOUT`, trần `spawn_depth`, luật `permissions.ask` rộng (`"Bash"`) cho cổng duyệt, thư mục con làm cwd, lưu phiên có `projects/`:** chưa thử.
7. **Việc PM phải quyết do kết quả câu 4:** `--bare` bỏ tool delegate, nên hệ quả ĐX-10 (PM duyệt 2026-12-14) xảy ra: AC-08 chỉ chứng minh được với `cli-login` trên node cá nhân, không với `api-key` trên node dùng chung.
8. **Sửa văn bản đề xuất (chưa làm, thuộc chủ mục):** 03 §11.6 thêm `AGENTS.md`, `.claude/CLAUDE.md`; 03 §7 sửa câu "`ResourceUsage` của parent gồm cả subagent" theo mục 2 (R4); 03 §8 ghi exit 0 khi huỷ; `AGENT_DELEGATED` thêm `delegationRef`, `subagentName` (R2, PM quyết); mục 11.1 bỏ "Chưa xác minh" của `--max-turns` và `--permission-prompt-tool`; bộ dịch xử lý hai event `result` khi con chạy nền.

## 5. Tín hiệu thất bại, huỷ, giới hạn

Mọi mã thoát và nội dung lấy từ `results/*.meta.json` và `fixtures/`. `stderr` rỗng ở mọi lần chạy ngoại trừ hai dòng ghi dưới đây.

| Tình huống | Exit | Luồng `result` | stderr |
|---|---|---|---|
| thành công | 0 | `subtype:"success"`, `is_error:false`, `terminal_reason:"completed"` | rỗng |
| key không hợp lệ (fixture `auth-failure-invalid-key`) | 1 | `subtype:"success"` (!), `is_error:true`, `api_error_status:401`, `terminal_reason:"api_error"`, `result:"Invalid API key · Fix external API key"`; message assistant giả `model:"<synthetic>"`, `error:"authentication_failed"` | rỗng |
| chưa đăng nhập (fixture `not-logged-in`) | 1 | như trên, `api_error_status:null`, `result:"Not logged in · Please run /login"`, `error:"authentication_failed"` | rỗng |
| 429 (fixture `rate-limit-429`, từ stub) | 1 | `is_error:true`, `api_error_status:429`, `error:"rate_limit"`, `result:"API Error: Request rejected (429) · stub"` | rỗng |
| model không tồn tại | 1 | `api_error_status:404`, `error:"model_not_found"`, `result:"There's an issue with the selected model (...)"` | `[claude-code:unrecognized_model] {"model":"...","query_source":"sdk"}` |
| hết lượt `--max-turns` (fixture `limit-max-turns`) | 1 | `subtype:"error_max_turns"`, `is_error:true`, `terminal_reason:"max_turns"`, `result` vắng hoặc null | rỗng |
| hết ngân sách `--max-budget-usd` (fixture `limit-max-budget`) | 1 | `subtype:"error_max_budget_usd"`, `terminal_reason:"budget_exhausted"` | rỗng |
| tool bị chặn (fixture `forbidden-tool`; `--permission-prompts none`) | 0 | `success`; `permission_denials[{tool_name,tool_use_id,tool_input}]`; trước đó `system/permission_denied {tool_name,tool_use_id,decision_reason_type,decision_reason}` và `tool_result` `is_error:true` | rỗng |
| tool bị từ chối qua `--permission-prompt-tool` (`approval-denied`) | 0 | `success`; `permission_denials[...]` | rỗng |
| huỷ bằng SIGINT | 0 | `error_during_execution`, `terminal_reason` `aborted_tools` hoặc `aborted_streaming` | rỗng |
| SIGTERM | 143 | không có `result` | rỗng |
| cờ không tồn tại | 1 | không có luồng | `error: unknown option '--...'` (stdout rỗng) |
| `--disallowedTools Bash` | 0 | tool không có trong `init.tools` (không có lời gọi nào để từ chối) | rỗng |
| `--json-schema` đạt | 0 | `result` là chuỗi JSON; thêm `structured_output` (object); `num_turns` 4 trong lần thử | rỗng |

Điểm cần nhớ cho bảng dịch lỗi: `subtype` **không** đáng tin để nhận lỗi, vì lỗi xác thực, 429 và model sai đều là `subtype:"success"` với `is_error:true`; phân loại theo `api_error_status`, `terminal_reason` và message assistant giả (`error`). `CredentialUnavailable` = `error:"authentication_failed"`. Giới hạn dùng của gói: `rate_limit_event.rate_limit_info {status:"allowed"|"allowed_warning", rateLimitType:"five_hour", utilization, resetsAt, overageStatus, unifiedWindows{five_hour,seven_day}}` đến trong luồng; lúc đầu phiên chạy `status:"allowed_warning"` ở `utilization:0.94`; cửa sổ 5 giờ sau đó đặt lại (0.01). Không chạm giới hạn thật, nên chưa thấy luồng khi bị chặn bởi giới hạn gói.

## 6. Cờ của phiên bản 2.1.346

Từ `claude --help` (file đầy đủ không lưu; trích cờ liên quan đến adapter) và đã kiểm tác dụng ở đâu có ghi "kiểm":

| Cờ | Có trong `--help` | Kiểm tác dụng |
|---|---|---|
| `-p`, `--output-format stream-json`, `--verbose` | có | kiểm |
| `--input-format stream-json`, `--replay-user-messages` | có | không kiểm |
| `--include-partial-messages` | có | kiểm (`stream_event`) |
| `--forward-subagent-text` | có | kiểm (mục 3.1) |
| `--include-hook-events` | có | không kiểm (event `system/hook_*` đã thấy mà không cần cờ khi hook của user chạy) |
| `--model`, `--fallback-model`, `--effort` | có | `--model` kiểm; hai cờ kia không |
| `--max-turns` | **không** | kiểm: chạy, ra `error_max_turns` |
| `--max-budget-usd` | có | kiểm |
| `--allowedTools`, `--disallowedTools`, `--tools` | có | kiểm |
| `--permission-mode` (`acceptEdits`, `auto`, `bypassPermissions`, `manual`, `dontAsk`, `plan`) | có | `plan` kiểm (mục 4, ghi file plan) |
| `--permission-prompts host\|none` | có | kiểm cả `none` |
| `--permission-prompt-tool` | **không** (chỉ xuất hiện trong mô tả của `--permission-prompts`) | kiểm: chạy |
| `--mcp-config`, `--strict-mcp-config` | có | kiểm |
| `--setting-sources user,project,local`, `--settings` | có | kiểm cả hai |
| `--agents` (JSON hoặc đường dẫn file) | có | kiểm |
| `--json-schema` | có | kiểm |
| `--system-prompt`, `--append-system-prompt`(`-file`) | có | `--system-prompt` kiểm |
| `--no-session-persistence`, `--session-id` | có | kiểm |
| `--bare`, `--safe-mode`, `--restricted` | có | kiểm (mục 3.3, 3.4) |
| `--add-dir`, `--debug`, `--debug-file` | có | `--debug-file` kiểm |
| `--bg`, `--cloud`, `--remote-control`, `--worktree`, `--dangerously-skip-permissions` | có | không dùng |

## 7. Cách chạy lại, số liệu, file

- Chạy lại: `SP02_WORK=<thư mục thử> python3 spikes/sp-02-claude-cli/run.py <tên> [--cwd ..] [--prompt ..] [--stub 401] [--proxy] [--sig-on ..] -- <đối số claude>`. `SP02_WORK` là thư mục chứa repo thử, `count.txt` (bộ đếm, `MAX_RUNS` ở đầu `run.py`) và `tmp/`. Repo thử và stub MCP cấu hình (`mcp-*.json`) không đưa vào repo; `mcpstub.py` nhận cấu hình qua biến `MCPSTUB_LOG`, `MCPSTUB_HOLD`, `MCPSTUB_DECISION`.
- Số lần gọi `claude`: **58** (một lần lỗi tham số, hai lần lỗi proxy 405 và các lần stub/chưa đăng nhập không tốn token; hai lần giữ 930 s chạy song song; bốn lần cuối: hai cho R3, một đối chứng `--snap`, một cho câu 4). Token ghi nhận ở 47 `result` còn lưu (một số lần chạy bị ghi đè khi lặp lại cùng tên): input 110, output khoảng 4 350, cache ghi khoảng 186 000, cache đọc khoảng 115 000; ước chi phí theo giá liệt kê khoảng $0.14; thêm khoảng 60 000 token cache của các lần chạy bị ghi đè. Tổng ước tính dưới 400 000 token kể cả cache, gần như toàn bộ là haiku.
- File: `spikes/sp-02-claude-cli/run.py`, `redact.py` (tự kiểm: `python3 redact.py`), `mcpstub.py`, `results/` (mỗi lần chạy: `<tên>.jsonl` đã redact, `<tên>.meta.json` gồm lệnh, mã thoát, thời gian, đếm event, dòng thời gian `[ms, type, subtype, tên tool]`, phản hồi của stub, host của proxy, thay đổi `~/.claude`; `<tên>.stderr.txt`), `fixtures/2.1.346/` (17 bản ghi: `success`, `subagent`, `subagent-forward-text`, `nested-subagent`, `forbidden-tool`, `waiting-for-approval`, `approval-denied`, `approval-held-15min`, `mcp-tool-held-15min-heartbeat`, `cancel-sigint`, `cancel-while-waiting-approval`, `auth-failure-invalid-key`, `not-logged-in`, `rate-limit-429`, `limit-max-turns`, `limit-max-budget`, `json-schema`).
