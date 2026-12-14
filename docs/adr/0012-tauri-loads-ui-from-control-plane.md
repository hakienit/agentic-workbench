# 0012: Vỏ Tauri tải web UI từ control plane, không đóng gói bản build

Status: accepted, điều kiện spike: SP-07 (PM, 2026-12-14, ĐX-05). Hai điểm **Chưa xác minh** (IPC cho URL từ xa, cookie session của WKWebView) chờ SP-07; trượt thì chặn IPC bằng cấu hình, không được thì phương án B và báo PM (`docs/p0/10-implementation-plan-acceptance-tests.md` SP-07). Thu hẹp dòng `apps/desktop` của ADR-0006 điểm 1 (partially supersedes 0006). Ghi chú sau review SR-13: cửa sổ Tauri chỉ điều hướng trong origin đã cấu hình, link ngoài mở bằng trình duyệt hệ thống; evidence tải về luôn `attachment` (`docs/p0/08-security-sandbox.md` §11, §13); theo ĐX-62 (PM duyệt 2026-12-14), vỏ Tauri làm sau DoD
Ticket: P0 Architecture Deep Dive

## Context
- PM chốt vỏ desktop là Tauri, là client, không chứa control plane trong P0 (Q-12).
- ADR-0006 điểm 1: `apps/desktop` bọc bản build của `apps/web`. Khi đó origin của webview khác origin của API: mọi lời gọi thành cross-origin, cần CORS và cookie `SameSite=None; Secure` hoặc một đường xác thực bằng token; phiên bản UI có thể lệch phiên bản server.
- Xác thực UI là session cookie same-origin (ADR-0010). Chi tiết: `docs/p0/01-system-context-deployment.md` §6.2.

## Decision
1. Lần đầu chạy, Tauri hỏi URL công khai của control plane; cửa sổ chính mở origin đó. UI và API cùng origin như trên trình duyệt.
2. Tauri chỉ đóng gói một trang "kết nối" nhỏ. Không cấp IPC Tauri nào cho origin từ xa (danh sách capability rỗng). Vỏ không giữ secret.
3. Hai điểm **Chưa xác minh**, phải kiểm trong spike SP-07 (`docs/p0/10-implementation-plan-acceptance-tests.md`) trước khi dựng vỏ: (a) Tauri v2 mặc định không cấp IPC cho URL từ xa khi danh sách capability rỗng; (b) WKWebView trên macOS giữ cookie session same-origin của control plane qua các lần mở ứng dụng.

## Consequences
- Dễ hơn: một đường xác thực; không CORS; UI luôn cùng phiên bản server; Tauri không cần nâng cùng lúc với control plane.
- Khó hơn: vỏ desktop không có UI khi không tới được control plane (không chạy offline); trang lỗi kết nối phải rõ ràng.
- Bảo mật: nội dung từ xa trong webview không có cầu IPC sang hệ điều hành (nếu SP-07 xác nhận (a)); nếu (a) sai, phải chặn IPC tường minh hoặc chuyển phương án B.
- Dữ liệu: không đổi. Rollback: chuyển sang bọc bản build chỉ đổi cấu hình đóng gói, thêm CORS cho origin của Tauri và cấu hình cookie; không mất dữ liệu.
- Local: URL là `http://127.0.0.1:8080`. Hosted: URL HTTPS công khai.

## Alternatives
- Đóng gói bản build `apps/web` trong Tauri (ADR-0006 điểm 1 nguyên bản): cần CORS và cookie cross-origin, có rủi ro WKWebView chặn cookie cross-origin (**Chưa xác minh**), lệch phiên bản.
- Không làm vỏ desktop trong P0, chỉ trình duyệt: hợp lệ cho DoD của P0 (vỏ không thuộc AC nào), nhưng PM đã chọn Tauri; ADR này không loại việc hoãn vỏ nếu lịch chật.
