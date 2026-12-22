# 0010: Tài khoản cục bộ, session cookie phía server, audit có chuỗi hash

Status: accepted (PM, 2026-12-14, ĐX-41). Điểm 2 sửa 2026-12-22 theo WB-003 D-3 (PM duyệt trước ở WB-005 PM-13 (a), security-reviewer duyệt có điều kiện): không `Secure` trên http loopback; đã xây, bằng chứng trên macOS 26 có ngày 2026-12-22 (WB-003, "Amendment D-3"). Cờ `Secure` của cookie trên `http://127.0.0.1` ở chế độ local đã kiểm một phần ở mốc M1, xem "Ghi chú 2026-12-22" ở cuối; WKWebView còn **Chưa xác minh** (ĐX-58, nhóm iii), Firefox bản phát hành không chạy theo lựa chọn của PM. Hướng chung "tài khoản cục bộ, OIDC để sau" đã duyệt theo Q-22 (2026-12-14); ADR này chốt cơ chế. Ghi chú sau review SR-09: hash của chuỗi audit là HMAC với khoá ở `WB_AUDIT_KEY_FILE` ngoài DB, đầu chuỗi xuất ra log mỗi giờ; migration chạy bằng lệnh `wb-server migrate` với role chủ sở hữu, server đang phục vụ không giữ role đó (`docs/p0/08-security-sandbox.md` §12, `docs/p0/07-schema-data-ownership.md` §5); theo ĐX-62 (PM duyệt 2026-12-14), chuỗi audit làm sau DoD. Ghi chú 2026-12-15 (WB-003 T-5, chỉ căn chỉnh chi tiết, không đổi quyết định): `wb-server admin create` đọc mật khẩu một dòng từ stdin, hoặc hỏi hai lần không hiện ký tự khi stdin là terminal, không bao giờ từ tham số dòng lệnh; tham số Argon2id (m=19456, t=2, p=1, theo OWASP), dạng cookie, biến hạn session, chặn dò và tên hành động audit ở `docs/p0/08-security-sandbox.md` §11, §12 và `docs/p0/01-system-context-deployment.md` §9.1; chuỗi audit tạm từ M1 ở ADR-0020
Ticket: P0 Architecture Deep Dive

## Context
- G-22, Q-22: P0 dùng tài khoản cục bộ của control plane; local dùng cùng cơ chế với một tài khoản. AC-01 và quyền 8 tầng cần danh tính người dùng.
- Goal: hành động đặc quyền phải audit. Chủ DB có thể sửa bảng; P0 không có kho audit ngoài.
- Chi tiết: `docs/p0/08-security-sandbox.md` §11, §12; bảng: `docs/p0/07-schema-data-ownership.md` §3.1, §3.7.

## Decision
1. Mật khẩu băm Argon2id (tham số theo OWASP, chốt khi viết mã); tối thiểu 12 ký tự; không tài khoản mặc định; admin đầu tiên tạo bằng `wb-server admin create` đọc mật khẩu từ TTY.
2. Session: token ngẫu nhiên 256 bit trong cookie `wb_session` (`HttpOnly`, `Secure`, `SameSite=Lax`; `Secure` chỉ bỏ khi `WB_PUBLIC_URL` là `http` trên loopback, với `https` luôn có; sửa 2026-12-22, WB-003 D-3); DB chỉ lưu SHA-256 của token (`user_session`); hết hạn tuyệt đối 12 giờ, nhàn rỗi 30 phút; huỷ phía server khi đăng xuất, đổi mật khẩu. CSRF: kiểm `Origin` và chỉ nhận JSON.
3. `audit_record` bất biến (trigger và quyền DB), ghi cùng transaction với hành động. Mỗi bản ghi có `chain_seq`, `prev_hash`, `hash = SHA-256(prev_hash || JSON chuẩn hoá)`; insert tuần tự hoá bằng advisory lock của transaction. Job định kỳ và lệnh quản trị kiểm chuỗi; đứt chuỗi tăng `wb_audit_chain_breaks_total`.
4. Mọi route khai báo đúng một quyền; mặc định từ chối; local không có nhánh bỏ qua kiểm tra.

## Consequences
- Dễ hơn: không phụ thuộc IdP ngoài; cùng một đường cho local và hosted.
- Khó hơn: platform tự giữ băm mật khẩu và chính sách khoá tài khoản; advisory lock tuần tự hoá mọi insert audit (chấp nhận được với khối lượng P0; trần đã biết: nhiều bản `wb-server` hoặc khối lượng audit lớn thì cần chuỗi theo organization).
- Bảo mật: chuỗi hash chỉ phát hiện, không ngăn, sửa đổi của người có quyền chủ DB (`docs/p0/08-security-sandbox.md` §16). security-reviewer phải xem tham số Argon2id, thời hạn session, kiểm `Origin`.
- Dữ liệu: bảng `app_user`, `user_session`, cột chuỗi hash của `audit_record` trong migration đầu (`crates/wb-store/migrations/`). Rollback: OIDC về sau là thêm bảng liên kết danh tính, không xoá `app_user`; bỏ chuỗi hash là migration mới bỏ cột, bản ghi giữ nguyên.
- Local: một admin, HTTP loopback được phép (cookie không có `Secure` ở đó, điểm 2; kết quả từng trình duyệt với cookie `Secure` ở "Ghi chú 2026-12-22"; ĐX-58 trong `docs/p0/00-gaps.md` còn mở). Hosted: HTTPS bắt buộc (`docs/p0/01-system-context-deployment.md` §5.2).

## Alternatives
- OIDC ngay từ P0: cần IdP cho cả cài đặt local một người; PM đã chọn để sau (Q-22).
- JWT không trạng thái: không huỷ được phía server khi đăng xuất hay đổi mật khẩu nếu không thêm danh sách thu hồi, tức là quay lại có trạng thái.
- Audit không có chuỗi hash: rẻ hơn, nhưng sửa trực tiếp trong DB không để lại dấu.

## Ghi chú 2026-12-22: cookie `Secure` trên loopback (WB-005 5B-04, ĐX-58)

Phép thử: đăng nhập qua trang, tải lại, đầu trang vẫn hiện người dùng là "giữ". Mỗi dòng gồm cả `http://127.0.0.1` và `http://localhost`, hai địa chỉ cho cùng kết quả.

| Trình duyệt | Hệ điều hành | Kết quả | Ngày | Tiêu chí |
|---|---|---|---|---|
| Safari 27.2 (bản thật, qua `safaridriver`) | macOS 27.2.1 | giữ | 2026-12-22 | 5B-01 |
| Safari 27.2 (bản thật, qua `safaridriver`) | macOS 26.7.3 (runner GitHub) | **bỏ** | 2026-12-22 | probe, WB-004 phần C |
| Safari 27.2 (bản thật, qua `safaridriver`) | macOS 15.8.3 (runner GitHub) | **bỏ** | 2026-12-22 | probe, WB-004 phần C |
| WebKit 27.2 (Playwright) | macOS 26.7.3 và 15.8.3 (runner GitHub) | **bỏ** | 2026-12-22 | probe; 5A-62 lỗi trong job `macos` |
| Firefox 157 (Playwright) | macOS 26 (runner GitHub) | giữ | 2026-12-22 | 5A-62 trong job `macos` |
| Google Chrome 159.0.8154.113 (bản thật) | macOS 27.2.1 | giữ | 2026-12-22 | 5A-63 |
| Chromium 156.0.8078.4 (Playwright) | macOS 27.2.1 | giữ | 2026-12-22 | 5A-62 |
| WebKit 27.2 (Playwright) | macOS 27.2.1 | giữ | 2026-12-22 | 5A-62 |
| Firefox 157 (Playwright) | Debian trixie arm64, container | giữ | 2026-12-17 | 5A-62 |
| WebKitGTK 27.2 (Playwright) | Debian trixie arm64, container | **bỏ** | 2026-12-16 | probe; PM quyết không đổi sản phẩm |
| Firefox bản phát hành | mọi hệ điều hành | KHÔNG CHẠY: PM chọn không cài (2026-12-22), Firefox 157 của Playwright trên Linux đứng thay | | 5B-02 |
| WKWebView (vỏ Tauri) | macOS | CHƯA CHẠY | | ĐX-54, ĐX-58 |

Các dòng "probe" ngày 2026-12-22 dùng một server thử đặt hai cookie trên `http://127.0.0.1` và `http://localhost`: cookie không `Secure` (đối chứng) được giữ, cookie `Secure` bị bỏ. Cùng Safari 27.2 mà macOS 27 giữ còn macOS 26 và 15 bỏ, nên kết quả phụ thuộc bản macOS. Hệ quả: với cookie `Secure`, người dùng Safari trên macOS 26 trở xuống không đăng nhập được vào bản cài local chạy http. PM-13 (a) của WB-005 vì vậy có hiệu lực: sửa đổi D-3 của WB-003 bỏ `Secure` chỉ khi `WB_PUBLIC_URL` là http loopback; hosted giữ nguyên. Security-reviewer đã duyệt có điều kiện ngày 2026-12-22. Phía Rust đã xây và có test (theo báo cáo của EM). Bản đã sửa chạy đúng với Safari 27.2 thật và WebKit trên macOS 26.7.3, và WebKit trên Linux (2026-12-22, WB-003 "Amendment D-3"); bảng trên là kết quả với cookie `Secure`, trước khi sửa.

Giới hạn: `safaridriver` mở cửa sổ tự động hoá tách biệt của Safari thật, không phải cửa sổ thường mà danh sách kiểm yêu cầu. Kết quả Safari không chứng minh cho WKWebView. Chi tiết: `docs/specs/WB-005-tasks.md` mục 7.
