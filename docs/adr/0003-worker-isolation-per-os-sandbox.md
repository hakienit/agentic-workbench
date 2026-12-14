# 0003: Cô lập worker lai: sandbox tiến trình theo từng OS làm nền, container cho workload không tin cậy, mạng luôn qua proxy allowlist

Status: accepted với điều kiện spike (PM, 2026-12-14, theo câu trả lời mặc định Q-10) cho điểm 3: hồ sơ theo OS, Windows chỉ `container`; hồ sơ `process` trên macOS chỉ có hiệu lực khi spike Seatbelt cho kết cục 1 (S-01, S-03, S-04, S-05, S-08 đạt; điểm 6, `docs/p0/08-security-sandbox.md` §7). Proposed (chờ PM duyệt; chưa có câu trả lời duyệt trong `docs/p0/00-gaps.md`) cho điểm 1, 2, 4 đến 7, AD-009. Điểm 5 được làm rõ ở ADR-0011 (một listener egress proxy mỗi execution; accepted, PM, ĐX-12). Việc node dùng chung chỉ chạy Linux trong P0 đã duyệt riêng (ĐX-07, PM, 2026-12-14). Ghi chú thay thế sau review (2026-12-14), không đổi phần đã duyệt của điểm 3: chữ "rlimit + timeout" ở điểm 3 (Linux, khi không có cgroup) được chi tiết hoá thành watchdog của daemon đo bộ nhớ và số tiến trình, không dùng `RLIMIT_AS` (`docs/p0/08-security-sandbox.md` §6.1; review F-09). Điểm 4: clone repo không tin cậy và node dùng chung bắt buộc runtime rootless theo `docs/p0/08-security-sandbox.md` §9a, §6.4 (review SR-06)
Ticket: P0 Architecture Deep Dive

## Context
- Goal §6: process là mức nền, container cho workload không tin cậy; giới hạn CPU, bộ nhớ, thời gian; workspace riêng; network policy; allowlist tool; không chạy với toàn quyền user; chạy local phải được người dùng xác nhận quyền repo, filesystem, shell. AC-05, AC-11, AC-12; AP-02, AP-06.
- Research §3: Linux có Landlock (ABI v4 thêm TCP), seccomp, `no_new_privs`, network namespace, cgroups v2 (người dùng thường cần subtree được ủy quyền). macOS chỉ có `sandbox-exec` (đã deprecated, Codex và Anthropic `sandbox-runtime` vẫn dùng). Windows Job Object không phải ranh giới filesystem hay mạng. Container qua `bollard` tới Docker hoặc Podman rootless. **Chưa nghiên cứu:** giới hạn tài nguyên trên macOS.
- **Chuỗi rủi ro gốc (ADR-0001, ADR-0007 tham chiếu tới đây):** BYOM local dùng đăng nhập CLI, mà `--bare` không dùng được đăng nhập gói, nên phải chạy `claude -p` không `--bare`. Khi đó CLI chạy hook `.claude/settings.json` và server `.mcp.json` của repo mà không hỏi tin cậy, trái luật "nội dung repo là dữ liệu". Thứ duy nhất chặn được là sandbox bao quanh. Trên macOS sandbox đó là Seatbelt, và **Chưa xác minh:** profile Seatbelt không lồng nhau, nên CLI tự bật sandbox (Codex mặc định, Claude Code khi bật) có thể hỏng bên trong profile của ta.

## Decision
1. Daemon spawn worker bên trong sandbox; tiến trình agent do worker spawn thừa hưởng cùng sandbox. Worker không tự nới quyền.
2. Snapshot execution policy của task ghi `isolation = process | container`. `process` chỉ cho workload tin cậy: repo của chính chủ node, trên node cá nhân của họ, sau khi họ xác nhận quyền. Mọi trường hợp khác (node dùng chung, repo chủ node chưa xác nhận) đòi `container`. Luật gắn với loại node, không với việc control plane chạy local hay hosted. Node không đáp ứng thì không nhận task (fail closed); daemon báo mức cô lập thật làm capability.
3. Hồ sơ `process` theo OS:
   - Linux: Landlock (kiểm ABI lúc chạy, thiếu ABI cần thiết thì hạ capability chứ không chạy yếu hơn trong im lặng), seccomp-bpf, `no_new_privs`, network namespace riêng; cgroup v2 nếu có subtree được ủy quyền, nếu không thì rlimit + timeout. **Chưa nghiên cứu:** crate seccomp và rlimit; mục 08 phải chốt trước khi dùng.
   - macOS: `sandbox-exec` với profile SBPL sinh theo policy: mặc định từ chối, đọc hệ thống và workspace, ghi workspace và thư mục tạm, mạng chỉ tới cổng proxy cục bộ; rlimit + timeout đồng hồ. **Chưa nghiên cứu:** giới hạn tài nguyên trên macOS; giả định giới hạn bộ nhớ yếu hơn Linux.
   - Windows: P0 không có hồ sơ `process` cho agent (Job Object + restricted token không đủ cho AC-12); chỉ `container` (Q-10).
4. Hồ sơ `container`: `bollard` tới Docker hoặc Podman rootless; image theo adapter; chỉ mount workspace; mạng chỉ tới proxy; giới hạn tài nguyên của runtime.
5. Mọi hồ sơ: mạng ra đi qua proxy cục bộ do daemon chạy, allowlist host lấy từ policy; workspace riêng mỗi execution, xoá sau khi upload evidence; secret theo ADR-0007.
6. **Spike đầu tiên của P0, trước mọi việc khác trên macOS:** chạy `claude -p` không `--bare` và `codex exec` trong profile SBPL của ta, với sandbox riêng của CLI bật và tắt; kiểm hook của repo bị chặn ghi ngoài workspace và chặn mạng; kiểm credential `cli-login` đọc được bên trong profile và ghi lại chính xác profile phải mở những gì cho việc đó (file, dịch vụ hệ thống). Nếu lồng nhau hỏng: tắt sandbox riêng của CLI, profile của ta là ranh giới. Nếu CLI từ chối chạy khi tắt: trên macOS chỉ còn `container` với API key. **Chưa xác minh, không có trong research:** đăng nhập CLI trên macOS lưu trong Keychain nên không vào được container Linux.
7. gVisor và Firecracker để sau, chỉ cho Linux hosted.

## Consequences
- Dễ hơn: node cá nhân macOS và Linux chạy agent mà không cần container runtime (control plane local vẫn cần Postgres theo ADR-0004, cài trực tiếp hoặc qua compose); cùng một lớp policy cho hai hồ sơ.
- Khó hơn: ba triển khai sandbox phải test riêng; `sandbox-exec` deprecated có thể biến mất; Docker Desktop cần gói trả phí ở công ty lớn (Podman là đường thay).
- Bảo mật: ranh giới thật trên macOS dựa vào sự kiện chưa xác minh (mục 6); Windows yếu nhất nên bị loại khỏi `process`. security-reviewer phải xem profile SBPL, bộ lọc seccomp, proxy allowlist.
- Node cá nhân: chủ node xác nhận quyền một lần cho mỗi project, lưu kèm phạm vi. Node dùng chung: luôn `container`. Như nhau dù control plane chạy local hay hosted.
- Rollback: hồ sơ là cấu hình theo policy; thêm hay bỏ hồ sơ không đổi dữ liệu. Siết `process` thành chỉ `container` là một dòng cấu hình.

## Alternatives
- Chỉ container: trên macOS và Windows cần VM, nặng; đăng nhập CLI của người dùng không vào được; không hợp mục tiêu "nhẹ".
- Chỉ tiến trình thường (user riêng, rlimit), không sandbox OS: không chặn được filesystem và mạng, trượt AC-12.
- MicroVM (Firecracker, gVisor) làm nền: chỉ Linux, không chạy trên máy dev macOS hay Windows.
