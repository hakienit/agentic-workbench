# 0024: `wb-server` phục vụ bản build web từ thư mục `WB_WEB_DIR`, nạp vào bộ nhớ lúc khởi động, qua fallback của router, ngoài bảng route C5

Status: accepted (PM, 2026-12-16, câu trả lời "approve WB-004 và approve WB-005": WB-005 T-W10 (a), T-W11 theo mặc định đề xuất; kiến trúc sư chọn cách nạp và cách đặt vào router)
Ticket: WB-005

## Context
- `docs/p0/01` §6.1: `wb-server` phục vụ bản build của `apps/web` trên cùng origin với API. Hiện chưa có route, biến hay fallback nào cho việc đó (WB-005 DEP-1).
- Bảng route C5 (`crates/wb-server/openapi.json`, đóng băng, hash trong `docs/p0/contracts/freeze.json`) và các test đã nghiệm thu: 3B-24 (mount bằng đúng bảng), 3B-26 (route cần session trả 401), 3B-27 (route chưa mount trả 404), 3A-07 (luật `Host` cho mọi route). CI-08: mọi route API có luật quyền.
- Router hiện có (WB-003 2.10, 2.14): `fallback(not_found)` và `method_not_allowed_fallback(not_found)`; các lớp 1 đến 5 (request id, access log, `Host`, `Origin`, giới hạn body) bọc cả fallback; lớp session là `route_layer`, chỉ chạy cho route đã mount.
- WB-003 2.1: `wb-server` không có feature `fs` của tokio, cấm `tower-http`. CI-02: `axum` chỉ ở `crates/wb-server/src/api/`.
- `docs/p0/08` §11: CSP của UI.

## Decision
1. Biến mới `WB_WEB_DIR` (chỉ `serve` dùng): đường dẫn tuyệt đối tới bản build. Không đặt: không có UI, mọi đường dẫn lạ vẫn trả 404 JSON như hôm nay.
2. Lúc khởi động, trước khi mở database và trước khi bind: đọc `index.html` (bắt buộc, file thường) và mọi file thường trong `assets/` (phẳng, một cấp) vào bộ nhớ. Từ chối khởi động (thoát 1, thông báo nêu `WB_WEB_DIR`) khi: thiếu `index.html`, có symlink hoặc thư mục con trong `assets/`, tên file ngoài mẫu cho phép, phần mở rộng ngoài danh sách kiểu (`.map` cũng bị từ chối), hoặc vượt giới hạn kích thước. Sau đó không đọc đĩa nữa.
3. Phục vụ bằng fallback của router (thay `fallback(not_found)` bằng một handler), không thêm `Mount`, không thêm hàng `ROUTES`, không đổi `openapi.json`, `planned-routes.txt` hay `check_mounted`. Luật: chỉ GET và HEAD; `/api` và `/api/...` luôn 404 JSON; `/assets/<tên>` trả file đã nạp hoặc 404 JSON; mọi đường dẫn khác trả `index.html` (route phía client). `method_not_allowed_fallback` giữ `not_found`.
4. Header trên mọi response tĩnh: CSP đúng như `docs/p0/08` §11, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`; `Cache-Control: no-cache` cho `index.html` và asset không có hash, `public, max-age=31536000, immutable` cho asset có hash trong tên. Luật nhận dạng hash (sửa 2026-12-16 theo bản build thật của Vite 8.4.2): hash của Rolldown dài đúng 8 ký tự `[A-Za-z0-9_-]`, nên có thể chứa `-` hoặc `_`. Một tên là có hash khi phần trước dấu `.` đầu tiên dài ít nhất 10 ký tự, 8 ký tự cuối của phần đó thuộc `[A-Za-z0-9_-]`, và ký tự ngay trước 8 ký tự đó là `-` (ví dụ `inter-latin-wght-normal-B-_oQOMI.woff2` có hash `B-_oQOMI`). Bảng ca test ở WB-005-tasks 2.3. Tên không khớp thì nhận `no-cache`: an toàn, chỉ chậm hơn. CSP không đổi sau R-01: thẻ `<style>` mà React Aria chèn được chặn từ phía client (ADR-0023 điểm 8), không nới ở server.
4a. Response API (PM duyệt 2026-12-16, review bảo mật WB-005 M-1): một lớp ngoài cùng của router thêm `Cache-Control: no-store` cho mọi response chưa có header này (JSON 200, 401, 404, 421, mọi method). Response tĩnh đặt giá trị riêng ở điểm 4 nên giữ nguyên. Không đổi route, `openapi.json` hay C5. Đây là header duy nhất mà WB-005 thêm vào response API.
5. Bề mặt tĩnh là `public` theo nghĩa của `docs/p0/08` §2 (không cần session, không có dữ liệu), nằm ngoài CI-08 vì không phải route API; luật `Host` (421) vẫn áp vì lớp 3 bọc fallback. Access log ghi `route` là `<unmatched>` cho request tĩnh (không có `MatchedPath`), không bao giờ ghi đường dẫn thô.

Ghi chú khi build (B-01 và review bảo mật L-1, 2026-12-16; không đổi quyết định): `load` liệt kê thư mục bằng `symlink_metadata`, rồi mở mỗi file đúng một lần, đối chiếu dev, inode của file đã mở với lần liệt kê, đòi số link bằng 1 (hard link bị từ chối), và giới hạn số byte đọc (1 MiB cho `index.html`, tổng 64 MiB, tối đa 2000 file). Chính thư mục gốc `WB_WEB_DIR` được phép là symlink và được đi theo; symlink bên trong thì không. Phần mở rộng so không phân biệt hoa thường (`.JS` được nhận). Trần đã biết: không có `O_NOFOLLOW` (`libc` không phải dependency), nên một FIFO tráo vào giữa lần kiểm và lần mở làm khởi động treo; có comment `ponytail:` trong `web.rs`, ghi ở `docs/p0/08` §16.

## Consequences
- Dễ hơn: C5 và hash đóng băng không đổi; các test 3B-24, 3B-26, 3B-27 không đổi; không có đường dẫn file nào tạo từ request, nên lúc phục vụ không có path traversal hay TOCTOU (lúc nạp còn trần FIFO, xem ghi chú dưới Decision); không thêm phụ thuộc Rust.
- Khó hơn: đổi bản build phải khởi động lại `wb-server` (vòng dev dùng Vite dev server, không phải đường phục vụ thật, WB-005 R-5). Bộ nhớ giữ cả bản build (vài MB; trần cứng ở WB-005-tasks 2.3). Số liệu và log không tách request tĩnh khỏi 404 (cùng nhãn `<unmatched>`, khác `status`).
- Postgres: không có migration, không đổi role.
- Bảo mật: fallback không chạy lớp session; nó chỉ trả byte tĩnh đã nạp. security-reviewer đọc: tiền tố `/api`, việc không đọc đĩa theo request, header, và việc từ chối khởi động. Kiến trúc sư ghi `WB_WEB_DIR` vào `docs/p0/01` §9.1 và header vào `docs/p0/08` §11 (WB-005-tasks, A-1).
- Local (native): đặt `WB_WEB_DIR=<repo>/apps/web/dist`. Compose và image (WB-004): image M1 không có UI; khi thêm thì chép `dist` vào image và đặt biến; không cần build lại binary cho một thay đổi UI. Hosted: như compose.
- Đảo ngược được: chuyển sang nhúng asset vào binary (`include_dir` hoặc tương tự) chỉ thay phần nạp, giữ luật fallback và header; quyết định đóng gói một file thuộc WB-004 hoặc ticket Tauri.
- Liên quan: ADR-0023 (bản build), ADR-0010 (cookie, cùng origin), ADR-0012 (Tauri tải UI từ control plane: cùng đường phục vụ này).

## Alternatives
- Đọc file từ đĩa theo từng request: đổi UI không cần khởi động lại, nhưng phải kiểm đường dẫn theo request, đọc chặn trong async hoặc thêm feature `fs` của tokio, và có cửa sổ TOCTOU với symlink.
- Nhúng bản build vào binary: một file cài đặt, nhưng `cargo build` phụ thuộc Node và bản build web, trái nguyên tắc `cargo test` không cần Node; để cho ticket đóng gói.
- Thêm route tĩnh vào bảng C5 với nhãn `public`: CI-08 thấy nó, nhưng phải đổi hợp đồng đóng băng (change-procedure, hash mới) cho thứ không phải API, và route `/{*path}` sẽ va với 404 của các route API đã lên kế hoạch.
- `tower-http` `ServeDir`: bị cấm ở WB-003 2.1, và vẫn cần luật riêng cho `/api` và fallback SPA.
