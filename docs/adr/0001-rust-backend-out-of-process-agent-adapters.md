# 0001: Toàn bộ backend viết bằng Rust; agent framework không phải Rust chạy ngoài tiến trình qua adapter giao thức

Status: accepted (phần 1, Rust toàn bộ backend: PM quyết định AD-011, 2026-12-14); accepted (PM, 2026-12-14, theo câu trả lời mặc định Q-24, khác biệt D-04 và D-05) cho phần 2 và 3; accepted (PM, 2026-12-15, ĐX-67) cho phần 4 và 5, giữ điều kiện spike: các sự kiện về CLI mà phần 4 dựa vào chờ SP-02 (ĐX-49), hợp đồng adapter v1 chỉ đóng băng ở G2 sau spike `acp` SP-05 của phần 5 (ĐX-52). Phần 4 bị thu hẹp ở `docs/p0/03-agent-runtime-adapter-spec.md` §11.4 (healthCheck đọc phiên bản, `capabilities` kiểm đầu mỗi execute; ĐX-25 trong `docs/p0/00-gaps.md`)
Ticket: P0 Architecture Deep Dive

## Context
- PM chốt AD-011: backend dùng Rust, phạm vi toàn bộ backend (control plane, daemon, worker, mọi phần server). Web UI và vỏ desktop không thuộc backend. Cách xử lý adapter framework để kiến trúc sư đề xuất (goal §13).
- PG-07 và AD-005 đòi nhiều framework agent; đa số là Python hoặc TypeScript, hoặc là CLI của nhà cung cấp (Claude Code, Codex).
- Anti-pattern: không trừu tượng hoá mọi framework trước khi có cái thật; cần một adapter đầu và một adapter thứ hai để kiểm chứng.
- Research §4: `claude -p --output-format stream-json` ra NDJSON; ACP là JSON-RPC qua stdio, có crate Rust `agent-client-protocol` và SDK Python/TypeScript; ACP v2 còn Preview. Các khuyến nghị adapter trong research là ý kiến.

## Decision
1. Control plane, daemon, worker là ba binary Rust trong một Cargo workspace (bố cục crate ở `docs/p0/00-overview.md`).
2. Không nhúng runtime ngôn ngữ khác vào tiến trình Rust. Mỗi agent chạy thành tiến trình con do worker spawn bên trong sandbox (ADR-0003), nói chuyện qua stdio.
3. `AgentFrameworkAdapter` giữ hình dạng của văn bản gốc (`docs/p0/source-details.md` §2: `frameworkId`, `validate`, `execute(input, context)`, `cancel`, `healthCheck`) dưới dạng trait Rust trong worker. Mỗi triển khai là một client của một giao thức, không phải mã của framework (khác biệt D-04 trong `docs/p0/00-gaps.md`). Trạng thái riêng của framework dừng ở adapter; ra ngoài chỉ có vòng đời platform và `PlatformEvent`. `AgentFrameworkId` thêm `claude-code` và `codex` vào danh sách của source; `native` giữ chỗ, không làm trong P0; `acp` là tên triển khai, không phải `frameworkId` (D-05).
4. Adapter đầu (đạt AC-07): `claude-code`. Spawn binary `claude` nguyên bản ở chế độ `-p --output-format stream-json --verbose`, ánh xạ NDJSON sang event; cancel = SIGINT, quá hạn thì kill; healthCheck đọc phiên bản và mảng `capabilities` của `system/init`. Chế độ credential theo ADR-0007.
5. Adapter thứ hai (kiểm chứng abstraction, spike trước khi đóng băng hợp đồng adapter v1): `acp`. Client ACP ghim giao thức v1, không dùng v2 Preview. Đích thử: `codex-acp` và một agent Python hoặc TypeScript nhỏ viết bằng SDK ACP. Framework Python/TypeScript (LangGraph, CrewAI, ...) về sau vào platform bằng một ACP server mỏng, đặt ở thư mục `adapters/` ngoài các crate backend. Runtime Python/Node trên node là capability do daemon báo.

Mã TypeScript của Test Bench không được port sang backend; chỉ lấy ý tưởng. Mã TypeScript phía frontend theo ADR-0006.

## Consequences
- Dễ hơn: backend là các binary nhẹ, đúng mong muốn "cho nhẹ"; framework thay được mà core không đổi (AP-04); crash của agent không kéo worker theo.
- Khó hơn: mỗi agent tốn một tiến trình; định dạng NDJSON của CLI nhà cung cấp có thể đổi. Biện pháp: ghim phiên bản CLI tối thiểu, kiểm `capabilities` lúc khởi động, contract test chạy trên bản ghi NDJSON đã lưu.
- Bảo mật: tiến trình agent là mã không tin cậy về hành vi. Không có `--bare`, `claude -p` chạy hook và `.mcp.json` của repo mà không hỏi: chuỗi rủi ro và biện pháp ở ADR-0003.
- Local: máy dev phải cài và đăng nhập CLI của nhà cung cấp; `codex-acp` cần Node. Hosted (self-hosted): image của node phải chứa CLI và runtime tương ứng.
- Rollback: phần 2 đến 5 đảo được theo từng adapter (bỏ adapter `acp` không đụng core). Phần 1 (Rust) tốn kém để đảo; đó là quyết định của PM, không phải lựa chọn của ADR này.

## Alternatives
- Nhúng Python vào worker (PyO3): gắn worker vào một phiên bản Python, lỗi của framework làm sập worker, phá ranh giới cô lập.
- Sidecar TypeScript/Python thường trực trên mỗi node chứa các framework: thêm tiến trình sống lâu giữ state, trái AP-02 (worker ephemeral) và anti-pattern "daemon chạy thẳng AI task".
- Tự viết vòng lặp agent bằng Rust gọi thẳng API mô hình: không dùng được đăng nhập CLI của BYOM local (ADR-0007), không đạt PG-07.
- Adapter thứ hai là `codex exec --json`: cùng hình dạng với adapter đầu (CLI một lượt, JSONL), kiểm chứng abstraction yếu hơn ACP (JSON-RPC hai chiều).
