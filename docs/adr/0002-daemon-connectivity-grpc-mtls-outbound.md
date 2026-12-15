# 0002: Daemon kết nối ra control plane bằng gRPC có mTLS, một bidi stream, đường lùi unary trong cùng proto

Status: accepted (PM, 2026-12-14, theo câu trả lời mặc định Q-11) cho điểm 2; accepted (PM, 2026-12-15, ĐX-67) cho điểm 1, 3, 4, 5, 7, AD-008; connector proxy công ty ở Consequences vẫn là spike SP-04 (ĐX-51); điểm 6 bị ADR-0019 thay. Điểm 2 được thu hẹp ở ADR-0014 (`Enroll` không cần chứng chỉ client ở tầng TLS; accepted, điều kiện spike SP-03, ĐX-03; SP-03 đạt trên macOS arm64, còn chạy lại trên Linux). Tên trạng thái node `Unreachable` ở điểm 4 được dùng thống nhất ở mọi mục; event của source ghi lại việc đó vẫn tên `NODE_UNAVAILABLE`. Sau review (2026-12-14): điểm 6 (`Poll`/`Report`) bị ADR-0019 thay (accepted, PM, ĐX-63); trần backoff của điểm 5 do control plane gửi trong `Welcome` (ADR-0018, accepted, EM, ĐX-65); điểm 2 được chi tiết hoá ở ADR-0017 (luật PKI, accepted, PM, ĐX-03)
Ticket: P0 Architecture Deep Dive

## Context
- Goal §6: control channel gRPC hoặc HTTPS, daemon kết nối ra ngoài, mTLS, reconnect có backoff; WebSocket/SSE chỉ cho UI; AP-10 control plane và node ghép lỏng; AC-02, AC-03.
- Research §2: `tonic` 0.14.x (master đang chuẩn bị breaking change); mTLS bắt buộc chứng chỉ client theo mặc định; không đặt ping HTTP/2 dưới khoảng 1 phút; nginx cắt stream im lặng sau 60 s; tonic không có proxy HTTP tích hợp. **Chưa xác minh:** hành vi ALB và Azure AGC với gRPC. So sánh WebSocket và long-poll chưa được nghiên cứu.
- Nối lại từ sequence đã ack thuộc ADR-0005; ADR này chỉ lo kênh.

## Decision
1. Một service gRPC (`tonic`, ghim 0.14.x) trên control plane. Daemon luôn là bên quay số; control plane không bao giờ gọi vào node.
2. mTLS: chứng chỉ client bắt buộc. Đăng ký node: admin tạo enrollment token dùng một lần, hạn ngắn; daemon tự sinh khoá riêng, gửi CSR kèm token; control plane ký bằng CA nội bộ và trả chứng chỉ hạn ngắn; gia hạn qua kênh đang mở. Node bị vô hiệu trong DB thì bị từ chối ở lần kết nối kế tiếp và stream đang mở bị đóng. Khoá riêng không rời máy node. Chi tiết ở mục 04 và 08 (G-11).
3. Đường chính: một bidi stream sống lâu mỗi daemon. Xuống: Command (ADR-0005). Lên: Event, Heartbeat, capability và capacity.
4. Heartbeat ở tầng ứng dụng, mỗi 15 s (cấu hình được), là message dữ liệu nên cũng giữ stream không bị proxy coi là im lặng. Keepalive HTTP/2 để ở 60 s trở lên. Control plane coi node `Unreachable` sau 3 heartbeat lỡ; hệ quả cho task do lease quyết định (ADR-0005).
5. Reconnect: backoff luỹ thừa có jitter, từ 1 s, trần 60 s.
6. Đường lùi: RPC unary `Poll` và `Report` trong cùng proto, cùng message. Daemon chọn bằng cấu hình `transport = stream | poll`; P0 không tự dò.
7. Local: daemon và control plane cùng máy vẫn dùng đúng đường này qua loopback, có mTLS, để chỉ có một code path.

## Consequences
- Dễ hơn: hợp đồng kiểu chặt bằng proto, mã sinh cho Rust; node sau NAT hoặc firewall vẫn làm việc vì chỉ cần kết nối ra.
- Khó hơn: control plane phải vận hành CA và vòng đời chứng chỉ; edge phải cho HTTP/2 end-to-end (Cloudflare: cổng 443, bật gRPC; Cloudflare Access không áp cho gRPC).
- Giới hạn đã biết: unary vẫn là gRPC trên HTTP/2, nên đường lùi chỉ cứu trường hợp stream dài bị cắt, KHÔNG cứu proxy chỉ có HTTP/1.1. Proxy công ty (HTTP CONNECT) cần connector riêng, chưa có ví dụ chuẩn: spike trong P0. Nếu cần HTTP/1.1, thêm JSON transcoding của cùng message, không đổi domain.
- Bảo mật: không cổng vào nào trên node; danh tính node gắn với chứng chỉ, kiểm ở mỗi kết nối và mỗi command có authorization (ADR-0005).
- Local và hosted dùng cùng giao thức; hosted thêm cấu hình edge.
- Rollback: đổi transport chỉ đụng crate giao thức và hai đầu kênh; Command và Event không đổi. Đổi bản `tonic` lớn là một ticket riêng.

## Alternatives
- WebSocket với message JSON: qua được nhiều proxy hơn, nhưng phải tự làm framing, schema và lớp RPC; chưa có nghiên cứu so sánh.
- Chỉ HTTPS long-poll: đơn giản nhất qua proxy, nhưng trễ cao và nhiều request; giữ ý tưởng ở dạng đường lùi unary.
- Control plane gọi vào daemon: cần cổng mở trên node, trái "daemon kết nối ra ngoài".
