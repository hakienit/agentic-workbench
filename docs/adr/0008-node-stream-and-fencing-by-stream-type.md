# 0008: Thêm stream loại `node` do control plane ghi; event mang fence cũ bị xử lý theo loại stream

Status: accepted (PM, 2026-12-14, ĐX-18). Thu hẹp ADR-0005 điểm 1 và điểm 6 (partially supersedes 0005; phần còn lại của ADR-0005 điểm 6 chưa có câu trả lời duyệt, vẫn proposed). Điểm 2 được sửa ở ADR-0015 (event fence cũ trên stream daemon để lại hàng giữ chỗ `fenced`, kiểm node và cặp đã gửi; accepted cùng ĐX-18)
Ticket: P0 Architecture Deep Dive

## Context
- ADR-0005 điểm 1 có ba loại stream (worker, daemon, run), mỗi stream một bên ghi duy nhất. Điểm 6: insert event có `fence` thấp hơn fence hiện tại bị từ chối.
- `NODE_REGISTERED`, `NODE_UNAVAILABLE` do control plane quyết (enroll, lỡ heartbeat), không thuộc run nào, và không được ghi lên stream của daemon vì stream đó có đúng một bên ghi là daemon (`docs/p0/06-event-protocol.md` §3).
- Từ chối mọi event có fence cũ để lại khoảng trống trên stream sống lâu (daemon, run). Ingest chỉ nhận `sequence == last_seq + 1` và gửi `StreamRewind` khi có khoảng trống, nên stream đó sẽ bị rewind mãi. Ví dụ: `WORKER_EXITED` và `EVENTS_DISCARDED` mang fence cũ sau `STOP_WORKER` (`docs/p0/04-daemon-worker-process.md` §12).

## Decision
1. Thêm loại stream thứ tư `node`: `streamId = nodeId`, bên ghi duy nhất là control plane, seq trong `event_stream.last_seq` cùng transaction với thay đổi trạng thái node. Chứa `NODE_REGISTERED`, `NODE_UNAVAILABLE`, `NODE_AVAILABLE`.
2. Event mang fence nhỏ hơn fence hiện tại của execution không bao giờ gây chuyển trạng thái. Cách lưu tuỳ loại stream:
   - Stream worker: không lưu, đếm, gửi `Fenced`; daemon kill worker cũ, bỏ phần spool của stream đó, ghi `EVENTS_DISCARDED`. Không để lại khoảng trống cần lấp vì stream worker không bao giờ được ghi tiếp.
   - Stream daemon và run: vẫn lưu để giữ seq liên tục, đánh dấu không áp dụng; không chuyển trạng thái.
3. Event của node (stream `node`, và event chỉ của node trên stream daemon) không mang fence, như ADR-0005 điểm 6.

## Consequences
- Dễ hơn: mọi stream giữ được luật "seq liên tục, một bên ghi"; không có vòng rewind vô tận; lịch sử của node dựng lại được từ log.
- Khó hơn: ingest phải phân nhánh theo `event_stream.kind`; test phải phủ cả hai nhánh (AC-09 trong `docs/p0/10-implementation-plan-acceptance-tests.md`).
- Dữ liệu: `event_stream.kind` thêm giá trị `node` (cột `text` có `CHECK`, `docs/p0/07-schema-data-ownership.md` §3.6). Rollback: migration mới bỏ giá trị khỏi `CHECK` sau khi chuyển event node sang stream khác; không mất event.
- Bảo mật: worker bị fencing không thể chèn dữ liệu vào stream của nó; event fence cũ trên stream daemon được lưu nhưng vô hiệu, có metric `wb_fence_rejected_total`.
- Local và hosted như nhau.
- Khác biệt so với source: D-12 trong `docs/p0/00-gaps.md`.

## Alternatives
- Ghi event của node lên stream `run` giả hoặc một stream chung của cài đặt: phá khoá tenancy hoặc thành điểm tranh chấp khoá ghi.
- Từ chối mọi event fence cũ như ADR-0005 điểm 6 nguyên bản: tạo khoảng trống vĩnh viễn trên stream daemon, `StreamRewind` lặp.
- Cho phép khoảng trống trên stream daemon (ack không cần liên tục): mất bảo đảm "ack là seq liên tục cao nhất", replay không còn đủ.
