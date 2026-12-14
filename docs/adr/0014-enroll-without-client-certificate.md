# 0014: `Enroll` là RPC duy nhất chạy được khi chưa có chứng chỉ client; mTLS bắt buộc ở tầng ứng dụng cho mọi RPC khác

Status: accepted, điều kiện spike: SP-03 (PM, 2026-12-14, ĐX-03, "đồng ý, kèm phương án lùi nếu SP-03 trượt"). Nếu SP-03 cho thấy `tonic` 0.14 không nhận client có và không có chứng chỉ trên cùng cổng, dùng phương án lùi: thêm listener chỉ cho `Enroll`. Thu hẹp ADR-0002 điểm 2 (điểm đó đã accepted theo Q-11); security-reviewer phải xem. Duyệt cùng ADR-0017 (luật PKI sau review SR-07) bằng một câu trả lời ĐX-03. Ghi chú kết quả spike (2026-12-14), không đổi phần đã duyệt: SP-03 đạt (`docs/p0/spikes/sp-03-tonic-tls.md`, `tonic` 0.14.10, macOS arm64; còn chạy lại trên Linux trước khi đóng M0). Điểm **Chưa xác minh** ở Context đã được xác minh: một cổng nhận client có và không có chứng chỉ, handler đọc chứng chỉ peer bằng `Request::peer_certs()`. Phương án lùi ở điểm 3 không cần, trừ khi lần chạy Linux cho kết quả khác. Chữ "interceptor" ở điểm 1 và Consequences được hiện thực bằng một tower layer (`Server::layer`): `tonic::service::Interceptor` phía server không thấy tên method (rút ra từ đọc mã nguồn trong SP-03, không từ một lần chạy), nên không lọc theo method được; cơ chế fail closed và allowlist giữ nguyên (`docs/p0/08-security-sandbox.md` §10). Thêm từ spike: chứng chỉ client có mà sai bị từ chối ở TLS kể cả với `Enroll`, nên daemon enroll không kèm identity cũ; allowlist so đường dẫn đầy đủ sinh từ descriptor; SEC-26 có thêm ca (a) đến (e)
Ticket: P0 Architecture Deep Dive

## Context
- ADR-0002 điểm 2: "chứng chỉ client bắt buộc"; cũng điểm đó: daemon gửi CSR kèm enrollment token để NHẬN chứng chỉ đầu tiên. Lúc enroll, daemon chưa có chứng chỉ client, nên bắt buộc ở tầng TLS cho mọi kết nối là không làm được với một listener duy nhất.
- Lần tin đầu tiên: daemon ghim fingerprint CA nằm trong token (`docs/p0/01-system-context-deployment.md` §7, `docs/p0/08-security-sandbox.md` §10).
- **Chưa xác minh:** `tonic` 0.14 cho client auth tuỳ chọn ở tầng TLS và cho handler đọc chứng chỉ peer theo từng request.

## Decision
1. Listener node bật client auth TUỲ CHỌN ở tầng TLS. Một interceptor fail closed (mặc định từ chối, danh sách cho phép chỉ có `Enroll`) đòi chứng chỉ client hợp lệ, `node_id` từ SAN, node không `disabled`, serial khớp, cho mọi method khác.
2. `Enroll` giới hạn tần suất theo IP; token dùng một lần, hạn ngắn, chỉ lưu băm.
3. Phương án lùi, chọn nếu spike SP-03 (`docs/p0/10-implementation-plan-acceptance-tests.md`) cho thấy điểm Chưa xác minh sai: listener thứ ba chỉ phục vụ `Enroll` (TLS server, không mTLS); listener node giữ mTLS bắt buộc ở tầng TLS. Mục 01 §5.3 thêm dòng listener.

## Consequences
- Dễ hơn: một cổng cho daemon; không thêm listener trong trường hợp chính.
- Khó hơn và rủi ro: một lỗi trong interceptor mở toàn bộ service cho client không có chứng chỉ. Biện pháp: danh sách cho phép thay vì danh sách chặn; test riêng gọi từng method không chứng chỉ và đòi `UNAUTHENTICATED` (SEC-26, `docs/p0/08-security-sandbox.md` §15; chạy trong AT-02 của mục 10).
- Bảo mật: kẻ tấn công không có token chỉ gọi được `Enroll`, và chỉ nhận lỗi. security-reviewer phải xem interceptor và giới hạn tần suất.
- Dữ liệu: không đổi. Rollback: chuyển sang phương án lùi là cấu hình triển khai và một listener; không đổi giao thức hay dữ liệu.
- Local và hosted như nhau; hosted cần cổng listener node đi qua TCP passthrough (`docs/p0/01-system-context-deployment.md` §4.2).

## Alternatives
- Listener enroll riêng ngay từ đầu (phương án lùi ở trên): mTLS bắt buộc ở tầng TLS cho listener chính, đơn giản hơn để kiểm, đổi lại thêm một cổng phải publish và cấu hình edge.
- Cấp chứng chỉ đầu tiên ngoài băng (admin chép file chứng chỉ sang node): khoá riêng phải rời control plane hoặc admin phải chạy lệnh ký tay; trái Q-11 "daemon tự sinh khoá, gửi CSR".
