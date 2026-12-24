# 0020: Chuỗi audit tạm, không khoá, từ M1 tới khi có chuỗi HMAC

Status: accepted (PM, 2026-12-15, WB-003 PM-3 (b), trong câu trả lời "Commit SP-02, approve WB-003, Duyệt kế hoạch SP-01")
Ticket: WB-003
Ghi chú 2026-12-15 (WB-003 task A-2, không đổi quyết định): 13 khoá của JSON chuẩn hoá, theo đúng thứ tự byte, là `action, actorId, actorType, chainSeq, clientIp, correlationId, details, id, occurredAt, organizationId, outcome, targetId, targetType`. Hợp đồng 2.5 trước đó liệt kê sai thứ tự (`actorId` trước `action`) và đã được sửa. Code (`wb_store::audit::canonical_json`) và bộ kiểm độc lập của test nghiệm thu (`crates/wb-acceptance/tests/a_common/mod.rs`) cùng ra thứ tự này.

Ghi chú 2026-12-24 (WB-009): ADR-0028 thêm một ngoại lệ khi kiểm chuỗi, cho bản ghi có `details` đã bị lệnh break-glass thay bằng tombstone. Cách tính `hash` không đổi.

## Context
- Migration 0001 đã đóng băng (C6, G1 ngày 2026-12-15) đặt `audit_record.chain_seq`, `prev_hash`, `hash` là `NOT NULL`, `prev_hash` và `hash` đúng 32 byte (`docs/p0/07-schema-data-ownership.md` §3.7). M1 (WB-003) bắt đầu ghi audit, nên phải ghi một giá trị vào ba cột đó.
- ADR-0010 (ghi chú sau SR-09) và `docs/p0/08-security-sandbox.md` §12 chọn `hash = HMAC-SHA-256(khoá audit, prev_hash || JSON chuẩn hoá)` với khoá ở `WB_AUDIT_KEY_FILE`, đầu chuỗi xuất ra log mỗi giờ, job kiểm chuỗi. ĐX-62 (PM, 2026-12-14) đặt chuỗi đó sau DoD.
- Ba phương án đã đưa PM ở WB-003 PM-3; PM chọn (b).

## Decision
1. Từ M1 tới khi chuỗi HMAC được làm, mỗi bản ghi audit được ghi như sau, trong cùng transaction với hành động (`docs/p0/08` §12), bằng một hàm duy nhất `wb_store::audit::append`:
   - lấy `pg_advisory_xact_lock` của audit, luôn là khoá cuối cùng của transaction (`docs/p0/05` §10);
   - `chain_seq` = `chain_seq` lớn nhất cộng 1, đọc sau khi đã giữ khoá, nên liên tục và không có khoảng trống (transaction rollback không tiêu số);
   - `prev_hash` = `hash` của bản ghi có `chain_seq` liền trước; bản ghi đầu: 32 byte 0;
   - `hash` = SHA-256 **không khoá** của `prev_hash` (32 byte) nối với JSON chuẩn hoá của bản ghi. Danh sách trường và dạng chuẩn hoá: hợp đồng 2.5 của `docs/specs/WB-003-tasks.md`.2. Chuỗi tạm **không** chống được người có quyền chủ DB: người đó tính lại được mọi `hash`. Thứ ngăn sửa ở M1 chỉ là trigger và quyền role (`wb_app` chỉ `INSERT`, `SELECT`; 07 §5). Điều này đã nói rõ với PM.
3. Khi chuỗi HMAC được làm (sau DoD), nó bắt đầu một đoạn mới: bản ghi audit đầu tiên của đoạn (hành động `audit.chain_keyed`) ghi `chain_seq` và `hash` cuối của đoạn không khoá. Job kiểm chỉ kiểm khoá từ bản ghi đó trở đi; đoạn cũ chỉ kiểm được liên kết `prev_hash`.
4. Không đổi C6, không thêm cột, không thêm biến môi trường ở M1. `WB_AUDIT_KEY_FILE` không được đọc ở M1.

## Consequences
- Dễ hơn: liên kết giữa bản ghi có ngay; `chain_seq` liên tục kiểm được bằng test (WB-003 3A-28); khi có khoá chỉ cần thêm đoạn mới, không viết lại bản ghi cũ (bảng bất biến).
- Khó hơn: hai cách tính `hash` cùng tồn tại trong một bảng; bộ kiểm sau DoD phải biết ranh giới đoạn (bản ghi `audit.chain_keyed`).
- Postgres: không có migration mới; dùng cột của 0001. Role: không đổi (`wb_app` có `INSERT`, `SELECT` trên `audit_record`).
- Bảo mật: sửa audit bằng quyền chủ DB không để lại dấu cho tới đoạn có khoá. security-reviewer xem `append` (khoá cuối cùng, đọc sau khi khoá, không có giá trị secret trong `details`).
- Local (chạy native hoặc compose): một bản `wb-server`, advisory lock tuần tự hoá mọi insert audit; khối lượng nhỏ. Hosted: như local, cùng trần đã ghi ở ADR-0010 (nhiều bản `wb-server` hoặc khối lượng lớn cần chuỗi theo organization).
- Liên quan: ADR-0010 (cơ chế tài khoản, session, chuỗi HMAC đích), ĐX-62 (chuỗi có khoá sau DoD).

## Alternatives
- (a) Làm chuỗi HMAC ngay ở M1: kéo ĐX-62 lên trước, thêm `WB_AUDIT_KEY_FILE`, xuất đầu chuỗi mỗi giờ, job kiểm, SEC-45; trái với phạm vi PM đã duyệt.
- (c) Điền 0 vào `prev_hash` và `hash`: rẻ nhất, nhưng không có liên kết nào giữa bản ghi, và chuỗi có khoá về sau không có gì để nối vào.
