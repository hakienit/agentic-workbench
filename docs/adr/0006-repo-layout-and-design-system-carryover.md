# 0006: Một monorepo; design system của Test Bench được sao chép một lần, có ghi nguồn gốc, rồi thuộc repo này

Status: accepted (PM, 2026-12-14, theo câu trả lời mặc định Q-05) cho điểm 2: sao chép `packages/ui` một lần, có ghi nguồn gốc; accepted (PM, 2026-12-15, ĐX-67) cho điểm 1, 3, 4, 5. Partially superseded by 0012: dòng `apps/desktop` của điểm 1 (Tauri tải UI từ control plane, không bọc bản build); ADR-0012 accepted, điều kiện spike SP-07 (PM, 2026-12-14, ĐX-05). Điểm 5 được trả lời bởi ADR-0023 (npm workspaces, Vite, ESLint; WB-005, PM 2026-12-16). Điểm 2 ở WB-005 theo PM-15 (b): không sao chép từ Test Bench, component dựng mới, file nguồn gốc ghi "not copied" (PM, 2026-12-16).
Ticket: P0 Architecture Deep Dive

## Context
- Goal dòng 67: giữ React và design system hiện tại, `packages/ui` (React Aria Components, Tailwind v4, Lucide, Inter) và `apps/web` "làm nền", chỉ đổi lớp gọi API. Dòng 68: repo MỚI, Test Bench ĐÓNG BĂNG (chỉ sửa lỗi nặng). Hai dòng mâu thuẫn về cách "giữ" (G-05).
- PM chốt: backend Rust (ADR-0001), vỏ desktop Tauri. Repo hiện chỉ có `docs/` và `.claude/`.
- Trang của `apps/web` Test Bench gắn với domain và API của Test Bench, không phải domain P0.

## Decision
1. Bố cục gốc:
   - `crates/`: Cargo workspace của backend (danh sách crate ở `docs/p0/00-overview.md`).
   - `proto/`: file `.proto` của kênh daemon (ADR-0002).
   - `packages/ui/`: design system.
   - `apps/web/`: ứng dụng React của Workbench.
   - `apps/desktop/`: vỏ Tauri, bọc bản build của `apps/web`; crate Rust của Tauri là thành viên của cùng Cargo workspace nhưng không phải backend.
   - `adapters/`: ACP server mỏng không phải Rust (ADR-0001), chỉ khi cần.
2. `packages/ui` được sao chép MỘT lần từ Test Bench, kèm file ghi nguồn gốc (commit SHA của Test Bench, ngày, danh sách thay đổi khi sao chép). Từ đó nó thuộc repo này; không đồng bộ ngược.
3. `apps/web` không sao chép nguyên khối. Chỉ lấy khung ứng dụng (layout, điều hướng, mẫu form và bảng) dựng trên `packages/ui`; mọi trang domain viết mới cho P0.
4. UI nói với control plane bằng HTTP JSON + SSE (SSE chỉ để cập nhật UI; nguồn sự thật là event log). Kiểu TypeScript của client sinh từ mô tả API của control plane; mục 02 chọn công cụ. Trình duyệt không dùng gRPC.
5. Công cụ JS (package manager, workspace, lint) lấy theo Test Bench lúc sao chép, xác minh khi làm ticket; ADR này không chọn.

## Consequences
- Dễ hơn: không phụ thuộc repo đã đóng băng; sửa design system ngay trong repo này; một nơi chứa mọi mã của sản phẩm.
- Khó hơn: sửa lỗi nặng ở `packages/ui` của Test Bench (ví dụ TB-096) phải chép tay sang đây nếu áp dụng; file nguồn gốc giúp đối chiếu.
- Local và hosted: không khác; Tauri đóng gói cùng bản build web.
- Bảo mật: sao chép mã, không kéo phụ thuộc runtime mới; kiểm lại danh sách package npm khi sao chép.
- Rollback: tách `packages/ui` thành package dùng chung về sau chỉ là chuyển thư mục và đổi import; không mất dữ liệu.

## Alternatives
- Dùng `packages/ui` như package phát hành từ Test Bench: buộc phải ra bản mới từ repo đã đóng băng.
- Tách ngay design system sang repo dùng chung: thêm việc trên repo đóng băng và cần PM duyệt remote mới; làm khi có người dùng thứ hai.
- `git subtree` giữ lịch sử: thêm thao tác merge cho một nguồn sẽ không đổi nữa.
- Sao chép nguyên `apps/web`: kéo theo trang và lớp API của domain Test Bench, phải xoá phần lớn.
