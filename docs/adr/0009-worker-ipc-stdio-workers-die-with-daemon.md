# 0009: IPC giữa daemon và worker qua stdin/stdout của worker; worker chết theo daemon, không nhận nuôi lại

Status: accepted (PM, 2026-12-14, ĐX-02; PM chấp nhận hệ quả ở mục Consequences: daemon crash thì task không idempotent chờ người quyết). Ghi chú sau review (2026-12-14): `PR_SET_PDEATHSIG` chỉ là lớp thêm, đặt từ một thread chuyên dụng sống lâu (`docs/p0/04-daemon-worker-process.md` §14.4); với hồ sơ `container`, việc worker thấy EOF trên stdin khi daemon chết là **Chưa xác minh** (spike SP-08), nếu không thì daemon mới dọn container theo nhãn; socket MCP cục bộ của cổng duyệt (mục 03 §6) không phải IPC daemon và worker
Ticket: P0 Architecture Deep Dive

Update 2026-12-24 (SP-08, `docs/p0/spikes/sp-08-linux-sandbox.md`; không đổi quyết định): worker trong container thấy EOF khi daemon chết nếu `StdinOnce = true` (đã thử podman rootless và Docker rootful trên một máy Ubuntu 24.04). Với Docker và `StdinOnce = false` thì không có EOF và container chạy tiếp, nên cờ này bắt buộc. Dọn container theo nhãn vẫn là đường bảo đảm. Docker rootless và Docker Desktop chưa thử.

## Context
- Goal §6: daemon và worker nói qua IPC cục bộ; AP-03 daemon sở hữu vòng đời worker. Mục 04 sở hữu IPC.
- Hồ sơ `container` có thể chạy trong VM (Docker Desktop, Podman machine). Bind mount Unix socket của host qua VM là **Chưa xác minh** (spike S-09, `docs/p0/08-security-sandbox.md` §7).
- Tiến trình agent chạy cùng sandbox và cùng user với worker; một socket có tên trên filesystem là chỗ để agent nối vào và giả làm worker.
- Nhận nuôi lại worker sau khi daemon restart cần kênh nối lại được, trạng thái phiên sống qua daemon, và đối soát phức tạp.

## Decision
1. Daemon ghi vào stdin của worker, worker ghi vào stdout. Frame: 4 byte độ dài big-endian rồi một message protobuf `WorkerIpc` (oneof), tối đa 4 MiB. stderr của worker là log. Container: stdin và stdout qua attach của runtime. Chi tiết: `docs/p0/04-daemon-worker-process.md` §4.
2. Không có socket IPC nào; fd IPC đóng khi exec tiến trình agent; Linux đặt `PR_SET_DUMPABLE = 0`.
3. Daemon chết thì worker thấy EOF trên stdin, huỷ adapter với ân hạn ngắn, thoát mã 20. Linux thêm pid namespace và `PR_SET_PDEATHSIG`. Daemon khởi động lại (boot mới) kill worker cũ còn sót, ghi `WORKER_EXITED` và `EXECUTION_FAILED` với `worker.orphaned` cho execution chưa có event kết thúc.
4. Mất kết nối mạng với control plane KHÔNG làm worker chết (khác daemon chết).

## Consequences
- Dễ hơn: IPC không phụ thuộc kết quả S-09; không có đường dẫn nào để agent giả danh worker; phát hiện daemon chết là miễn phí.
- **Hệ quả PM phải xác nhận:** daemon crash (hoặc node mất điện) làm mọi worker trên node chết. Task idempotent được giao lại tự động. Task không idempotent mà agent đã chạy sang `WorkflowTask` Suspended chờ người quyết (ADR-0005 điểm 7), vì side effect có thể đã xảy ra.
- Khó hơn: worker không sống qua việc nâng cấp daemon; nâng cấp phải drain (`docs/p0/04-daemon-worker-process.md` §14.2).
- Bảo mật: kênh riêng mỗi execution theo cấu trúc; daemon vẫn kiểm mọi frame (§4.3 của mục 04). Thay cho giả định "IPC socket riêng mỗi execution" trước đây của mục 08.
- Dữ liệu: không đổi schema. Rollback: thêm nhận nuôi lại về sau chỉ đổi IPC (sang socket có tên) và phần đối soát của mục 04; giao thức với control plane không đổi.
- Local và hosted như nhau (quyết định ở node).

## Alternatives
- Unix socket riêng mỗi execution, mount vào container: phụ thuộc S-09 trên macOS và Windows; để lại đường dẫn cho agent nối vào.
- Worker sống qua daemon và được nhận nuôi lại: ít Suspended hơn khi daemon crash, nhưng cần socket có tên, trạng thái phiên bền của worker và đối soát hai chiều; daemon crash hiếm hơn mất mạng, và mất mạng đã giữ worker sống.
- gRPC cục bộ giữa daemon và worker: kéo `tonic` vào worker, trái luật phụ thuộc của mục 02.
