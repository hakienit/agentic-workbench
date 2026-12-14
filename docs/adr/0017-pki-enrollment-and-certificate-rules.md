# 0017: Luật PKI: token enroll lại buộc với chủ node, CA chỉ lấy public key từ CSR, tách EKU server và client, phát hiện chứng chỉ bị dùng lại, node dùng chung chờ kích hoạt

Status: accepted (PM, 2026-12-14, ĐX-03; duyệt cùng ADR-0014, mà ADR-0014 có điều kiện spike SP-03). Chi tiết hoá ADR-0002 điểm 2 (accepted theo Q-11) mà không đổi cơ chế đã duyệt (token dùng một lần, CSR, CA nội bộ, chứng chỉ hạn ngắn); thêm một bước kích hoạt của admin cho node dùng chung. Review lần 2 (2026-12-14), trước khi PM duyệt: điểm 4 thêm việc nối lại ngay sau gia hạn và từ chối serial trước cho kết nối mới (mục thấp của review); thêm điểm 7, chuyển trạng thái khi enroll lại, kích hoạt và bật lại node (N-6). Vẫn duyệt bằng cùng câu trả lời ĐX-03. Ghi chú kết quả spike SP-03 (2026-12-14), không đổi phần đã duyệt, chi tiết hoá điểm 2 và 3: verifier chuẩn của `rustls`/webpki chấp nhận chứng chỉ KHÔNG có extension EKU ("mọi mục đích") ở cả chiều server lẫn client; chỉ chứng chỉ có EKU mà thiếu mục đích đúng mới bị từ chối ở TLS. Câu "Control plane từ chối chứng chỉ client không có `clientAuth`" vì vậy được thực hiện bằng hai lớp: CA luôn đặt EKU cho mọi chứng chỉ nó ký (`serverAuth` cho server, `clientAuth` cho node), và layer xác thực của listener node kiểm tường minh rằng chứng chỉ client có extension EKU chứa `clientAuth`. Hostname, `serverAuth`, chuỗi và hạn của điểm 3 đã được xác minh với CA ghim làm gốc duy nhất. Test: SEC-26 (d), SEC-36 (`docs/p0/08-security-sandbox.md` §10, §15)
Ticket: P0 Architecture Deep Dive, review lần 1 (SR-07, SR-16 b), review lần 2 (N-6)

## Context
- Token enroll lại không buộc với chủ node: người dùng A có thể chiếm node của B hoặc node dùng chung. Enroll lại không xoá serial cũ. Một CA ký cả chứng chỉ server và node, daemon chỉ kiểm dấu vân tay CA, không kiểm EKU hay hostname. Renewal bằng chứng chỉ đã bị thay không bị phát hiện. Node dùng chung có token là nhận task ngay. Token nằm trong argv (`ps`, history).
- PKI hiện tại: `docs/p0/08-security-sandbox.md` §10; phía node: `docs/p0/04-daemon-worker-process.md` §6.

## Decision
1. Token enroll lại (`reenroll_node_id` có giá trị) chỉ do chủ node tạo (node cá nhân) hoặc admin cài đặt tạo (node dùng chung). Enroll bằng token đó đặt `cert_serial` mới và xoá `prev_cert_serial`.
2. CA bỏ qua mọi trường của CSR trừ public key (chỉ nhận P-256). Chứng chỉ client: SAN URI `urn:wb:node:<node_id>`, EKU chỉ `clientAuth`, `CA:false`. CSR chỉ được parse sau khi token hợp lệ, tối đa 4 KiB.
3. Chứng chỉ server của listener node: EKU `serverAuth`, SAN DNS hoặc IP bằng host của `WB_NODE_GATEWAY_URL`. Daemon kiểm bằng verifier chuẩn của `rustls` với CA ghim là gốc duy nhất: chuỗi, hostname, EKU; không chỉ so dấu vân tay. Control plane từ chối chứng chỉ client không có `clientAuth`.
4. Phát hiện dùng lại: `RenewCertificate` xác thực bằng `prev_cert_serial` sau khi `cert_serial` đã từng được dùng để kết nối (`cert_first_used_at` có giá trị) thì vô hiệu node và audit `node.cert_reuse`. Khi `cert_serial` chưa từng được dùng (daemon mất chứng chỉ mới trước khi ghi xong), đó là thử lại hợp lệ và được cấp lại. Phiên mới luôn thay phiên cũ (nối lại, hoặc daemon restart với `bootId` mới). Nếu phiên cũ vẫn gửi message sau khi `Hello` của phiên mới đã được nhận, và hai phiên khác `bootId`, thì hai tiến trình đang dùng cùng danh tính: vô hiệu node và audit `node.duplicate_session`. Daemon bị kill rồi khởi động lại không chạm luật này, vì phiên cũ không gửi gì nữa. Sau khi `RenewCertificate` thành công, daemon đóng stream đang mở và nối lại ngay bằng chứng chỉ mới, nên `cert_first_used_at` được ghi sớm và cửa sổ "thử lại hợp lệ" chỉ dài một lần nối lại. Khi `cert_first_used_at` đã có, kết nối mới bằng `prev_cert_serial` bị từ chối và control plane đóng mọi phiên còn mở bằng serial đó.
5. Node dùng chung mới enroll ở trạng thái `pending` tới khi admin cài đặt kích hoạt (`POST /nodes/{nodeId}/activate`, quyền `node.enroll_shared`, audit). Node `pending` được kết nối, báo capability, nhưng không nhận dispatch. Node cá nhân vào `online` ngay sau enroll.
6. `wb-daemon enroll` đọc token từ stdin hoặc `--token-file`, không nhận token trong argv.
7. **Chuyển trạng thái của node.**
   - Enroll (lần đầu hoặc lại) ghi `enrolled_at` và `pubkey_sha256` (SHA-256 của public key trong CSR; `wb-daemon status` in cùng giá trị).
   - Enroll lại node `shared` đặt `pending` và xoá `activated_at`, `activated_by`: máy mới phải được admin kích hoạt lại. Enroll lại node `personal` đặt `online`.
   - Enroll lại không bao giờ đổi `disabled`: node đang `disabled` vẫn `disabled` sau enroll. Chỉ route bật lại (`POST /nodes/{nodeId}/enable`) đổi được: quyền `node.revoke`, hoặc chủ node khi chính chủ node đã vô hiệu (`disabled_by` là chủ node). Chủ node cá nhân không gỡ được việc vô hiệu của admin.
   - `activate` chỉ nhận node `shared` ở `pending` có `enrolled_at`; UI hiện `pubkey_sha256` để admin đối chiếu với `wb-daemon status` trên máy, và request mang giá trị admin đã đối chiếu; khác giá trị hiện tại thì từ chối (máy đã enroll lại giữa lúc xem và lúc bấm).
   - Enroll lại đặt mọi `DISPATCH_TASK` ở `sent` chưa có biên nhận của node đó thành `expired` trong cùng transaction (ngoại lệ của ADR-0018 điểm 3): máy mới có `commands.log` rỗng không được nhận lại một dispatch có thể đã chạy trên máy cũ. Hàng `pending` không đổi: nó chưa từng rời control plane, nên gửi cho máy mới là an toàn. Execution liên quan đi theo luật lease thường.

## Consequences
- Dễ hơn: danh tính node không chiếm được bằng token của người khác; chứng chỉ server không dùng được làm chứng chỉ client và ngược lại; khoá node bị sao chép để lại dấu.
- Khó hơn: thêm một bước admin cho node dùng chung (và lại sau mỗi lần enroll lại); thêm cột `cert_first_used_at`, `activated_at`, `activated_by`, `pubkey_sha256`, `disabled_by` và route bật lại node (`docs/p0/07-schema-data-ownership.md` §3.2, `docs/p0/08-security-sandbox.md` §2). Test: SEC-36, SEC-47. Trạng thái `pending` đổi nghĩa thành "chưa được nhận dispatch" (chưa enroll, hoặc node dùng chung chờ kích hoạt).
- Rủi ro báo động sai: node có hai daemon thật (cấu hình sai) bị vô hiệu; đó là hành vi mong muốn.
- Dữ liệu: cột mới trong migration nền; rollback là migration mới. Local và hosted như nhau.

## Alternatives
- Hai CA riêng cho server và client: tách rõ hơn nhưng thêm một khoá phải giữ và xoay; EKU và hostname đủ cho P0.
- Giữ kiểm dấu vân tay: không chống được việc dùng chứng chỉ node làm chứng chỉ server.
- Kích hoạt tự động cho node dùng chung: một token lộ đủ để đưa máy lạ vào nhận task và secret.
