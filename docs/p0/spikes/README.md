# Spike P0: chỉ mục

Câu hỏi, hộp thời gian và tiêu chí đạt của từng spike: `docs/p0/10-implementation-plan-acceptance-tests.md` §4. Mã spike (bỏ đi, không phải mã sản phẩm) nằm ở `spikes/`. Cập nhật lần cuối: 2026-12-15.

| Spike | Trạng thái | Ghi chú | Cần gì tiếp |
|---|---|---|---|
| SP-01 Seatbelt (S-01 đến S-11) | một phần | [sp-01-seatbelt.md](sp-01-seatbelt.md) | Phần không cần CLI thật đạt (S-04, S-05, S-08 sau hai luật bổ sung, S-11; S-02 lồng nhau không được, đã xác nhận; S-07 survivor ghi giới hạn). Phần quyết định chờ: chạy `claude` thật với tài khoản thử trên một user macOS dùng riêng cho thử (hoặc VM) cho S-01, S-03, S-10 đúng nghĩa và phản ứng của CLI khi sandbox riêng tắt; S-06 cần `codex` và API key thử; S-09 cần máy có Docker Desktop hoặc Podman. |
| SP-02 sự kiện của Claude Code (S-03a) | một phần (macOS, `claude` 2.1.346, đăng nhập sẵn của máy cho SP-02) | [sp-02-claude-cli.md](sp-02-claude-cli.md) | Đã trả lời câu 1 đến 8 và 12, nửa `--bare` của câu 10; R2, R3, R4 không kích hoạt. Còn: `CLAUDE.md` của câu 3, 4, 9 (cần repo thử ngoài đường dẫn scratchpad, PM nới luật cwd), câu 10 không `--bare`, câu 11 và 13 trên Linux (máy Linux + tài khoản thử), đối chứng `DISABLE_AUTOUPDATER` (bản cài thử). Phần quyết định của SP-01 (chạy `claude` trong sandbox) không làm. |
| SP-03 TLS của `tonic` | đạt trên macOS arm64 | [sp-03-tonic-tls.md](sp-03-tonic-tls.md) | Chạy lại `cargo run --release` của `spikes/sp-03-tonic-tls/` trên Linux trước khi đóng M0. Phương án lùi của ADR-0014 chỉ quay lại nếu Linux khác kết quả. |
| SP-04 connector HTTP CONNECT | chưa bắt đầu (theo lịch, sau M2) | chưa có | Một proxy CONNECT thử; không chặn đường chính. |
| SP-05 adapter `acp` | chưa bắt đầu (theo lịch, cuối M3) | chưa có | Adapter `claude-code` qua contract test trước. |
| SP-06 Temporal Rust SDK | chưa bắt đầu (theo lịch, sau M5) | chưa có | Bộ acceptance test hoàn chỉnh trước. |
| SP-07 vỏ Tauri | chưa bắt đầu (theo lịch, trước task vỏ desktop, sau DoD) | chưa có | Không chặn DoD. |
| SP-08 nền sandbox Linux | bị chặn | chưa có | Một máy hoặc VM Linux (bản phân phối đích) và runner CI Linux. |
