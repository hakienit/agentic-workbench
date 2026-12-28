# P0: khoảng trống và mâu thuẫn trong goal digest

Nguồn soát: `docs/product-goal-v1.1.md` (digest), `docs/p0/source-details.md` (chi tiết từ văn bản gốc của PM, gọi tắt "source"), `docs/p0/research-notes.md`. Mục đích: nêu ra, không lấp liếm. Mọi chỗ kiến trúc sư tự điền đều gắn nhãn **đề xuất của kiến trúc sư** và có câu hỏi cho PM kèm mặc định khuyến nghị (mục cuối). Chỗ tài liệu P0 cố ý khác source được liệt kê ở mục "Khác biệt có chủ đích" (mã D-xx).

Các file khác trong `docs/p0/` dùng mã G-xx, Q-xx, D-xx và ĐX-xx của file này.

**Trạng thái duyệt.** Ngày 2026-12-14 PM duyệt toàn bộ câu trả lời mặc định của Q-05 đến Q-24 và các khác biệt D-01 đến D-08. Những gì mới sau lần duyệt đó, gồm khác biệt D-09 đến D-17, ADR-0008 đến ADR-0019 và danh sách ĐX ở cuối file, đã chờ PM hoặc EM theo nhóm ghi ở từng mục, cho tới lần duyệt 2 bên dưới. Sau review (`review-findings.md`, 2026-12-14) thêm D-14 đến D-17, ADR-0015 đến ADR-0019, ĐX-59 đến ĐX-66, và viết lại ĐX-03, ĐX-08, ĐX-11, ĐX-12, ĐX-18, ĐX-19, ĐX-32, ĐX-34, ĐX-41, ĐX-57. Mỗi quyết định của PM có đúng một câu trả lời duyệt, nằm ở nhóm (i) của danh sách ĐX; Q-25 chỉ là mục lục. Review lần 2 (`review-findings.md` §D, §E) không thêm quyết định mới cho PM và không đổi câu trả lời duyệt nào; mô tả của ĐX-03, ĐX-18, ĐX-59 (nhóm i) và ĐX-34, ĐX-35, ĐX-47, ĐX-49, ĐX-65, ĐX-66 (nhóm ii, iii) được cập nhật theo nội dung mới của ADR-0015 đến ADR-0018.

**Duyệt lần 2 (2026-12-14).** PM trả lời "duyet" cho câu "Duyệt mặc định toàn bộ nhóm (i) của ĐX". Đã duyệt theo mặc định: mọi mục nhóm (i) (ĐX-01, 02, 03, 05, 07, 09, 10, 11, 12, 13, 14, 15, 16, 18, 41, 46, 57, 59, 60, 61, 62, 63, 64), khác biệt D-09 đến D-17, và ADR-0008 đến ADR-0017, ADR-0019 theo bảng Q-25. Điều kiện spike mà ADR hay mục ĐX gắn kèm vẫn giữ nguyên (xem mục "Đã duyệt" bên dưới). EM chấp nhận nhóm (ii), gồm ADR-0018 (ĐX-65). Nhóm (iii) vẫn chưa xác minh, chờ spike. Các điểm còn "proposed" của ADR-0001 đến ADR-0007 không nằm trong mục ĐX nào, nên lần duyệt này không phủ chúng; PM duyệt chúng riêng ngày 2026-12-15 bằng ĐX-67 (duyệt lần 3, mục "Chưa có câu trả lời duyệt" ở cuối file).

**Duyệt lần 3 (2026-12-15).** PM trả lời: "ĐX-67: duyệt các điểm còn proposed của ADR-0001 đến ADR-0007, approve WB-001". Đã duyệt: mọi điểm liệt kê ở mục "Chưa có câu trả lời duyệt" (cuối file), giữ điều kiện spike đã gắn; và spec `docs/specs/WB-001.md` với mọi mặc định khuyến nghị (OQ-1 được trả lời bởi ĐX-67).

**Duyệt lần 4 (2026-12-15).** PM trả lời: "Chấp nhận WB-001 phần A, 3 phần còn lại theo đề xuất của em". Đã duyệt: phần A của WB-001, nên G1 được tuyên bố (C1 đến C6 `frozen` trong `docs/p0/contracts/freeze.json`; chỉ R1 đến R4 mở lại được; M0 còn mở dưới WB-002). Ba mục PM của `docs/specs/WB-001-tasks.md` đã đóng, mỗi mục theo khuyến nghị của kiến trúc sư (mã giữ nguyên, không cấp số ĐX mới):
- **P-1 (b)** (WB-001-tasks 9.6): organization không có policy thì tầng organization không giới hạn danh sách tool, lệnh shell và MCP server được phép trong phép kiểm trần; host, chế độ shell và các cờ nới quyền vẫn đóng theo mặc định. Ghi ở 08 §3 ("Trần của organization chưa đặt"), trỏ từ 08 §4 và 07 §3.1. `filesystem.readOnly` chưa được câu trả lời nêu; đề xuất của kiến trúc sư: tạm áp đọc chặt (fail closed), chờ PM. Đóng ở duyệt lần 10 (2026-12-16): PM giữ đọc chặt.
- **P-2 (a)** (WB-001-tasks 10.3, D37): `lease.expired` trong `non_retryable_errors` được tôn trọng với task idempotent (E9, T12); task không idempotent vẫn T8. Ghi ở 05 E9, §8 và 09 §1, §2 hàng 2.
- **P-3 (b)** (WB-001-tasks 10.3, D40): chỉ admin cài đặt sửa trần policy của organization (người gọi giữ `policy.edit` và có `is_installation_admin`); admin organization chỉ thu hẹp ở workspace và project. Điểm còn để ngỏ (admin cài đặt có tự có membership ở mỗi organization không) đã đóng ở lần duyệt 5 bên dưới: không. Văn bản `x-permission-condition` đã đóng băng trong C5 vẫn đúng, không đổi. Ghi ở 08 §2 và 02 §6.2.

**Duyệt lần 5 (2026-12-15).** PM trả lời: "Commit SP-02, approve WB-003, Duyệt kế hoạch SP-01". Phần "approve WB-003" duyệt `docs/specs/WB-003.md` với mọi mặc định khuyến nghị (PM-1 (a), PM-2 (b), PM-3 (b), PM-4 (a), T-1 đến T-17); bản ghi đầy đủ ở mục "Approval record" của spec. Hai phần còn lại thuộc SP-02 và SP-01, không ghi ở đây. Điểm chạm `docs/p0`:
- **PM-2 (b)** đóng câu hỏi tiếp theo của P-3: admin cài đặt không tự có membership ở organization nào; người tạo organization nhận vai trò `admin` qua một hàng `membership`; không gỡ được `admin` cuối cùng của organization (T-16). Ghi ở 08 §2 ("Admin cài đặt và organization").
- **PM-3 (b)**: chuỗi audit tạm, không khoá, từ M1 (ADR-0020); chuỗi HMAC vẫn sau DoD (ĐX-62).
- **PM-4 (a)**: route `POST /me/password` (08 §2, 02 §6.2); thay đổi cộng thêm của C5 ghi ở `docs/p0/contracts/change-procedure.md`.

**Duyệt lần 6 (2026-12-15).** Hai câu trả lời của PM, mỗi câu một quyết định (mã giữ nguyên, không cấp số ĐX mới):
- **"SP-01: (a)"**: chấp nhận kết cục 3 của 08 §7 cho `cli-login` trên macOS `process`, theo bằng chứng của `docs/p0/spikes/sp-01-seatbelt.md` §10 (credential ở login Keychain; phần mở tối thiểu là `com.apple.SecurityServer` cộng đọc cả `login.keychain-db`; Seatbelt tách theo file, không theo mục; ACL theo mục và hộp thoại chưa kiểm). Hệ quả: không có hồ sơ `process` cho `cli-login` trên macOS; node cá nhân macOS chỉ chạy agent bằng `api-key` qua `container`, khi admin bật `allow_personal_nodes`, và `container` trên macOS còn chờ S-09 (ĐX-56); một máy Mac chỉ có đăng nhập Claude sẵn có không chạy agent cô lập. Đóng ĐX-47, ĐX-48 cho `cli-login` (nhóm iii). **Việc mở, chưa quyết:** hồ sơ `process` macOS cho `api-key` với Keychain đóng, cần API key thử. Ghi ở 08 §4, §6.2, §7, §16; ADR-0003, ADR-0007 (đoạn "Update 2026-12-15"); 01 §4.3, §4.4; 03 §11; 04 §7.2, §9.3; 10 §4.
- **"Duyệt R2: thêm subagentName và delegationRef"**: hai trường tuỳ chọn `subagentName`, `delegationRef` của `AGENT_DELEGATED`, thay đổi cộng thêm của C1 và C3 sau G1. Hình dạng và luật kiểm ở 06 §4; luật của adapter ở 03 §7; mục 2 của "Changes recorded after G1" trong `docs/p0/contracts/change-procedure.md`.

**Duyệt lần 7 (2026-12-15).** EM đề xuất nguyên văn: "Chấp nhận WB-003 phần A, duyệt ghi kiểm toán lần bị giới hạn chỉ khi chuyển trạng thái, khoá tài khoản giữ như hiện tại". PM trả lời "ok" cho đúng đề xuất đó (như lần 2, một câu trả lời ngắn cho một đề xuất đã trích). Đã duyệt (mã giữ nguyên, không cấp số ĐX mới; bản ghi đầy đủ ở "Approval record" của `docs/specs/WB-003.md`):
- Phần A của WB-003 (3A-01 đến 3A-33). Phần B được bắt đầu; phần B và C vẫn chấp nhận riêng, theo thứ tự.
- Đổi hợp đồng 2.11 của `docs/specs/WB-003-tasks.md`: đăng nhập hoặc `POST /me/password` bị chặn chỉ ghi audit ở lần chuyển vào trạng thái bị giới hạn; các 429 sau chỉ đếm ở metric. Ghi ở 08 §12.
- Khoá tài khoản (R-i1 của mục 10 trong tasks): giữ hành vi hiện tại ở M1; khoá trì hoãn theo (email, tiền tố địa chỉ) là ứng viên cho ticket sau. Ghi ở 08 §16.

**Duyệt lần 8 (2026-12-15).** PM trả lời: "duyệt hết, theo đề xuất của em và advisor", cho báo cáo EM gần nhất, báo cáo đó đưa ba câu trả lời. "Duyệt hết" duyệt cả ba, đúng như đã đưa (mã giữ nguyên, không cấp số ĐX mới; bản ghi đầy đủ ở "Approval record" của `docs/specs/WB-003.md`):
- **"Duyệt D-1: không vô hiệu hoá admin cuối của tổ chức"**: luật admin cuối chỉ đếm user `active`; vô hiệu admin active cấp organization cuối cùng của một organization còn sống trả 409 `conflict.last_admin`. Thiết kế ràng buộc (EM và advisor) ở `docs/specs/WB-003-tasks.md` 10.2, gồm một quyết định phụ do EM duyệt trước: user đã vô hiệu không nhận được vai trò `admin` cấp organization (404 `field` `userId`). Không đổi C5 (409 đã khai trên `disableUser`). Ghi ở 08 §2, §16.
- **"Duyệt D-2: ghi kiểm toán từ chối theo cửa sổ"**: 403 trên route ghi chỉ ghi audit lần đầu của mỗi cửa sổ 60 giây theo (người gọi, hành động); mọi 403 đếm ở `wb_authz_denied_total{action}`. Không đổi C5, không migration. Ghi ở 08 §12, §16 và 09 §7.
- **"Chấp nhận WB-003 phần B"**: phần B (3B-01 đến 3B-29) được chấp nhận tại commit `a727b43`. `scripts/check.sh` xanh ở đó với 936 test, theo báo cáo EM. D-1 và D-2 là sửa đổi được làm sau lần chấp nhận này; mỗi sửa đổi có lần chạy kiểm, review và báo cáo riêng. Phần C được bắt đầu.
- Chưa duyệt, còn mở (theo danh sách EM chuyển, kiến trúc sư không thấy báo cáo đó): T-10 (metric viết tay thay crate `prometheus`), Rust 1.88, Mac/SP-01 (việc mở ở duyệt lần 6), `readOnly` (`filesystem.readOnly` của P-1 (b), duyệt lần 4).

**Duyệt lần 9 (2026-12-16).** PM trả lời: "duyệt hết", cho báo cáo EM gần nhất. Báo cáo đó đưa một câu trả lời, "Chấp nhận WB-003 phần C", và nói danh sách WB-006 chưa cần trả lời (mã giữ nguyên, không cấp số ĐX mới; bản ghi đầy đủ ở "Approval record" của `docs/specs/WB-003.md`). Đã duyệt:
- **"Chấp nhận WB-003 phần C"**: phần C (3C-01 đến 3C-09) được chấp nhận tại commit `e5c68b7` (theo tiêu đề commit). `scripts/check.sh` xanh ở đó với 1056 test: 3A 33/33, 3B 27/27, 3C 8/8, mỗi nhóm CI có test đạt (báo cáo EM; kiến trúc sư không chạy). Các review của phần C và của đợt sửa không có phát hiện critical hay high; phần còn lại là hạn chế đã biết, ghi ở 08 §16.
- Theo cách đọc của EM, WB-003 được chấp nhận đủ: phần A và B ngày 2026-12-15, phần C ngày 2026-12-16. D-1, D-2 vẫn là sửa đổi duyệt ngày 2026-12-15, làm sau lần chấp nhận phần B.
- Chưa duyệt, còn mở: WB-006 "CI guard hardening" chưa mở, chưa có spec, chưa duyệt ("duyệt hết" không được đọc là duyệt ticket mà báo cáo nói để quyết sau; PM quyết sau, chưa cần trả lời). Còn mở như trước: T-10, Rust 1.88, Mac/SP-01 (hồ sơ `process` macOS cho `api-key`, duyệt lần 6), `readOnly` (duyệt lần 4), và phương án (a) cho hạn chế "admin organization ghim một user làm admin cuối" (mục 5 của `docs/specs/WB-003-tasks.md`). M1 còn mở: WB-004, WB-005 chưa có spec.

**Duyệt lần 10 (2026-12-16).** PM trả lời: "mở WB-004 và WB-005, các phần nhỏ còn mở làm theo đề xuất của em", cho báo cáo EM gần nhất. Báo cáo đó liệt kê các phần nhỏ còn mở, mỗi phần kèm câu trả lời nguyên văn; "theo đề xuất của em" duyệt đúng các câu trả lời đã đưa dưới đây (theo danh sách EM chuyển, kiến trúc sư không thấy báo cáo đó; mã giữ nguyên, không cấp số ĐX mới; bản ghi ở "Approval record" của `docs/specs/WB-003.md`):
- **Mở WB-004 và WB-005.** Hai ticket còn lại của M1 được mở; spec đang viết (`docs/specs/WB-004.md`, `docs/specs/WB-005.md`). Mở ticket không duyệt spec: PM duyệt từng spec ở Gate 1, riêng từng cái. Theo mục "Approval" của `docs/specs/WB-003.md`, PM-5 đến PM-8 sẽ được hỏi khi spec tương ứng được viết.
- **"Duyệt T-10: metric viết tay"**: metric của `wb-server` giữ dạng Prometheus text viết tay, không dùng crate `prometheus` (T-10 (c) thay mặc định (a) đã duyệt ở lần 5). Thêm crate khi có histogram (09 §7). Ghi ở `docs/specs/WB-003-tasks.md` mục 9 điểm 7.
- **"Rust 1.88: kiểm ở CI của WB-004"**: bằng chứng MSRV (`rust-version = "1.88"` của workspace; build với Rust 1.88) chuyển thành một job CI của WB-004. Mục này đã giao, không còn là câu hỏi cho PM; bằng chứng chưa có tới khi job đó xanh.
- **"readOnly: giữ đọc chặt"**: `filesystem.readOnly` của P-1 (b) (duyệt lần 4) theo đề xuất fail closed của kiến trúc sư: khi organization chưa đặt trần cho trường này, trần là `[]`. Cách hiểu của kiến trúc sư (không thuộc câu trả lời): khi đó snapshot chỉ có phần đọc hệ thống của hồ sơ, và đường dẫn chỉ đọc thêm cần admin cài đặt đặt `filesystem.readOnly` trong policy của organization (P-3 (b)). Ghi ở 08 §3 ("Trần của organization chưa đặt").
- Chưa duyệt, còn mở: phương án (a) cho hạn chế "admin organization ghim một user làm admin cuối" (mục 5 của `docs/specs/WB-003-tasks.md`; câu trả lời đã đưa "Duyệt phương án (a) admin cuối, làm sau" chưa được duyệt); WB-006 "CI guard hardening" (chưa mở, chưa có spec); Mac/SP-01 (hồ sơ `process` macOS cho `api-key`, cần API key thử, duyệt lần 6); S-10 mục mồi trên tài khoản macOS thử (ĐX-47). M1 còn mở: WB-003 đã chấp nhận đủ; WB-004, WB-005 chờ spec và Gate 1.

**Duyệt lần 11 (2026-12-16).** PM trả lời nguyên văn: "approve WB-004 và approve WB-005" (Gate 1 của hai ticket). Mỗi vế duyệt một spec với mọi mặc định khuyến nghị; không có câu trả lời nào đổi mặc định (mã giữ nguyên, không cấp số ĐX mới). Mã PM-8, PM-9, PM-10 có ở cả hai spec với nghĩa khác nhau, nên mỗi mục dưới đây ghi kèm tên ticket. Bản ghi đầy đủ ở "Approval record" của `docs/specs/WB-004.md`; bản ghi của WB-005 do kiến trúc sư của WB-005 viết trong spec đó.
- **WB-004** (container, compose, pipeline CI): WB-004 PM-6 (b): viết workflow và chứng minh cục bộ; phần C (chạy thật trên remote) là bước chấp nhận hoãn tới khi PM tạo remote, không ai tạo remote hay push. WB-004 PM-7 (a): danh sách giấy phép MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, Unicode-3.0, CC0-1.0; mỗi ngoại lệ quay lại PM từng mục. Lần chạy `cargo deny` đầu tiên (D-00, cùng ngày) không cần ngoại lệ nào cho crate Cargo, nên không có vòng hỏi ngoại lệ. WB-004 PM-8 (a): dùng Docker CLI, máy ảo Colima và compose có sẵn trên Mac của PM. WB-004 PM-9 (a): kỹ sư được cài ở cấp người dùng đúng sáu thứ: `cargo-deny`, `actionlint`, `shellcheck`, `buf`, `docker-buildx` và toolchain Rust 1.88.0; không cài gì khác, không `sudo`; bản ghim 1.99.0 của repo không đổi. WB-004 PM-10 (a): chấp nhận cơ sở giấy phép dữ liệu của danh sách mật khẩu cho M1, ghi ở `deploy/data-licences.md`, hỏi lại trước lần phát hành ra ngoài đầu tiên. T4-1 đến T4-13 theo mặc định: T4-1 image chạy Debian slim, stage build `rust` 1.99.0, tag kèm digest, cú pháp Dockerfile thường; T4-2 (a) script entrypoint dựng URL từ file secret; T4-3 image chỉ có `wb-server`; T4-4 (a) harness không có backend compose, nên không có 4B-25; T4-5 `actionlint` cộng 4B-20, không `act`; T4-6 script cụm Postgres trên cả Linux và macOS; T4-7 bảy job, chỉ action checkout ghim SHA; T4-8 advisory chặn, cấm `openssl`, `openssl-sys`, `native-tls`; T4-9 giữ test descriptor, quyết lại sau 4A-18; T4-10 khoá đầu vào, không hứa build giống từng bit; T4-11 chỉ cổng 8080, không secret khoá chủ hay khoá audit, không volume `wb-artifacts`; T4-12 (a) health check bằng `bash` và `/dev/tcp` trên `/readyz`; T4-13 (a) script check thứ hai, không đổi `scripts/check.sh`. Quyết định: ADR-0021 (image và đường đi của secret), ADR-0022 (dạng pipeline CI và chính sách phụ thuộc); chia task: `docs/specs/WB-004-tasks.md`.
- **WB-005** (web M1): WB-005 PM-5 (a) (màn hình đăng nhập, cây organization, workspace, project, quản lý thành viên, đăng xuất); WB-005 PM-8 (a) "máy Mac này" (phần chọn con còn mở: PM cài Firefox bản phát hành, hay chấp nhận Firefox của Playwright cho 5B-02); WB-005 PM-9 (a) giao diện chỉ tiếng Anh, một catalogue thông điệp; WB-005 PM-10 (a); WB-005 PM-11 (a); WB-005 PM-12 (a) kiểm Safari thật bằng tay; WB-005 PM-13 (a); WB-005 PM-14 (a): chỉ duyệt cơ chế file ngoại lệ, mỗi ngoại lệ cụ thể vẫn quay lại PM từng mục; WB-005 PM-15 (b), mặc định khi chỉ trả lời "approve" (không sao chép `packages/ui` cũ, file provenance ghi "not copied"); WB-005 PM-16 (a) (màn hình Users tối thiểu). T-W1 đến T-W17 theo mặc định: T-W1 npm workspaces; T-W2 Vite; T-W3 một dòng Node LTS ghim bằng `.nvmrc` (tech-researcher chọn); T-W4 `strict` cộng `noUncheckedIndexedAccess`; T-W5 `openapi-typescript` và `openapi-fetch` từ `openapi.json` đã commit; T-W6 TanStack Query; T-W7 React Router; T-W8 form gốc, không thư viện form; T-W9 Tailwind v4, font Inter tự phục vụ; T-W10 (a) thư mục `WB_WEB_DIR`; T-W11 CSP của 08 §11 cộng `nosniff`, `Referrer-Policy: no-referrer`, cache theo loại file, không source map; T-W12 (a) `globalSetup` của Playwright khởi động cụm và `wb-server`; T-W13 Chromium cho mọi test, ba engine cho 5A-28, 5A-34, 5A-62, Chrome thật cho 5A-63; T-W14 `mmdc`; T-W15 công cụ giấy phép đọc lockfile offline; T-W16 trace, video, HAR tắt mặc định; T-W17 các check JS chạy trong `scripts/check.sh`. Kiến trúc sư của WB-005 còn quyết chi tiết của T-W10, T-W11.
- Chưa duyệt, còn mở: phương án (a) cho hạn chế "admin organization ghim một user làm admin cuối" (mục 5 của `docs/specs/WB-003-tasks.md`); WB-006 "CI guard hardening" (chưa mở, chưa có spec); Mac/SP-01 (hồ sơ `process` macOS cho `api-key`, cần API key thử, duyệt lần 6); S-10 mục mồi trên tài khoản macOS thử (ĐX-47). Mới phát sinh từ lần duyệt này, sẽ hỏi PM khi có dữ liệu: cách lấy lại dung lượng đĩa của máy ảo Colima trước các đợt build của WB-005 (`docs/specs/WB-004-tasks.md` mục 9). M1 còn mở: WB-004 và WB-005 đã duyệt spec, chưa xây.

**Duyệt lần 12 (2026-12-16).** EM gửi PM các đề xuất, nguyên văn: (1) "4A-27: file secret 644 trong thư mục 700", (2) "cho phép build giảm debuginfo", (3) "WB-005 L-1: (a), L-2 lightningcss: ok, L-2 axe: ok, L-2 elkjs: ok, L-2 inter: ok". PM trả lời nguyên văn: "ok theo đề xuất của em và advisor đi". EM ánh xạ câu trả lời vào đúng ba đề xuất đó (mã giữ nguyên, không cấp số ĐX mới):
- **WB-004 4A-27**: file secret mode 644 trong thư mục `secrets/` mode 700 (Compose gắn file secret giữ chủ và mode của máy host, nên user không root trong container không đọc được file 600). Tiêu chí 4A-27 đổi chữ; ADR-0021 điểm 3 chốt phương án (b). Hệ quả bảo mật: trên máy chủ, file chỉ được bảo vệ bằng quyền thư mục 700; trong container, mọi tiến trình đọc được secret gắn vào nó, mỗi container chỉ gắn secret nó cần. Bản ghi ở "Approval record" của `docs/specs/WB-004.md`.
- **Build giảm debuginfo**: `CARGO_PROFILE_DEV_DEBUG=0`, `CARGO_PROFILE_TEST_DEBUG=0`, chỉ là biến môi trường (cục bộ và `env:` của workflow), không đổi file nào của repo; ngưỡng đĩa "gọn" thành mặc định của `docs/specs/WB-004-tasks.md` 1.1.
- **WB-005 L-1 (a); L-2: `lightningcss`, `axe`, `elkjs`, `inter` được chấp nhận** (bốn tên đó, không hơn); ghi vào `docs/specs/WB-005-tasks.md` theo câu trả lời EM chuyển cho WB-005.
- Cùng ngày, theo báo cáo EM (không thuộc câu trả lời trên): N-1 (a) của WB-005, Node 26.15.0 cài trong `~/.nvm`, alias mặc định không đổi.
- Đĩa (đo 2026-12-16): còn 14 GiB trống. Phần B của WB-004 cần giải phóng khoảng 10 GB trước, và file máy ảo Colima dự kiến lớn thêm khoảng 19 GB. **PM chưa duyệt xoá cache nào** (`~/.npm`, `~/Library/Caches`, kho pnpm), chưa duyệt bỏ ngưỡng đĩa, `docker builder prune` hay `colima delete`. Câu trả lời trên cũng không duyệt giấy phép nào ngoài bốn tên đã nêu.

**Tình trạng WB-004 phần A (2026-12-16, theo báo cáo EM; chỉ là sự thật, không phải PM duyệt).**
- `scripts/check.sh` chạy với build gọn đã đạt: 1056 test, 0 lỗi, CI-01 đến CI-12 xanh, `target/` đỉnh 3,86 GB.
- MSRV đạt (0,84 GB). Bản release 587 MiB.
- Q-01: 4A-01 đến 4A-32 đạt; 4A-33 (mới) chờ chạy lại phần kiểm tĩnh sau đợt sửa. D-09 đạt.
- Review bảo mật và review code không có lỗi critical hay high; mọi phát hiện đã sửa trong đợt sửa.
- Đợt sửa thêm hai tiêu chí chặt hơn vào spec đã duyệt: 4A-33 (gia cố container) và 4B-25 (không file setuid hay setgid; dùng lại mã 4B-25 vì tiêu chí có điều kiện cũ không tồn tại dưới T4-4 (a)). EM nêu hai tiêu chí này khi xin PM chấp nhận phần A và phần B.
- R-3 (URL trong môi trường tiến trình 1) được security-reviewer chấp nhận cho M1, kèm điều kiện (ADR-0021).
- Đĩa: với build gọn, phần A và phần B vừa đủ chỗ trên Mac (13 đến 19 GiB trống), nên không cần giải phóng 10 GB nữa. Rủi ro còn lại là máy ảo Colima (34 GB trống). Mọi điều "PM chưa duyệt" ở trên vẫn giữ nguyên.
- Tiếp theo: phần B (Q-02, W3) bắt đầu. Phần A chờ PM chấp nhận.

**Duyệt lần 13 (2026-12-16).** Các quyết định của PM trong đợt này, theo báo cáo EM cho kiến trúc sư; kiến trúc sư không nhận được câu trả lời nguyên văn của PM, nên EM bổ sung nguyên văn nếu có (mã giữ nguyên, không cấp số ĐX mới):
- **Ngưỡng đĩa 8 GiB.**
- **WB-004 phần A được chấp nhận.**
- **WB-005 L-2 `khroma`: ngoại lệ được chấp nhận.** Package không khai báo trường `license` trong lockfile, nhưng có file giấy phép MIT; chỉ ở phạm vi dev (qua `mermaid`, cho CI-15), không vào `dist`. Việc còn lại của EM: chuyển mục này từ `pending_pm` sang `exceptions` của `scripts/web/licence-policy.json`, kèm câu trả lời của PM.
- **WB-005 M-1 và M-2 (phát hiện của review bảo mật) được duyệt.** M-1: mọi response API chưa có `Cache-Control` nhận `Cache-Control: no-store` (một lớp ngoài cùng của router; response tĩnh giữ giá trị riêng; không đổi route, `openapi.json` hay C5); tiêu chí mới 5A-69, ADR-0024 điểm 4a, `docs/p0/08` §11. M-2: đăng xuất với kết quả khác 2xx hay 401 vẫn xoá UI và hiện trang đăng nhập, kèm thông báo "Sign-out did not reach the server. Your session may still be active. Try signing out again." và nút "Sign out again"; 5A-28 đổi chữ, tiêu chí mới 5A-70. WB-005 phần A thành 70 tiêu chí, tổng 74.
- **Commit**: WB-004 và WB-005 đợt W1 đến W3 đã được commit.
- Ghi theo review cùng đợt (không cần PM trả lời): cookie trên loopback đi tới mọi cổng của cùng host, và trần FIFO của `WebRoot::load`, ghi ở `docs/p0/08` §16; HSTS là việc của front TLS (`docs/p0/08` §11).

**Tình trạng WB-004 (2026-12-16, theo báo cáo EM; chỉ là sự thật, không phải PM duyệt).**
- 4A-33 đạt: chạy lại phần kiểm tĩnh, 54/54.
- 4B-25 đạt, và 4B-20 đạt trên Linux arm64 trong máy ảo Colima, ngày 2026-12-16; `scripts/check.sh` chạy trong container: 1056 test.
- Giới hạn của bằng chứng: đó không phải x86_64 và không phải một máy Linux thường, nên 4C-07 và điểm 8 của `docs/p0/10` §12 (security-reviewer ký cho M1) vẫn mở.
- Ghi nhận: 4B-04 không phát hiện được một `.dockerignore` hỏng; chỉ 4A-22 phát hiện được.

**Duyệt lần 13, bổ sung (2026-12-16): engine WebKit trên Linux.** Probe: Playwright Linux WebKit 27.2 (WebKitGTK) bỏ cookie `Secure` trên `http://127.0.0.1` và `http://localhost` (không lưu, không gửi; cookie không `Secure` đối chứng thì lưu và gửi). Chromium 156 và Firefox 157 trong cùng container Debian trixie arm64 giữ cookie; WebKit của Playwright trên macOS cũng giữ (W3b). PM chọn nguyên văn: "Bỏ qua có ghi rõ trên Linux (khuyến nghị)". Nghĩa là: sản phẩm không đổi (cookie vẫn `Secure`, ĐX-58); trên Linux project e2e `webkit` là NOT RUN có ghi tên, không bao giờ tính là đạt; macOS vẫn chạy nó; Safari thật vẫn là kiểm tay 5B-01. Ghi ở `docs/specs/WB-005.md` (ghi chú engine dưới 5A-62), `docs/specs/WB-005-tasks.md` 2.7, `docs/p0/08` §16, `deploy/README.md` (trình duyệt dựng trên WebKitGTK, ví dụ GNOME Web, không giữ được session qua HTTP thường; dùng HTTPS). 4B-20 chạy lại cùng ngày với phần web: phần Rust và mọi bước web xanh trừ `webkit`; Firefox chạy và đạt 5 test; lần 4B-20 PASS đầu tiên (trước khi có phần web) vẫn đứng cho phần Rust (`docs/specs/WB-004.md` dưới 4B-20). ĐX-58 chưa đóng: còn 5A-63 trên Chrome thật và 5B. (Kết quả cuối của 4B-20 ở lần 14.)

**Duyệt lần 14 (2026-12-17).** PM trả lời nguyên văn: "duyệt theo đề xuất của advisor". EM ánh xạ câu trả lời vào đúng ba việc (mã giữ nguyên, không cấp số ĐX mới):
- Chấp nhận WB-004 phần B.
- Chấp nhận WB-005 phần A.
- Commit cục bộ 12 file đang chờ.

Điều kiện: việc ghi nhận hai lần chấp nhận chỉ có hiệu lực khi một lần review bảo mật và review code cuối trên phần thay đổi chưa được review (nối CI, các sửa sau review, đợt sửa của WB-004) không có phát hiện critical hay high.

Câu trả lời này KHÔNG duyệt: push, tạo remote, đổi ngưỡng hay gate, xoá cache, 5B, phần C của WB-004, phương án (a) cho hạn chế "admin cuối", WB-006.

Sự thật đi kèm, theo báo cáo EM (không phải PM duyệt):
- 4B-20 PASS ngày 2026-12-17, toàn bộ `scripts/check.sh` gồm phần web, Linux arm64 trong Colima, 855 s, e2e 195/195 (chromium 190, firefox 5), `5A (web) 54/54`, ba dòng NOT RUN có tên (5A-63 và project `chrome` trên aarch64, project `webkit` trên Linux). Bản ghi đầy đủ và giới hạn ở `docs/specs/WB-004.md` dưới 4B-20.
- Giới hạn: kiểm image (4/4) và stack (23/23) chạy trước khi B-01 và M-1 của WB-005 đổi `wb-server`; chạy lại khi Mac còn 10 GiB trống (không hạ ngưỡng). 4B-20 chỉ chứng minh arm64 trong máy ảo; 4C-07 và điểm 8 của `docs/p0/10` §12 vẫn mở.
- WB-005 phần A: `scripts/check.sh` chưa từng thoát 0 trên Mac, vì 5 test e2e Firefox không khởi động được trong sandbox của agent. Firefox chỉ được chứng minh trong container Linux; Chrome và WebKit chỉ trên Mac. Nợ còn lại ghi ở "Approval record" của `docs/specs/WB-005.md`.

**Duyệt lần 15 (2026-12-17).** PM trả lời nguyên văn: "hỏi advisor quyết đi". Nghĩa là PM giao quyền quyết cho advisor (mã giữ nguyên, không cấp số ĐX mới). Advisor quyết ba việc:
- Có: thử Firefox ngoài sandbox của agent trên Mac.
- Có: chạy lại `image`, `stack` và `linux` của WB-004 trên Colima.
- Không mở ticket mới. Các bước tiếp theo của M1 chỉ là đề xuất, chờ PM.

Kết quả review cuối (theo báo cáo EM): review bảo mật và review code cuối không có phát hiện critical hay high. Các phát hiện medium đã sửa ở commit `9784d77`. Vì vậy điều kiện của lần 14 đã đạt, và hai lần chấp nhận (WB-004 phần B, WB-005 phần A) có hiệu lực.

Kết quả chạy lại trên Colima, 2026-12-17 (theo báo cáo EM; chỉ là sự thật):
- WB-004: `preflight` đạt; `image` 4/4; `stack` 24/24, gồm 4B-26 mới (superuser `postgres` qua TCP bị `pg_hba.conf` từ chối). 4B-20 đạt lại trong 932 s: 3A 33/33, 3B 27/27, 3C 8/8, 5A 11/11, mọi nhóm CI, vitest 372, `5A (web) 54/54`, e2e 199 đạt (chromium 193, firefox 6), quét 5A-64 đạt. Dòng NOT RUN: 5A-63 (chrome trên aarch64) và `webkit` trên Linux.
- Lần chạy này dùng `wb-server` đã có B-01 và M-1 của WB-005. Giới hạn "image và stack chạy trước B-01 và M-1" vì vậy đã đóng.
- Mục tay 1 và 2 chạy lại đạt. Mục tay 3 (không có FATAL lặp sau ít nhất 1 phút) và 4 (không có `EROFS`) không chạy lại lần này.
- Tiến trình PostgreSQL 14 của PM không bị đụng (mtime của file pid 1797471100, không đổi). File thưa `~/.colima` trên Mac lớn từ 10 lên 18 GB.
- Firefox trên Mac hỏng cả ngoài sandbox: Firefox 157 trên macOS 27.2.1 báo "Could not find profile folder". Firefox chỉ được chứng minh trên Linux, và `scripts/check.sh` chưa từng thoát 0 trên Mac vì lý do đó. Khoảng trống "trên Mac" của Definition of Done (WB-005) được chấp nhận theo ánh xạ của advisor; 5B (PM kiểm tay Firefox thật, `docs/specs/WB-005-5B-checklist.md`) sẽ đóng nó.
- Giới hạn còn lại: chỉ arm64 trong máy ảo; 4C-07 và điểm 8 của `docs/p0/10` §12 vẫn mở.

Nợ mang theo (ghi để không mất; chưa có ticket):
- Khoá ký apt của Google Chrome, hoặc ghim file `.deb`, trước lần push đầu tiên.
- CDN tải trình duyệt của Playwright: rủi ro đã chấp nhận.
- Mục tay 3 và 4 của WB-004 Q-02 chưa chạy lại trên `wb-server` hiện tại.
- WB-005 F-6 (chặn bấm hai lần viết ba lần) và F-9 (`/favicon.ico` trả `index.html`, không 404).
- WB-005 L-2: proxy dev của Vite chỉ được typecheck, chưa chạy.
- Test `t5a69` và `t5a10` chưa từng được cho thấy đỏ khi bỏ thay đổi chúng bảo vệ.

Câu trả lời này KHÔNG duyệt: push, tạo remote, đổi ngưỡng hay gate, xoá cache, phần C của WB-004, ticket mới, WB-006.

**Duyệt lần 16 (2026-12-17).** PM trả lời nguyên văn: "theo đề xuất của advisor đi, không cần hỏi anh quyết nữa". EM ánh xạ câu trả lời theo quyết định của advisor (mã giữ nguyên, không cấp số ĐX mới).

Câu trả lời này DUYỆT:
- Chọn giữa các phương án đã đưa PM trước đó. Phương án mới hay phạm vi mới vẫn phải hỏi PM.
- Commit cục bộ.
- Mở WB-007 "nợ M1". Nội dung chỉ gồm:
  - ghim khoá ký apt của Google Chrome theo fingerprint;
  - cho thấy `t5a69` và `t5a10` đỏ khi bỏ thay đổi chúng bảo vệ;
  - F-6: một hàm chặn bấm hai lần dùng chung;
  - F-9: `/favicon.ico` trả 404;
  - chạy thật proxy dev của Vite một lần;
  - mục tay 3 và 4 của WB-004 Q-02;
  - phần B tuỳ chọn: bản build web trong image.
- EM tự duyệt spec WB-007, nhưng chỉ khi spec giữ đúng danh sách nợ đó. Spec có thêm phạm vi thì phải về PM.
- Chuẩn bị 5B (`docs/specs/WB-005-5B-checklist.md`).

Câu trả lời này KHÔNG duyệt:
- Push hay tạo remote. Phần C của WB-004 chờ PM tạo và đặt tên remote.
- Đổi ngưỡng hay gate. Xoá cache.
- WB-006. Phương án (a) cho hạn chế "admin cuối". Mọi phạm vi mới.
- Tuyên bố đóng M1: CI hosted và chữ ký điểm 8 của `docs/p0/10` §12 vẫn mở.
- Bản thân 5B: cần tay PM. EM khởi động demo khi PM đã cài Firefox bản phát hành.

**Duyệt lần 17 (2026-12-18 và 2026-12-22).** PM trả lời nguyên văn: "làm phần B của WB-007" (2026-12-18), rồi "commit wb-007 phần B" (2026-12-22), sau khi EM báo `image` 7/7, `stack` 31/31, kiểm tĩnh 70/70.

- DUYỆT: đưa bản build web vào image và phục vụ từ stack compose (ADR-0025); commit cục bộ phần này.
- EM đã nêu với PM và PM không phản đối, nhưng cũng chưa xác nhận: câu "Network: pulls from Docker Hub by tag and digest only" (WB-004-tasks 2.17) được hiểu là chỉ nói về kéo image. PM vẫn có thể bác.
- KHÔNG duyệt: push, tạo remote, đổi ngưỡng đĩa, đóng M1.
**Duyệt lần 18 (2026-12-22): WB-005 phần B (5B).** Trước khi chạy, PM trả lời nguyên văn: "em dùng agent desktop tự làm đi" (2026-12-18), rồi "đã bật remote automation" (2026-12-22).
- Nghĩa là: EM chạy phần Safari của 5B thay PM. Khác với PM-12 (a) (PM kiểm bằng tay). `agent-desktop` không gõ được vào trang trong Safari, nên EM chuyển sang `safaridriver`; PM bật "Allow remote automation" cho việc này.
- Kết quả: 5B-01 giữ cookie trên cả hai địa chỉ; các bước 5B-03 đều xong; 5B-02 chưa chạy trên Firefox bản phát hành. Chi tiết ở `docs/specs/WB-005-tasks.md` mục 7 và ADR-0010.
- PM chọn trong hộp thoại, nguyên văn: "Chấp nhận và commit (Recommended)" cho kết quả Safari, sau khi EM nêu rõ là cửa sổ tự động, không phải PM kiểm tay, và không có ảnh chụp mục cookie; "Bỏ Firefox trên Mac (Recommended)"; "Đã tắt" cho "Allow remote automation" của Safari.
- DUYỆT: kết quả 5B-01 và 5B-03; Firefox 157 của Playwright trên Linux đứng thay cho 5B-02; commit cục bộ phần tài liệu này.
- Hệ quả: 5B không đóng khoảng trống "Firefox trên Mac" như lần 15 dự kiến; `scripts/check.sh` vẫn chưa thoát 0 trên Mac này.
- KHÔNG duyệt: push, tạo remote, đóng ĐX-58 (còn WKWebView), đóng M1.

**Duyệt lần 19 (2026-12-22).** PM trả lời nguyên văn: "ok theo advisor", sau khi EM đưa hai lựa chọn: làm WB-004 phần C (PM tạo remote private và cho phép push), hoặc "hoãn phần C, chuẩn bị M2". Advisor chọn phương án thứ hai, vì phần C cần chính PM tạo remote và cho phép push.
- DUYỆT: hoãn WB-004 phần C; mở ticket WB-008 cho mốc M2 và viết spec tới Gate 1.
- KHÔNG duyệt: push, tạo remote, đóng M0 hay M1, thiết kế hay xây bất cứ phần nào của M2, WB-006, đổi gate.
- M1 vẫn mở: còn WB-004 phần C và chữ ký security-reviewer cho điểm 8 của `docs/p0/10` §12 (cần 4C-07).

**Duyệt lần 20 (2026-12-22).** PM trả lời nguyên văn: "ok cho phép", rồi chọn trong hộp thoại: "EM tạo hakienit/agentic-workbench" và "Giữ nguyên (Recommended)" (email tác giả trong lịch sử commit).
- DUYỆT: EM tạo kho private `hakienit/agentic-workbench` và push `main`; bắt đầu WB-004 phần C. Thay phần "hoãn phần C" của lần 19; ticket WB-008 vẫn tiếp tục tới Gate 1.
- Đã làm: trước khi push, EM quét toàn bộ lịch sử (không thấy khoá, token hay email cá nhân ngoài email tác giả); kho được xác nhận là private và trống; `main` tại `29400f5` đã lên.
- KHÔNG duyệt: đổi kho sang public, thêm người, viết lại lịch sử, đóng M0 hay M1, xây M2.

**Duyệt lần 21 (2026-12-22): WB-008 (M2).** PM trả lời nguyên văn: "approve WB-008, điểm 4: làm màn hình luôn".
- DUYỆT: spec WB-008 với mọi phương án khuyến nghị (PM-17 (a), PM-18 (a), PM-19 (a), PM-21 (a)), trừ PM-20. PM-20 là (b): thêm phần E, màn hình node trên web (danh sách, tạo mã đăng ký, kích hoạt, vô hiệu).
- Hệ quả: được thiết kế và xây M2; chạy lại SP-03 một lần trên runner Linux của GitHub (WB-002 B-04, chỉ cho SP-03). M2 chỉ đóng sau khi M0 và M1 đóng.
- KHÔNG duyệt: đóng M0, M1 hay M2; phạm vi ngoài spec.

**Duyệt lần 22 (2026-12-22): WB-008 PM-22.** PM trả lời nguyên văn: "PM-22: (a), thêm nút mở khoá máy".
- DUYỆT: thêm nút "Enable" có hỏi xác nhận vào màn hình node (phần E, bước E2). Đăng ký lại máy vẫn không có trên màn hình.

**Duyệt lần 23 (2026-12-22): ba điểm của thiết kế WB-008.** EM hỏi ba điểm, câu trả lời gợi ý là "M2: đồng ý cả 3"; PM trả lời nguyên văn: "cả 3".
- DUYỆT (1), gồm Q-2 (a): máy bị hệ thống tự khoá (dùng lại chứng chỉ, trùng phiên) chỉ mở lại được sau khi đăng ký lại; màn hình ghi rõ lý do. Máy do người khoá vẫn mở bằng nút "Enable".
- DUYỆT (2), Q-1 (a): làm phần D (spool, không mất dữ liệu khi đứt mạng) trong M2; 8C-26 nghiệm thu cùng phần D. Tới M4 mới có dữ liệu thật, trước đó kiểm bằng dữ liệu thử.
- DUYỆT (3), Q-3 (a): ADR-0027, chờ một nhịp heartbeat (mặc định 15 giây) trước khi coi là trùng danh tính, kèm các chốt chặn security-reviewer yêu cầu. Sửa ADR-0017 điểm 4.
- KHÔNG duyệt: commit, push, nghiệm thu WB-003 D-3; đóng M1.

**Duyệt lần 24 (2026-12-22): WB-003 D-3 và WebKit trên Linux.** EM hỏi hai việc (nghiệm thu, commit và push D-3 cùng thiết kế M2; bật lại WebKit trong bài kiểm Linux); PM trả lời nguyên văn: "ok". Sau đó PM viết: "xong macOS thì commit và push WebKit Linux".
- DUYỆT: nghiệm thu WB-003 D-3; commit và push D-3 (`d7ea181`), thiết kế WB-008 (`cee25e9`) và WebKit trên Linux (`98c95aa`) lên `main`. Quyết định 2026-12-16 bỏ WebKit trên Linux hết hiệu lực.

**Duyệt lần 25 (2026-12-22): làm nốt WB-004 phần C.** PM trả lời nguyên văn: "ok", sau khi EM xin chạy lại Linux hai lần, mở một pull request thử có lỗi định dạng rồi đóng, và xoá hai nhánh thử của EM.
- Đã làm: 4C-02 và 4C-09 đạt; pull request đã đóng, không gộp; kho chỉ còn nhánh `main`.

**Duyệt lần 26 (2026-12-22): đóng M1 và ba việc của M2.** EM hỏi bốn việc; PM trả lời nguyên văn: "duyet ca 4".
- DUYỆT (1): nghiệm thu WB-004 phần C (4C-01 đến 4C-09) và **đóng M1**. Security-reviewer đã ký trước đó trên `98c95aa`, kèm hai điều kiện cho việc sau này (`docs/p0/10` §5, dòng M1).
- DUYỆT (2): thêm hai tiêu chí bảo mật vào phần A của WB-008: URL cơ sở dữ liệu đọc từ file; `serve` từ chối role Postgres có quyền quá lớn.
- DUYỆT (3): chủ của một node cá nhân vẫn thấy node đó khi không còn là thành viên của tổ chức, để tự vô hiệu máy của mình; không tạo được mã đăng ký lại. Sửa câu chữ của 8A-25.
- DUYỆT (4): đẩy mã phần A của WB-008 lên một nhánh thử trong kho private và mở pull request nháp để chạy CI, trước khi nghiệm thu; không gộp vào `main`.
- KHÔNG duyệt: nghiệm thu phần A của WB-008; push mã M2 lên `main`; đóng M0 hay M2.

**Duyệt lần 27 (2026-12-23): WB-008 phần A và bốn tiêu chí mới.** EM hỏi hai việc; PM trả lời nguyên văn: "duyệt cả 2".
- DUYỆT (1): nghiệm thu phần A của WB-008 (8A-01 đến 8A-38, gồm 8A-31 đến 8A-38 thêm sau Gate 1); commit và push lên `main`; đóng pull request nháp số 2 và xoá nhánh thử. EM đã nêu rõ hai điểm chưa kiểm thật: 8A-35 với tài khoản root (chỉ có bài đơn vị) và giới hạn 30 giây cho kết nối không có chứng chỉ (chưa có bài kiểm).
- DUYỆT (2): thêm 8B-16, 8B-17, 8B-18 và 8C-33. Giới hạn 32 kết nối mỗi địa chỉ là một cài đặt chỉnh được, mặc định 32.
- Hệ quả: bắt đầu xây phần B.
- KHÔNG duyệt: nghiệm thu hay push mã của phần B trở đi; đóng M0 hay M2.

**Duyệt lần 28 (2026-12-23): nhánh thử cho phần B của WB-008.** EM xin phép trước; PM trả lời nguyên văn: "ok cho phép, hỏi thêm ý kiến advisor".
- DUYỆT: đẩy mã phần B lên một nhánh thử trong kho private và mở pull request nháp để chạy CI; không gộp vào `main`.
- Advisor đồng ý, và khuyên: chốt cây mã trước lượt kiểm chung, đọc trước bước chạy bằng root, quét lại khoá và email trước khi đẩy.
- KHÔNG duyệt: nghiệm thu phần B; push mã phần B lên `main`; đóng M0 hay M2.

**Duyệt lần 29 (2026-12-23): nghiệm thu phần B của WB-008.** EM gửi kết quả và các giới hạn; PM trả lời nguyên văn: "chấp nhận phần B".
- DUYỆT: nghiệm thu phần B của WB-008 (8B-01 đến 8B-18); commit và push lên `main`; đóng pull request nháp số 3 và xoá nhánh thử.
- EM đã nêu rõ trước khi PM trả lời: chưa phát hiện được hai bản sao của một máy cho tới khi xong phần C, nên chưa phát hành và chưa chạy thật; phải có giới hạn thời gian cho việc với cơ sở dữ liệu trước khi chạy hosted hoặc đặt cơ sở dữ liệu ở máy khác; chưa có ticket cài daemon thành dịch vụ.
- Hệ quả: bắt đầu phần C.
- KHÔNG duyệt: nghiệm thu hay push mã của phần C trở đi; phát hành; đóng M0 hay M2.

**Duyệt lần 30 (2026-12-23): ngoại lệ hẹp cho ba tiêu chí của phần C, WB-008.** EM nêu hai lựa chọn và khuyên chọn ngoại lệ; PM trả lời nguyên văn: "đồng ý ngoại lệ".
- DUYỆT: 8C-20, 8C-21 và 8C-29 có một ngoại lệ. Chứng chỉ cũ đến từ chính lần chạy đó của daemon (cùng boot id), trên kết nối mở trước khi chứng chỉ mới được dùng lần đầu, thì bị từ chối và node không bị vô hiệu. Lý do: kẻ ở trên đường mạng có thể giữ lại gói tin cũ của một máy lành rồi thả ra sau khi máy gia hạn.
- Điều kiện của security-reviewer: trả lời `unavailable`, ghi audit và đóng kết nối, để lần kết nối sau của kẻ trộm thật vẫn làm node bị vô hiệu.
- KHÔNG duyệt: nghiệm thu hay push mã của phần C; phát hành; đóng M0 hay M2.

**Duyệt lần 31 (2026-12-23): nhánh thử cho phần C của WB-008.** EM xin phép trước; PM trả lời nguyên văn: "cho phép nhánh thử phần C".
- DUYỆT: đẩy phần C lên một nhánh thử trong kho riêng và mở pull request nháp, để CI chạy trên Linux và macOS.
- EM đã báo trong cùng tin: ADR-0027 có thêm một quy tắc (lời chào đến muộn trên kết nối cũ hơn thì bị từ chối, không đánh dấu phiên đang sống), và PM có thể bảo bỏ.
- KHÔNG duyệt: nghiệm thu phần C; gộp vào `main`; phát hành; đóng M0 hay M2.

**Duyệt lần 32 (2026-12-23): nghiệm thu phần C của WB-008.** EM gửi kết quả và các giới hạn; PM trả lời nguyên văn: "chấp nhận phần C".
- DUYỆT: nghiệm thu phần C của WB-008 (8C-01 đến 8C-33, trừ 8C-26 nghiệm thu cùng phần D); commit và push lên `main`; đóng pull request nháp số 4 và xoá nhánh thử.
- EM đã nêu rõ trước khi PM trả lời: quy tắc thêm vào ADR-0027 (điểm thứ năm) nằm trong bản này; chưa thử với chứng chỉ dài 7 ngày; vẫn có thể vô hiệu nhầm khi daemon khởi động lại đúng lúc mạng đứt; kẻ trộm có thể chưa bị phát hiện nếu daemon thật tắt tới khi chứng chỉ hết hạn hoặc nối lại chậm ngay sau khi gia hạn; chưa chạy hosted trước khi xong ba việc đã ghi.
- Hệ quả: bắt đầu phần D.
- KHÔNG duyệt: nghiệm thu hay push mã của phần D trở đi; phát hành; đóng M0 hay M2.

**Duyệt lần 33 (2026-12-24): quota stream boot không khoá kết nối, WB-008 phần D.** EM nêu hai lựa chọn và khuyên chọn bỏ khoá; PM trả lời nguyên văn: "đồng ý bỏ khoá một giờ".
- DUYỆT: sửa ADR-0015 điểm 9. Quota 20 stream boot mới mỗi giờ không bao giờ từ chối `Hello`; nó chỉ áp ở batch, bằng `Rejected (stream_quota)`, và dữ liệu chờ trong spool của máy. Chỉ trần placeholder còn từ chối `Hello`, và chỉ khi node không có phiên mở.
- Lý do: khoá kết nối giúp kẻ giữ bản sao chứng chỉ chặn máy thật, nên bản sao không bị phát hiện.
- KHÔNG duyệt: nghiệm thu, commit hay push mã của phần D, kể cả lên nhánh thử; phát hành; đóng M0 hay M2.

**Duyệt lần 34 (2026-12-24): nhánh thử cho phần D của WB-008.** EM xin phép trước; PM trả lời nguyên văn: "cho phép nhánh thử phần D".
- DUYỆT: đẩy phần D lên một nhánh thử trong kho riêng, kèm pull request nháp, để chạy CI Linux và macOS.
- KHÔNG duyệt: nghiệm thu phần D; commit lên `main`; phát hành; đóng M0 hay M2.

**Duyệt lần 35 (2026-12-24): mở kho public và đổi email tác giả.** GitHub không chạy việc nào cho nhánh thử phần D vì thanh toán lỗi hoặc hết hạn mức. PM trả lời nguyên văn: "public repo đi", rồi, sau khi EM nêu những gì sẽ lộ: "đổi hết author, sao lại […], dùng email github của anh chứ, đổi local git của repo luôn".
- DUYỆT: viết lại lịch sử, chỉ đổi email tác giả của mọi commit sang địa chỉ ẩn của GitHub; đổi cấu hình git của riêng kho này; kho `hakienit/agentic-workbench` là public.
- Cách làm: pull request cũ giữ commit cũ và không xoá được, nên kho cũ đổi tên thành `agentic-workbench-private`, vẫn private; kho public được tạo mới. Mã commit trong các mục "results" của phần B và C, và số của pull request 1 đến 5, thuộc kho cũ.
- KHÔNG duyệt: nghiệm thu phần D; commit phần D lên `main`; thêm người; phát hành; đóng M0 hay M2. Kho chưa có giấy phép: PM chưa quyết định.

**Duyệt lần 36 (2026-12-24): nghiệm thu phần D của WB-008 và kế hoạch tiếp theo.** EM gửi kết quả, các giới hạn và kế hoạch năm bước; PM trả lời nguyên văn: "chấp nhận phần D và duyệt kế hoạch".
- DUYỆT: nghiệm thu phần D của WB-008 (8D-01 đến 8D-11, và 8C-26); commit và push lên `main`; đóng pull request nháp và xoá nhánh thử.
- DUYỆT kế hoạch: (1) đóng phần D; (2) màn hình quản lý máy, E1 rồi E2; (3) viết đặc tả M3 song song với E1; (4) viết đặc tả ticket trả nợ trước M3: cài daemon thành dịch vụ, giới hạn thời gian cơ sở dữ liệu, lệnh khẩn cấp xoá bí mật bị lọt; (5) lập danh sách những gì cần PM cấp để đóng M0.
- EM đã nêu rõ trước khi PM trả lời: chưa chứng minh được dữ liệu còn nguyên khi mất điện; sự kiện thật từ M3 phải che bí mật trước khi ghi ra đĩa; trước M4 còn hai lỗ hổng phải xử lý (khoá placeholder lặp lại, PH-04).
- KHÔNG duyệt: viết mã của M3 và của ticket trả nợ (chờ PM duyệt đặc tả); nghiệm thu E1, E2; phát hành; đóng M0 hay M2.

**Duyệt lần 37 (2026-12-24): đặc tả WB-009 và WB-010, nhánh thử E1.** EM nêu hai câu trả lời "cho phép nhánh thử E1" và "duyệt hết theo đề xuất"; PM trả lời nguyên văn: "cả 2".
- DUYỆT: đặc tả WB-009 và mọi lựa chọn được khuyên: PM-1 (a), PM-2 (a), PM-3 (a), PM-4 (b), PM-5 (a), PM-6 (a), PM-7 (a). PM-7 (a) sửa D-16: dấu vết sau khi xoá không giữ hash của nội dung đã xoá.
- DUYỆT: đặc tả WB-010 và mọi lựa chọn được khuyên, 10-PM-1 đến 10-PM-7 đều (a). Lần chạy Claude thật (phần E) cần PM cấp API key riêng, trần 10 USD, tới lúc đó mới xin.
- DUYỆT: đẩy một nhánh thử của spike SP-08 lên kho public để chạy trên runner Ubuntu 24.04 của GitHub.
- DUYỆT: bật bảo vệ kho public: quét bí mật, chặn push có bí mật, chặn ghi đè và xoá `main`, kênh báo lỗi bảo mật riêng, duyệt tay trước khi chạy CI cho mã của người ngoài.
- DUYỆT: commit tài liệu lên `main`; đẩy phần E1 của WB-008 lên một nhánh thử kèm pull request nháp.
- KHÔNG duyệt: nghiệm thu E1; commit mã của E1 lên `main`; nghiệm thu phần nào của WB-009 và WB-010; phát hành; đóng M0 hay M2.

**Duyệt lần 38 (2026-12-24): cách tính thời gian chờ của 9A-07, WB-009 phần A.** Kiến trúc sư cho rằng launchd tính 10 giây từ lần khởi động trước, không phải từ lúc daemon tắt; EM khuyên chấp nhận. PM trả lời nguyên văn: "đồng ý 9A-07 tính từ lần khởi động".
- DUYỆT: trên macOS, thời gian chờ được đo từ lần khởi động này tới lần khởi động sau. Daemon đã chạy lâu mà bị tắt đột ngột thì được bật lại ngay; vòng lặp khởi động lại liên tục vẫn bị chặn. Linux (9A-06) không đổi.

**Duyệt lần 39 (2026-12-24): nhánh thử WB-009, file AppArmor, B-06.** EM nêu ba câu trả lời "cho phép nhánh thử WB-009", "đồng ý cài file AppArmor" và "đồng ý B-06 trên GitHub", đều khuyên chấp nhận; PM trả lời nguyên văn: "cả 3".
- DUYỆT: đẩy WB-009 lên một nhánh thử kèm pull request nháp, dùng chung cho cả ba phần A, B, C của ticket.
- DUYỆT: ADR-0029 điểm 4. Mỗi máy Ubuntu 24.04 cần quản trị viên cài một lần một file AppArmor nhỏ cho `wb-daemon`. Không cài thì máy đó chỉ chạy agent trong container, hoặc không nhận việc của agent. Các điểm kỹ thuật còn lại của ADR-0029 chờ security-reviewer.
- DUYỆT: máy Linux của GitHub được tính là máy chứng minh cho WB-002 B-06. EM còn phải đối chiếu A-01 đến A-42.
- KHÔNG duyệt: nghiệm thu E1; nghiệm thu phần nào của WB-009; commit mã của E1 hay WB-009 lên `main`; đóng M0.

**Duyệt lần 40 (2026-12-24): nghiệm thu E1, chuyển B-01 và B-03.** EM trình kết quả E1 (WB-008, danh sách node và tạo mã đăng ký) kèm giới hạn, và khuyên chuyển phần còn mở của B-01 và B-03 sang M3; PM trả lời nguyên văn: "chấp nhận E1, chuyển B-01 và B-03 sang M3".
- DUYỆT: nghiệm thu bước E1 của WB-008; commit E1 và tài liệu đi kèm lên `main`, push; bắt đầu bước E2.
- DUYỆT: phần còn mở của WB-002 B-01 và B-03 không giữ M0 nữa. Chúng chạy trước phần E của WB-010, khi PM cấp tài khoản thử, máy macOS bỏ đi được, máy Linux và API key thử.
- KHÔNG duyệt: đóng M0 (còn B-07, EM đối chiếu cuối rồi xin riêng); nghiệm thu WB-009; commit mã WB-009 lên `main`; phát hành.

**Duyệt lần 41 (2026-12-24): nghiệm thu WB-009, nhánh thử E2.** EM trình kết quả và giới hạn của cả ba phần WB-009, nêu hai câu trả lời "chấp nhận WB-009" và "cho phép nhánh thử E2"; PM trả lời nguyên văn: "cả 2".
- DUYỆT: nghiệm thu WB-009 phần A, B, C; commit lên `main` và push. Sau đó EM đối chiếu lại WB-002 B-06 trên lượt chạy của `main`.
- DUYỆT: đẩy bước E2 của WB-008 lên một nhánh thử kèm pull request nháp, khi kiểm trên máy đã xanh.
- KHÔNG duyệt: nghiệm thu E2; commit mã E2 hay mã WB-010 lên `main`; push mã WB-010; đóng M0; phát hành.

**Duyệt lần 42 (2026-12-24): đóng M0, tiêu chí cấm thư mục, giới hạn lệnh cho agent con.** EM nêu ba câu trả lời "thêm ba tiêu chí cấm thư mục", "đồng ý bỏ giới hạn lệnh cho agent con" và "đóng M0", đều khuyên đồng ý; PM trả lời nguyên văn: "cả 3".
- DUYỆT: đóng M0, chấp nhận bốn điểm: phần còn lại của B-01 và B-03 làm trong M3, B-02 chưa làm; R3 vẫn là rủi ro đã biết; bài thử luật `Ask` rộng chạy trước phần E của WB-010; token chỉ báo theo từng execution (R4 đã xảy ra).
- DUYỆT: thêm 10C-19, 10C-20, 10C-21 vào WB-010 (tổng 71 tiêu chí).
- DUYỆT: khi subagent đã bắt đầu, lời gọi delegate chỉ chịu giới hạn của cả lần chạy; tool bên trong subagent vẫn có giới hạn riêng. Thu hẹp ĐX-61 (D-15). EM đã nêu cái giá: subagent treo hoặc tốn token tới hết giờ của lần chạy, mặc định 1 giờ, chưa có trần số subagent.
- EM sẽ trình trước phần E: trần chi tiêu mỗi lần chạy và trần số subagent.
- KHÔNG duyệt: nghiệm thu E2; đóng M2; commit hay push mã WB-010; phát hành.

**Duyệt lần 43 (2026-12-24): nghiệm thu E2, nhánh thử WB-010 phần A.** EM trình kết quả và giới hạn của bước E2, nêu hai câu trả lời "chấp nhận E2" và "cho phép nhánh thử WB-010 phần A"; PM trả lời nguyên văn: "cả 2".
- DUYỆT: nghiệm thu bước E2 của WB-008; commit E2 lên `main` và push cùng tài liệu đóng M0. Sau đó EM đối chiếu rồi xin PM đóng M2 riêng.
- DUYỆT: đẩy phần A của WB-010 lên một nhánh thử kèm pull request nháp, chỉ khi lượt kiểm trên máy đã xanh. Chỉ dùng agent giả, không Claude thật, không API key.
- KHÔNG duyệt: nghiệm thu WB-010 phần A; commit mã WB-010 lên `main`; đóng M2; phát hành.

**Duyệt lần 44 (2026-12-24): đóng M2.** EM trình kết quả đối chiếu, các bước hoãn và giới hạn; PM trả lời nguyên văn: "đóng m2".
- DUYỆT: đóng M2 theo PM-17 (a). AC-02 chứng minh từng bước, chạy trọn ở M4; mười bước hoãn sang M3 đến M5 vẫn là "chưa chạy".
- Điều kiện còn lại: khoá lặp do bản sao khoá và PH-04 phải được giải quyết, hoặc trình lại PM, trước khi M4 giao việc cho node.
- KHÔNG duyệt: phát hành; dùng hosted cho khách; nghiệm thu WB-010 phần A; commit mã WB-010 lên `main`.

**Duyệt lần 45 (2026-12-24): nghiệm thu WB-010 phần A.** EM trình kết quả và giới hạn, nêu câu trả lời "chấp nhận WB-010 phần A"; PM trả lời nguyên văn: "chấp nhận WB-010 phần A".
- DUYỆT: nghiệm thu WB-010 phần A; commit lên `main` và push cùng tài liệu đóng M2; bắt đầu phần B theo spec đã duyệt.
- KHÔNG duyệt: nhánh thử hay nghiệm thu phần B; chạy Claude CLI thật; dùng API key; phát hành.

**Duyệt lần 46 (2026-12-24): uỷ quyền các cổng thường lệ.** PM viết nguyên văn: "ko cần chờ anh nữa, alway-on agentic hỏi advisor thay".
- EM hiểu là: EM không chờ PM ở các cổng thường lệ mà hỏi advisor rồi làm: nhánh thử; nghiệm thu một phần của spec đã duyệt; commit và push phần đã nghiệm thu lên `main`; lựa chọn đã có phương án khuyên dùng. Mỗi quyết định ghi dưới nhãn "Quyết định thay PM (advisor)" để PM xem lại và đảo được.
- Ngoại lệ do EM đặt, vẫn trình PM: API key, tài khoản thử, trần chi tiêu và mọi lần chạy Claude thật (phần E của WB-010); phát hành, giấy phép, bản hosted, thêm người, remote mới, viết lại lịch sử; việc trên máy của PM; hai mục của lần 44 trước khi M4 giao việc; lỗi mức cao chưa sửa, bỏ một biện pháp bảo mật, hay làm yếu tiêu chí đã duyệt.
- Trước khi nghiệm thu thay: kết quả đã ghi trong spec, cả Linux và macOS đã chạy thật trên đúng cây mã, và security-reviewer đã đọc vòng sửa cuối.

**Quyết định thay PM (advisor) 1 (2026-12-24): bằng chứng của 10B-12.** Tiêu chí trong `WB-010.md` giữ nguyên. Chỉ đổi phép đối chứng của bài kiểm trong `WB-010-tasks.md`.
- Trước: "the flood ends when room is made".
- Sau: cùng lượng dữ liệu với trần lớn chạy tới hết, đúng số thứ tự cuối; ở trần nhỏ, khi worker bị chặn đã bị dừng, các event daemon còn giữ nối tiếp trong spool không có lỗ hổng.
- Phần không chứng minh được ở M3: "worker còn sống, đang bị chặn, chạy tiếp khi có chỗ". Ghi là CHƯA CHẠY, tới M4; ở M3 chỉ có bài kiểm nhỏ của B-03 với spool và pipe thật.

**Quyết định thay PM (advisor) 2 (2026-12-24): nhánh thử sớm cho phần B của WB-010.** Đẩy cây hiện tại lên một nhánh thử có pull request nháp để mã Linux được biên dịch và chạy lần đầu, trong khi kỹ sư còn sửa bài kiểm.
- Đây chỉ là lần chạy sơ bộ, không phải bằng chứng nghiệm thu: cây còn thay đổi. Trước khi nghiệm thu phải chạy lại đủ các job trên cây cuối cùng.
- Không đưa vào nhánh: ghi chú bàn giao, workflow SP-08, mã spike.

**Quyết định thay PM (advisor) 3 (2026-12-25): một dòng `unsafe` trong daemon và một dòng trong worker.** Dòng này chỉ đánh dấu các descriptor được thừa hưởng để chúng không lọt sang tiến trình con. Không có hàm an toàn nào nhận số descriptor thô. Cả hai crate cấm `unsafe` ở mọi chỗ khác.

**Quyết định thay PM (advisor) 4 (2026-12-25): các lựa chọn của phần C (`WB-010-tasks-c.md` mục 12).** Chọn phương án (a) cho cả tám điểm, kèm điều kiện của security-reviewer. Hai điểm PM cần biết:
- Điểm 5: địa chỉ loopback, link-local và metadata luôn bị từ chối, chặt hơn 08 §3.
- Điểm 6 (chép nguyên thư mục, không chạy git) chỉ áp dụng cho phần C. Cách loại các file git bỏ qua như `.env` do PM quyết, trước phần E và trước khi M4 giao việc.

**Quyết định thay PM (advisor) 5 (2026-12-25): chấp nhận phần B của WB-010.** Bằng chứng ở `WB-010.md`, mục "Part B, results": chín job xanh trên cây cuối, 18/18 tiêu chí trên Linux và macOS, security-reviewer và code-reviewer chấp nhận bản cuối.
- NOT RUN: một ý của 10B-12, tới hạn ở M4.
- PM có thể đảo quyết định này. Mã chưa chạy worker nào ngoài bài kiểm.

**Duyệt lần 47 (PM, 2026-12-25): giới hạn của phần C của WB-010.** PM trả lời "đồng ý giới hạn phần C". Các điểm nằm ở `WB-010.md`, mục "Part C, results", "For the PM".
- Chấp nhận: P2, P3, P4, P6, P8, P9, P10, và việc xác nhận của chủ máy chỉ giới hạn thư mục, không giới hạn host hay shell.
- Vẫn là việc phải làm: P1 (người giao việc là chủ của node) trước khi M4 giao việc; P7 (đọc ClientHello, SEC-08) trước khi đóng M4.
- Chưa quyết: P5, file mà git bỏ qua như `.env`. Hạn là trước phần E và trước khi M4 giao việc.

**Quyết định thay PM (advisor) 6 (2026-12-25): chấp nhận phần C của WB-010.** Bằng chứng ở `WB-010.md`, mục "Part C, results": mười job xanh trên cây dành cho `main` (run 51695348171), 21/21 tiêu chí trên Linux, security-reviewer và code-reviewer chấp nhận bản cuối.
- NOT RUN: thử phá mã trên Linux, aarch64, máy Linux thường, CLI thật.
- PM có thể đảo quyết định này. Chưa có đường giao việc thật nào khởi động worker.

**Duyệt lần 48 (PM, 2026-12-25): ba điểm của WB-010.** PM trả lời "cả 3" cho ba câu EM đã hỏi:
- "container cũng cần đồng ý" (D-3 (a)): trên máy cá nhân, thư mục nguồn trên máy cần chủ máy xác nhận trong cả `container` lẫn `process`. Điều này thay ADR-0003 điểm 2 và các chỗ nói ngược lại trong 01, 04 và 08.
- "đồng ý hai cách hiểu phần D" (R-1, R-2): "chỉ gắn thư mục làm việc và cổng proxy" nghĩa là không gắn chỗ nào khác của máy; "ảnh ghim bằng digest" nghĩa là ghim bằng mã định danh nội dung của ảnh (image id).
- "không chép .env" (P5 của phần C): file mà git bỏ qua không được vào thư mục làm việc của agent. Cách làm là việc kỹ thuật; phải dựng xong trước phần E và trước khi M4 giao việc.

**Quyết định thay PM (advisor) 7 (2026-12-25): đưa bản sửa bấm đúp (5A-23) lên `main`.** Lượt chạy của `main` sau phần C đỏ ở một bài: bấm đúp nút đăng nhập gửi hai yêu cầu. Khoá chống bấm đúp mở ra khi form vẫn còn trên màn hình. Bốn form dùng chung khoá này đã được sửa; ở form tạo mã đăng ký máy, bấm đúp có thể đã tạo mã thứ hai.
- Bằng chứng: commit `c9b1a04`, run 51713165004 lần 3, mười job xanh. Chỉ job `service-macos` được chạy lại, vì hai lần trước không có máy và chưa chạy bước nào. Các bài kiểm đơn vị đỏ trước khi sửa; một lượt macOS xanh tự nó không chứng minh lỗi đã hết.
- Hai điểm thấp của hai người duyệt (form bị khoá khi một tab khác đăng xuất đúng lúc vừa đăng nhập xong; `/.//login` và `/x/..//login` vẫn được nhận làm `next`) đã sửa trong commit tiếp theo, đi cùng phần D. Còn lại, chấp nhận: `/http://../login` vẫn được nhận, nhưng chỉ dẫn tới một form đăng nhập dùng được, cùng origin.
- Trên `main` là commit `48c737e`: cùng cây với `c9b1a04`, chỉ sửa lời ghi commit cho đúng.

**Quyết định thay PM (advisor) 8 (2026-12-25): chấp nhận phần D của WB-010 (hồ sơ `container` trên Linux).** Bằng chứng ở `WB-010.md`, mục "Part D, results": commit `a40264e`, cây `bc84588b`, run 51728671944, mười một job xanh. Job container đạt 18/18 trên podman rootless và Docker rootful. Hai job macOS chỉ được lặp lại khi không có máy và chưa chạy bước nào. Security-reviewer và code-reviewer chấp nhận.
- D-1 (a): Docker rootless chưa được hỗ trợ ở M3; máy đó không báo `container` và nêu lý do.
- D-2 (a): trong container, policy có mục `filesystem.readOnly`, hoặc có mục `filesystem.deny` trỏ vào chỗ có trong bản sao, thì bị từ chối cho tới khi dựng xong khoá. Khoá phải xong trước khi M4 giao việc. Nó đổi câu chữ của 10D-03, nên sẽ quay lại xin PM duyệt.
- Chưa chạy hoặc chưa chứng minh: máy Linux thường, arm64, SELinux, phiên bản runtime khác, CLI thật, thử phá mã trên Linux.
- PM có thể đảo quyết định này. Chưa có đường giao việc thật nào khởi động worker.

**Quyết định thay PM (advisor) 9 (2026-12-25): hai lựa chọn cho "không chép .env".** Thiết kế: `docs/specs/WB-010-tasks-ignored-files.md`. PM yêu cầu làm việc này trong lúc chờ lượt cuối của phần D.
- Daemon không đọc index của git. File đã commit mà vẫn khớp luật bỏ qua thì không có trong bản sao và trông như bị xoá; nội dung vẫn nằm trong lịch sử. Trước khi nhận commit hay bản vá của agent (M4), việc xoá các file đó phải được phát hiện và không tự áp dụng.
- Trong `.git`, chỉ chép danh sách đóng những phần git cần, và `config` do ta viết. Cái giá: bản sao không có remote, tên người dùng, reflog, danh sách stash và hook. Token trong lịch sử hoặc trong nội dung đã stash vẫn đọc được.
- Hệ quả báo PM: policy có mục `readOnly` là, chứa hoặc nằm trong repository thì từ nay bị từ chối.
- Cũng báo PM: thư mục khác mà policy thêm dạng chỉ đọc thì hiện nguyên vẹn, gồm cả file bị bỏ qua; repository lưu ref kiểu `reftable` thì git không chạy trong bản sao; merge hoặc rebase đang dở bị mất.
- Bổ sung cùng ngày, sau câu trả lời của security-reviewer: repo bare nằm bên trong nguồn, tên gì cũng vậy, được chép theo cùng danh sách đóng. Cái giá: repo bare đã commit làm dữ liệu kiểm thử trông như bị sửa (`config` bị đổi, `hooks` và `info` bị xoá), nên điều kiện của M4 ở trên áp cho cả các file này, kể cả `config` bị đổi; worktree nằm bên trong một repo bare như vậy không được chép; worktree trỏ vào `.bare` bằng đường dẫn tương đối không còn chạy trong bản sao (chưa đo); nơi tách file của git bằng `git init --separate-git-dir` ngay trong nguồn thì `git status` báo lỗi trong bản sao (chưa đo).
- Cũng báo PM: repository có dòng bỏ qua kiểu `a**/b`, `a**\/b` hoặc `x/a**` thì bị từ chối cho tới khi viết lại dòng đó, vì các phiên bản git hiểu khác nhau.

## Khoảng trống

**G-01. "12 component" nhưng digest liệt kê 16.** Đã giải quyết bằng văn bản gốc (source-details.md §1): 12 là bảng trách nhiệm (API Gateway, Project Service, Workflow Orchestrator, Task Dispatcher, Agent Registry, Policy Engine, Workflow Backend, Event Store, Message Transport, Node Daemon, Worker Runtime, Framework Adapter). Artifact Storage và 3 nhóm adapter còn lại (LLM Provider, Tool, Testing) không được đếm. Cách đọc trước đây của kiến trúc sư (4 nhóm Extensibility là extension point) bị thay. P0 vẫn cần Artifact Storage cho AC-13: là module `artifacts` của `wb-server`, không phải component thứ 13.

**G-02. "Bảng 10 loại lỗi".** Đã giải quyết bằng văn bản gốc (source-details.md §4): Platform unavailable, Daemon disconnected, Worker crash, Framework exception, LLM provider unavailable, Tool timeout, Event delivery failure, Artifact upload failure, Duplicate event, Worker orphaned. Mục 09 dùng đúng bảng này. Phần còn mở chuyển sang G-23.

**G-03. Trường của `PlatformEvent`.** Đã giải quyết bằng văn bản gốc (source-details.md §3): envelope, 21 event type, quy tắc thứ tự, command ví dụ. Mục 06 dùng đúng tên trường của source. Phần thêm và phần đổi: D-01, D-02, D-03.

**G-04. Trường của `AgentExecutionInput/Output`.** Đã giải quyết bằng văn bản gốc (source-details.md §2), trừ các kiểu con `AgentError`, `ToolDefinition`, `Permission`, `ResourceUsage`, `AgentExecutionContext`, `AdapterHealth`: source không định nghĩa. Mục 03 định nghĩa chúng (đề xuất của kiến trúc sư). Output giữ đúng source; evidence và subagent đi qua event `EVIDENCE_CREATED`, `AGENT_DELEGATED`. Phần thêm vào input: D-06.

**G-05. Bố cục repo: goal dòng 67 và 68 mâu thuẫn.** Dòng 67 giữ `packages/ui` và `apps/web` "làm nền"; dòng 68 nói repo MỚI và Test Bench đóng băng. Cách đọc áp dụng: "làm nền" là sao chép một lần vào repo mới có ghi nguồn gốc, không phải phụ thuộc sống vào Test Bench. Xem ADR-0006. Câu hỏi: Q-05.

**G-06. §11 và §13 lệch nhau; dòng 68 và 69 lệch nhau.** §11 vẫn ghi AD-006, AD-007, AD-011 là mở; §13 đã chốt. Dòng 68 nói shell desktop chưa quyết, dòng 69 chốt Tauri. Cách đọc áp dụng: quyết định mới nhất trong §13 thắng (Tauri). Kiến trúc sư không sửa digest; EM nên ghi chú vào digest.

**G-07. AP-01 đến AP-10 không đánh số trong digest §9.** Đã giải quyết bằng văn bản gốc (source-details.md §5): thứ tự trùng với giả định; `00-traceability.md` dùng đúng tên tiếng Anh của source.

**G-08. 14 entity thiếu các đối tượng mà hành vi P0 đòi.** Không có: người dùng và membership/role (cần cho quyền 8 tầng và AC-01), snapshot execution policy, approval (máy trạng thái có Waiting for approval, từ vựng event có Approval), audit record (hành động đặc quyền phải audit), tham chiếu secret và credential BYOM, command (có id, idempotency key, deadline, authorization), lease và fence. Đề xuất của kiến trúc sư: giữ 14 entity là domain lõi; thêm bảng hỗ trợ `User`, `Membership`, `ExecutionPolicySnapshot`, `Approval`, `AuditRecord`, `SecretRef`, `Command`; lease và fence là cột của `AgentExecution` (ADR-0005). Mục 07 sở hữu. Câu hỏi: Q-08.

**G-09. Không có AC cho human approval** dù máy trạng thái và governance cần nó; source (§3) có event `APPROVAL_REQUIRED`, `APPROVAL_GRANTED`, `APPROVAL_REJECTED` và command `REQUEST_APPROVAL`, nhưng bảng xác minh (§6) cũng không có AC tương ứng. Câu hỏi: Q-09.

**G-10. Không nêu hệ điều hành mục tiêu của P0.** Quyết định độ khả thi của AC-12 (ADR-0003). Câu hỏi: Q-10.

**G-11. mTLS: cấp phát và đăng ký chứng chỉ node không được nêu.** Đề xuất của kiến trúc sư: control plane giữ CA nội bộ; admin tạo enrollment token dùng một lần, hạn ngắn; daemon tự sinh khoá, gửi CSR; chứng chỉ client hạn ngắn, gia hạn qua kênh đang mở; vô hiệu node bằng cờ trong DB kiểm ở mỗi lần kết nối. Mục 04 và 08 chốt. Xem ADR-0002.

**G-12. Chế độ local/desktop có chạy control plane trên máy dev không** (câu hỏi mở 1 của research). Ảnh hưởng ADR-0004 (Postgres hay store nhúng) và vai trò của vỏ Tauri. Câu hỏi: Q-12.

**G-13. Subagent mơ hồ.** "Agent delegate subtask" (AC-08) có thể là subagent nội bộ của framework hoặc platform dispatch task mới. §5 cấm agent tự dispatch sang node khác. Đề xuất của kiến trúc sư: P0 = subagent nội bộ framework, chạy trong cùng worker, cùng snapshot policy (không vượt quyền parent), mỗi subagent được ghi thành `AgentExecution` con có `parent_execution_id` qua event. Source (§2, §3) ủng hộ hướng này một phần: adapter chịu trách nhiệm "tích hợp subagent", có event `AGENT_DELEGATED`; nhưng không nói subagent có bản ghi riêng hay không (D-07). Mục 03 chốt. Câu hỏi: Q-13.

**G-14. Phạm vi lớp trải nghiệm trong P0 không rõ.** AC-16 nói "submit từ Workbench". Đề xuất của kiến trúc sư: P0 có API + web UI tối thiểu (project, node, submit task, xem run và event, xem evidence); CLI và IDE extension ngoài P0. Câu hỏi: Q-14.

**G-15. Từ "local", "hosted", "self-hosted", "SaaS", "desktop" chồng nghĩa.** AD-006 dùng local và hosted; AD-007 dùng self-hosted và SaaS. Đề xuất của kiến trúc sư: tách các trục độc lập trong glossary (`00-overview.md`): kiểu triển khai (self-hosted, SaaS), vị trí control plane (local, hosted), loại node (`personal`, `shared`), chế độ credential (`cli-login`, `api-key`). Luật cô lập và credential gắn với loại node. "API key mỗi cài đặt" hiểu là mỗi cài đặt control plane (không phải mỗi node). Câu hỏi: Q-15.

**G-16. Vòng đời trùng tên.** Vòng đời agent (Created, Queued, Assigned, Running, Waiting, Completed, Failed, Cancelled) và máy trạng thái workflow (Created, Validating, Ready, Running, ..., Completed) dùng chung chữ Running, Completed nhưng là hai máy khác nhau; `WorkflowTask` không có máy trạng thái riêng. Đề xuất của kiến trúc sư: ba máy trạng thái tách biệt cho `WorkflowRun`, `WorkflowTask`, `AgentExecution`, luôn ghi kèm tên entity. Mục 05 sở hữu bảng ánh xạ.

**G-17. AP-08 "testing engine cắm được" không chứng minh được trong P0** vì P0 không có testing adapter và không có entity Test Execution. Đề xuất của kiến trúc sư: P0 chỉ định nghĩa extension point và giữ tách Agent Execution với Test Execution trong glossary; chứng minh thật ở P1 (Playwright).

**G-18. Correlation ID (AC-14).** Đã giải quyết bằng văn bản gốc (source-details.md §3): `correlationId` nối workflow, task, execution; `causationId` trỏ event hoặc command gây ra nó. Cách hiện thực (đề xuất của kiến trúc sư): sinh lúc submit, một giá trị cho cả `WorkflowRun`, đi qua command, event, log. Mục 09 chốt.

**G-19. Điều khoản nhà cung cấp mô hình.** Cách đọc điều khoản Anthropic là của researcher, không phải ý kiến pháp lý; điều khoản OpenAI về dùng đăng nhập ChatGPT từ công cụ bên thứ ba chưa đọc. ADR-0007 phụ thuộc. Câu hỏi: Q-19.

**G-20. Sự kiện "Chưa xác minh" mà kiến trúc dựa vào** (mang nhãn rủi ro ở mọi nơi dùng): Seatbelt không lồng nhau (ADR-0003; đã xác nhận bởi SP-01 ngày 2026-12-14 trên macOS 27.2.1: lồng không được, `sandbox_apply: Operation not permitted`); hành vi ALB và Azure AGC với gRPC (ADR-0002); ngày 1.0.0 và chữ "stable" của Temporal Rust SDK (ADR-0004); Restate SDK 0.13 với server 1.8 (ADR-0004); thứ tự hiển thị sequence Postgres và cách `xid8` (ADR-0005). Phương án seq/fence của research §5 là đề xuất tổng hợp, không phải chuẩn có nguồn.

**G-21. Đường upload artifact từ worker lên control plane không có chủ.** Mục 01, 04, 06, 07 đều chạm tới. Source chỉ có command `UPLOAD_ARTIFACT` và hàng lỗi "Artifact upload failure: giữ artifact tạm và retry"; không nói transport. Đề xuất của kiến trúc sư: worker ghi file evidence vào thư mục output trong workspace và báo daemon qua IPC; daemon upload bằng RPC client-streaming theo chunk trên cùng kết nối mTLS (ADR-0002), có giới hạn kích thước; control plane kiểm hash nội dung trước khi ghi `EvidenceArtifact`. Không mở listener riêng. Mục 04 sở hữu đường đi, mục 06 sở hữu RPC. Câu hỏi: Q-21.

**G-22. Xác thực người dùng vào API và UI không được nêu**, dù AC-01 và quyền 8 tầng cần nó. Đề xuất của kiến trúc sư: P0 dùng tài khoản cục bộ của control plane (mật khẩu băm, session cookie), một admin tạo lúc cài đặt; OIDC để sau. Local dùng cùng cơ chế với một tài khoản. Mục 08 sở hữu, mục 07 thêm bảng. Câu hỏi: Q-22.

**G-23. Bảng 10 loại lỗi của source thiếu hai loại mà P0 gặp.** Không có "vi phạm policy" (tool, mạng, filesystem bị chặn) dù AC-12 đòi; không có "agent không đạt kết quả" (output sai, bỏ cuộc) dù §17.3 nêu lớp retry agent reasoning. Đề xuất của kiến trúc sư: mục 09 thêm hai hàng sau 10 hàng gốc, ghi rõ là bổ sung: vi phạm policy = dừng, không retry, báo người duyệt; agent không đạt kết quả = retry theo policy của task. Mỗi hàng gốc gắn một trong 4 lớp retry. Câu hỏi: Q-23.

**G-24. Envelope của source bắt buộc `taskId` và `executionId`, nhưng từ vựng có event Node** (`NODE_REGISTERED`, `NODE_HEARTBEAT`, `NODE_UNAVAILABLE`) không thuộc task hay execution nào. Đề xuất của kiến trúc sư: hai trường này tuỳ chọn với event của node (D-02).

**G-25. Danh sách Definition of Done của văn bản gốc.** Đã giải quyết bằng review F-10: văn bản gốc có 13 mục (không phải 12 như giả định trước), chép vào `source-details.md` §7; mục 10 §10 và `00-traceability.md` §8 ánh xạ đủ 13 mục. Phạm vi nền tảng của DoD: ĐX-62.

**G-26. AC-17 có thể không có đường thiết kế trên `claude-code`.** Nếu spike S-03a (SP-02 trong mục 10) cho thấy `claude -p` không giữ được lời gọi MCP chờ duyệt, cả duyệt trong luồng lẫn đường lùi A đều không dùng được. Đường lùi B cần bước duyệt ở mức `WorkflowTask` trước dispatch, mà mục 05 §7 đang để ngoài P0. Câu hỏi: ĐX-09.

**G-27. Loại xác minh của AC-17 không có trong source §6** vì AC-17 do PM thêm theo Q-09. Mục 10 dùng "recovery test" (đề xuất). Câu hỏi: ĐX-46.

## Khác biệt có chủ đích so với văn bản gốc (source-details.md)

Source tự ghi contract TypeScript là "định hướng, chưa phải schema cuối cùng". Mỗi khác biệt dưới đây là đề xuất của kiến trúc sư. D-01 đến D-08: PM đã duyệt ngày 2026-12-14 (Q-24). D-09 đến D-17: PM đã duyệt ngày 2026-12-14 qua mục ĐX tương ứng (Q-25, duyệt cả nhóm (i)).

- **D-01** (ADR-0005; source §3): `sequence` liên tục trong một stream, không phải trong một execution. Stream của execution là một attempt (một `WorkerInstance`); daemon và `WorkflowRun` có stream riêng. Lý do: một execution có nhiều attempt do nhiều worker ghi; sequence không khoảng trống cần một bên ghi duy nhất; event của node và của run không có execution. Trong một attempt, quy tắc của source vẫn đúng.
- **D-02** (ADR-0005; source §3): envelope thêm `streamId`, `fence`, `workspaceId`, `recordedAt`; `taskId`, `executionId` tuỳ chọn với event của node. Lý do: dedupe theo `(streamId, sequence)`, fencing, khoá tenancy, đo trễ ingest; G-24.
- **D-03** (source §3): `NODE_HEARTBEAT` giữ trong từ vựng nhưng không ghi mỗi heartbeat vào event log; heartbeat mới nhất lưu trên hàng `ExecutionNode`, chỉ thay đổi trạng thái (`NODE_UNAVAILABLE`, ...) vào log. Lý do: source đòi tách domain event khỏi telemetry và message transport; heartbeat 15 s mỗi node sẽ lấn át log.
- **D-04** (ADR-0001; source §2): `AgentFrameworkAdapter` giữ đúng hình dạng source (`frameworkId`, `validate`, `execute(input, context)`, `cancel`, `healthCheck`) dưới dạng trait Rust trong worker; mỗi triển khai nói chuyện với tiến trình agent con qua stdio. Lý do: backend Rust (AD-011), framework là Python, TypeScript hoặc CLI, crash của agent không kéo worker theo.
- **D-05** (ADR-0001; source §2): `AgentFrameworkId` thêm `claude-code` và `codex`; `native` giữ chỗ, không làm trong P0. `acp` là một triển khai adapter (giao thức), không phải giá trị `AgentFrameworkId`; mỗi `frameworkId` mà nó phục vụ (`codex`, `custom`; về sau `langgraph`, `crewai`, `openai-agents` qua ACP server) được đăng ký thành một adapter riêng. Lý do: BYOM local dùng đăng nhập CLI nên runtime đầu là Claude Code, không có trong danh sách source; ADR-0001 không tự viết vòng lặp agent.
- **D-06** (ADR-0003, 0005, 0007; source §2): `AgentExecutionInput` thêm `attempt`, `fence`, `policySnapshotId`, `workspacePath`, `credentialMode`; `permissions` và `tools` được suy ra từ policy snapshot. Lý do: fencing, sandbox theo snapshot, BYOM.
- **D-07** (G-13; source §2, §3): subagent ngoài event `AGENT_DELEGATED` còn có bản ghi `AgentExecution` con chỉ để ghi nhận (không lease, không dispatch). Lý do: AC-08 cần truy vết và usage theo từng subagent.
- **D-08** (ADR-0005; source §3): `START_WORKER` không phải command từ platform; platform gửi `DISPATCH_TASK`, daemon tự quyết spawn worker. `STOP_WORKER` giữ cho dọn worker bị fencing hoặc mồ côi. Lý do: AP-03 Daemon owns worker lifecycle.
- **D-09** (mục 03 §3.1; source §2): `AgentExecutionInput` thêm `agent_definition` (bản `AgentDefinitionSpec` đóng băng lúc tạo `AgentExecution`, E2). Lý do: source chỉ có `agentDefinitionId`, mà adapter cần nội dung định nghĩa (model, subagent, schema output) và worker không truy cập control plane; đóng băng giữ attempt sau chạy đúng định nghĩa lúc tạo. PM duyệt 2026-12-14 (ĐX-01).
- **D-10** (ADR-0013; source §3): thêm 7 event type: `WORKFLOW_RUN_STATE_CHANGED`, `WORKFLOW_TASK_STATE_CHANGED`, `EXECUTION_LEASE_EXPIRED`, `WORKER_STARTED`, `WORKER_EXITED`, `NODE_AVAILABLE`, `EVENTS_DISCARDED`; 21 event của source giữ nguyên. Lý do: kịch bản tham chiếu đòi lịch sử và trạng thái cuối dựng lại được từ log. PM duyệt 2026-12-14 (ĐX-57).
- **D-11** (ADR-0013; source §3): `UPLOAD_ARTIFACT` giữ tên nhưng chỉ dùng để yêu cầu upload lại; upload thường do daemon tự khởi động sau `EVIDENCE_CREATED`. `REQUEST_APPROVAL` không phải command xuống node; quyết định duyệt đi xuống bằng command mới `RESOLVE_APPROVAL`. Lý do: Q-21 (artifact qua daemon), hướng của luồng duyệt. PM duyệt 2026-12-14 (ĐX-57).
- **D-12** (ADR-0008; mở rộng D-01): thêm loại stream thứ tư `node`, do control plane ghi, chứa `NODE_REGISTERED`, `NODE_UNAVAILABLE`, `NODE_AVAILABLE`; event mang fence cũ xử lý theo loại stream. Lý do: giữ luật một bên ghi và seq liên tục cho mọi stream. PM duyệt 2026-12-14 (ĐX-18).
- **D-13** (ADR-0013; mở rộng D-02): ngoài `taskId`, `executionId`, các trường `workspaceId`, `projectId`, `workflowRunId` cũng tuỳ chọn với event chỉ của node; `correlationId` của event chỉ của node bằng `nodeId` (mục 06 §2.1). Lý do: node thuộc organization, không thuộc workspace hay run. PM duyệt 2026-12-14 (ĐX-57).
- **D-14** (mục 05 §2.1; goal §6, ADR-0004 điểm 1): P0 chỉ có phụ thuộc `depends_on`; rẽ nhánh có điều kiện chuyển sang P1. Lý do: kịch bản tham chiếu và mọi AC không cần rẽ nhánh; thêm về sau không đổi máy trạng thái (task không được chọn đi vào Skipped). PM duyệt 2026-12-14 (ĐX-60).
- **D-15** (mục 08 §5, mục 09 §2 hàng 6; source §4 "Tool timeout: timeout, huỷ và báo cáo"): tool call quá `limits.toolCallTimeoutSeconds` dừng cả agent (SIGINT, rồi kill) và kết thúc attempt bằng `EXECUTION_FAILED tool.timeout`, không huỷ riêng tool call đó. Lý do: CLI headless không có cách huỷ riêng một tool call. PM duyệt 2026-12-14 (ĐX-61).
- **D-16** (mục 08 §12a; source §3 "event là bất biến"): lệnh break-glass của operator thay payload event, blob evidence hay trường audit chứa secret đã lọt bằng tombstone có hash và audit; seq, id và hàng giữ nguyên. Lý do: secret lọt vào dữ liệu bất biến hiện không có cách xoá. PM duyệt 2026-12-14 (ĐX-64). Sửa 2026-12-24 (duyệt lần 37, WB-009 PM-7 (a)): tombstone không giữ hash của nội dung đã xoá, vì người đọc có thể dò ra secret yếu.
- **D-17** (mục 06 §7.1; source §3 command ví dụ): envelope command thêm `nodeId`, `executionId`, `fence`. Lý do: daemon từ chối command không phải của mình, và mọi command nêu execution phải mang fence (ADR-0005, ADR-0015). PM duyệt 2026-12-14 (ĐX-57).

## Câu hỏi cho PM (mỗi câu có mặc định khuyến nghị)

Q-05 đến Q-24: PM duyệt mặc định ngày 2026-12-14. Q-25: mọi mục ĐX mà Q-25 liệt kê đã được PM duyệt ngày 2026-12-14 (duyệt cả nhóm (i)).

- **Q-11** (G-11): node đăng ký bằng enrollment token dùng một lần + CSR, CA nội bộ, chứng chỉ hạn ngắn? Mặc định: có.
- **Q-05** (G-05): design system sao chép một lần vào repo mới? Mặc định: có (ADR-0006).
- **Q-08** (G-08): giữ 14 entity lõi và thêm bảng hỗ trợ? Mặc định: có.
- **Q-09** (G-09): thêm AC-17 "bước cần duyệt dừng workflow ở Waiting for approval, sống sót qua restart, chạy tiếp sau khi duyệt"? Mặc định: thêm, với đúng một loại cổng duyệt (lệnh shell cần duyệt).
- **Q-10** (G-10): OS mục tiêu P0? Mặc định: control plane chạy Linux (container); daemon và worker hỗ trợ macOS và Linux; Windows không chạy agent trong P0 trừ khi qua container.
- **Q-12** (G-12): P0 có cần control plane nhúng trên máy dev? Mặc định: không; P0 chạy control plane + Postgres bằng compose (cả trên máy dev), vỏ Tauri chỉ là client; store nhúng xét lại sau P0 (ADR-0004).
- **Q-13** (G-13): subagent P0 là subagent nội bộ framework trong cùng worker? Mặc định: có.
- **Q-14** (G-14): P0 cần API + web UI tối thiểu, chưa cần CLI và IDE? Mặc định: có.
- **Q-15** (G-15): "API key mỗi cài đặt" là mỗi cài đặt control plane? Mặc định: có.
- **Q-16** (G-16): ba máy trạng thái tách biệt cho `WorkflowRun`, `WorkflowTask`, `AgentExecution`? Mặc định: có.
- **Q-17** (G-17): AP-08 trong P0 chỉ là extension point, chứng minh thật ở P1? Mặc định: có.
- **Q-19** (G-19): PM xác nhận với Anthropic (và đọc điều khoản OpenAI) trước khi P0 dựa vào đăng nhập CLI gói thuê bao? Mặc định: P0 xây cả hai đường (CLI login và API key), đường CLI login chỉ bật cho node cá nhân và có thể tắt bằng cấu hình (ADR-0007).
- **Q-21** (G-21): artifact đi qua daemon, upload theo chunk trên kết nối mTLS sẵn có? Mặc định: có.
- **Q-22** (G-22): P0 dùng tài khoản cục bộ, OIDC để sau? Mặc định: có.
- **Q-23** (G-23): thêm hai hàng lỗi (vi phạm policy, agent không đạt kết quả) sau bảng 10 loại gốc? Mặc định: thêm, ghi rõ là bổ sung.
- **Q-24** (D-01 đến D-08): chấp nhận các khác biệt có chủ đích so với văn bản gốc? Mặc định: chấp nhận cả tám.
- **Q-25** (mục lục, không có câu trả lời riêng): khác biệt mới và ADR mới được duyệt qua đúng một mục ĐX mỗi thứ: D-09 = ĐX-01; D-10, D-11, D-13, D-17 và ADR-0013 = ĐX-57; D-12, ADR-0008 và ADR-0015 = ĐX-18; D-14 = ĐX-60; D-15 = ĐX-61; D-16 = ĐX-64; ADR-0009 = ĐX-02; ADR-0010 = ĐX-41; ADR-0011 = ĐX-12; ADR-0012 = ĐX-05; ADR-0014 và ADR-0017 = ĐX-03; ADR-0016 = ĐX-59; ADR-0019 = ĐX-63. ADR-0018 là kỹ thuật, EM chấp nhận qua ĐX-65 (nhóm ii). Duyệt một mục ĐX thì ADR tương ứng chuyển sang accepted; ngày 2026-12-14 mọi ADR trong danh sách này đã chuyển, giữ điều kiện spike của từng ADR. Bảng này không liệt kê các điểm còn proposed của ADR-0001 đến ADR-0007; chúng được duyệt riêng ngày 2026-12-15 bằng ĐX-67 (mục "Chưa có câu trả lời duyệt").

## Đề xuất của kiến trúc sư đã gộp (ĐX)

Mọi "đề xuất của kiến trúc sư" trong mục 01 đến 10 được gộp, bỏ trùng và đánh số một lần ở đây. Nhãn cục bộ (ĐX-05-n, ĐX-06-n, ĐX-07-n) giữ nguyên trong mục gốc; cột "Nguồn" trỏ về chúng. Số không liên tục theo nhóm vì các mục đã trích dẫn số trước khi gộp.

Ba nhóm:
- **(i) Cần PM quyết; đã duyệt.** Mỗi mục có mặc định khuyến nghị và câu trả lời duyệt nguyên văn. PM duyệt cả nhóm ngày 2026-12-14.
- **(ii) Kỹ thuật, EM chấp nhận.** Không đổi phạm vi, trải nghiệm hay rủi ro mà PM đã duyệt. EM chấp nhận ngày 2026-12-14; EM ghi việc chấp nhận vào ticket triển khai.
- **(iii) Chưa xác minh, chứng minh bằng spike.** Mã spike theo mục 10 §4. Kết quả trượt thì đường đi đã ghi ở mục 10. Chưa đạt, chưa trượt, trừ kết quả ghi ở từng mục (trạng thái spike: `docs/p0/spikes/README.md`).

### (i) Đã duyệt (PM, 2026-12-14, 'duyet' cho 'Duyệt mặc định toàn bộ nhóm (i) của ĐX')

Mọi mục dưới đây được duyệt theo mặc định khuyến nghị; câu trả lời nguyên văn của từng mục giữ nguyên để truy vết. Duyệt không xoá điều kiện mà mục tự gắn. Các mục còn điều kiện:
- ĐX-03: phương án `Enroll` không cần chứng chỉ client phụ thuộc SP-03; SP-03 trượt thì thêm listener chỉ cho `Enroll`. Kết quả 2026-12-14: SP-03 đạt trên macOS arm64, còn chạy lại trên Linux trước khi đóng M0 (ĐX-50); listener riêng không cần trừ khi Linux khác kết quả.
- ĐX-05: hai điểm chưa xác minh của ADR-0012 chờ SP-07; vỏ Tauri làm sau DoD (ĐX-62).
- ĐX-09: chỉ áp dụng khi S-03a (SP-02 câu 7) trượt cả đường lùi A; khi đó mới đưa bước duyệt trước dispatch vào P0.
- ĐX-10: chỉ áp dụng khi SP-02 câu 4 cho thấy `--bare` bỏ subagent. Kết quả SP-02 (2026-12-15, `claude` 2.1.346): theo danh sách tool gửi tới stub, `--bare` không gửi tool delegate với mọi bộ tool đã thử, nên điều kiện được quan sát (chưa có phản hồi của mô hình). Hệ quả: AC-08 chứng minh bằng `cli-login` trên node cá nhân (03 §11.2); với `api-key` chưa chốt, cần API key thử để xác nhận.
- ĐX-41: cờ `Secure` của cookie trên loopback đã kiểm một phần ở M1, còn WKWebView (ĐX-58, nhóm iii); chuỗi hash audit làm sau DoD (ĐX-62).
- ĐX-59: relay chỉ thực thi khi SP-02 câu 10 đạt và operator bật `WB_API_KEY_RELAY_VERIFIED`; tới lúc đó, hoặc nếu spike trượt, giữ giai đoạn tạm (key trong môi trường worker, chỉ cho người submit có `secret.write`).
- ĐX-62: hồ sơ `process` macOS sau DoD vẫn phụ thuộc SP-01. Từ 2026-12-15 (duyệt lần 6): không có cho `cli-login`; cho `api-key` chưa kiểm, chưa quyết.
- ĐX-63: mạng chặn stream lâu dài không được hỗ trợ trong P0, trừ khi SP-04 hoặc một bản sau thêm lại đường lùi.

- **ĐX-01** (mục 03 §3.1; D-09): thêm `agent_definition` vào `AgentExecutionInput`. Mặc định: chấp nhận. Câu trả lời: "ĐX-01: đồng ý."
- **ĐX-02** (mục 04 §14.4; ADR-0009): worker chết theo daemon, không nhận nuôi lại. Hệ quả: daemon crash làm task không idempotent đang chạy sang Suspended, chờ người quyết. Mặc định: chấp nhận hệ quả. Câu trả lời: "ĐX-02: chấp nhận, daemon crash thì task không idempotent chờ người quyết."
- **ĐX-03** (mục 01 §7, mục 08 §10, mục 04 §6; ADR-0014, ADR-0017): `Enroll` là RPC duy nhất chạy được khi chưa có chứng chỉ client; mTLS bắt buộc chuyển từ tầng TLS sang tầng ứng dụng cho listener node. Nới ADR-0002 điểm 2 (đã duyệt theo Q-11). Nếu spike SP-03 trượt: thêm listener chỉ cho `Enroll`. Kèm luật PKI của ADR-0017 (sau review SR-07): token đăng ký lại chỉ chủ node hoặc admin tạo; CA chỉ lấy public key của CSR, chứng chỉ client chỉ `clientAuth`, chứng chỉ server `serverAuth` và hostname được kiểm; dùng lại serial trước thì vô hiệu node; node dùng chung ở `pending` tới khi admin kích hoạt; token nhập qua stdin hoặc file, không qua argv. Sau review lần 2 (N-6): enroll lại node dùng chung đưa nó về `pending` để admin kích hoạt lại, kích hoạt phải đối chiếu dấu vân tay khoá mà `wb-daemon status` in ra, enroll lại không gỡ được việc vô hiệu, và chủ node cá nhân không gỡ được việc vô hiệu của admin. Thêm một bước cho admin khi thêm node dùng chung và sau mỗi lần enroll lại node dùng chung. security-reviewer phải xem. Mặc định: chấp nhận. Câu trả lời: "ĐX-03: đồng ý, kèm phương án lùi nếu SP-03 trượt."
- **ĐX-05** (mục 01 §6.2; ADR-0012): vỏ Tauri tải UI từ control plane, không đóng gói bản build; vỏ không chạy khi mất kết nối. Mặc định: chấp nhận. Câu trả lời: "ĐX-05: đồng ý."
- **ĐX-07** (mục 01 §4.3): node dùng chung chỉ chạy Linux trong P0. Lý do: hồ sơ `container` trên macOS và Windows phụ thuộc S-09; Docker Desktop cần gói trả phí ở công ty lớn. Mặc định: chấp nhận. Câu trả lời: "ĐX-07: đồng ý, node dùng chung chỉ Linux trong P0."
- **ĐX-09** (mục 03 §6, mục 05 §7, mục 08 Quyết định mở 1; G-26): nếu S-03a cho thấy không có cổng duyệt trong luồng cho `claude-code`, đưa bước duyệt ở mức `WorkflowTask` trước dispatch vào P0 để AC-17 vẫn có đường làm. Mặc định: đồng ý đưa vào, chỉ khi S-03a trượt. Câu trả lời: "ĐX-09: đồng ý, chỉ khi S-03a trượt."
- **ĐX-10** (mục 03 §11.2, mục 10 SP-02 câu 4): nếu `--bare` bỏ subagent, AC-08 chỉ được chứng minh với `cli-login` trên node cá nhân; đường `api-key` không có subagent trong P0. Mặc định: chấp nhận. Câu trả lời: "ĐX-10: chấp nhận."
- **ĐX-11** (mục 08 §2, mục 05 §7; review SR-10): ai được duyệt lệnh shell của một run. Khi scope của project có từ hai người giữ `approval.decide`, người duyệt phải khác người submit; khi chỉ có một người (ví dụ cài đặt local một người dùng), người submit được tự duyệt. Mọi quyết định mang hash của đúng lệnh được duyệt và được audit kèm người submit, người duyệt. Phương án khác: luôn cho tự duyệt (bản trước của ĐX này; một tài khoản bị chiếm tự duyệt được lệnh của chính nó), hoặc luôn cấm tự duyệt (cài đặt một người không dùng được AC-17). Mặc định: người duyệt khác người submit khi có từ hai người duyệt. Câu trả lời: "ĐX-11: đồng ý, người duyệt khác người submit khi có từ hai người duyệt."
- **ĐX-12** (mục 01 §5.2, mục 06 §13, mục 08 §9; ADR-0011): secret đi bằng `FetchSecret` gắn execution, node và fence, một lần mỗi fence; daemon giữ trong bộ nhớ; khoá chủ đọc từ file `WB_MASTER_KEY_FILE`; egress proxy một listener mỗi execution. Làm rõ ADR-0007 điểm 3. ĐX-59 đã duyệt cùng ngày: key `api-key` không còn nằm trong môi trường worker khi relay credential được bật; giới hạn cũ chỉ còn trong giai đoạn tạm của ĐX-59. Mặc định: chấp nhận. Câu trả lời: "ĐX-12: đồng ý."
- **ĐX-13** (mục 05 §2, ĐX-05-3): fail-fast: một task Failed thì huỷ các task còn sống và run Failed; P0 không có cấu hình "tiếp tục khi task lỗi". Mặc định: chấp nhận. Câu trả lời: "ĐX-13: đồng ý."
- **ĐX-14** (mục 07 Quyết định mở): schema hỗ trợ nhiều organization; UI P0 chỉ hiện một. Mặc định: chấp nhận. Câu trả lời: "ĐX-14: đồng ý."
- **ĐX-15** (mục 05 Quyết định mở): run không có node phù hợp chờ ở WaitingForExecution vô hạn, người dùng huỷ được; không có `queue_timeout_ms` trong P0. Mặc định: chấp nhận. Câu trả lời: "ĐX-15: đồng ý."
- **ĐX-16** (mục 05 §7): thời gian chờ duyệt không dừng đồng hồ `timeout_ms` của task. Mặc định: chấp nhận. Câu trả lời: "ĐX-16: đồng ý."
- **ĐX-18** (mục 06 §3, §5; ADR-0008, ADR-0015; D-12): stream `node` và xử lý fence theo loại stream. Kèm ADR-0015 (sau review SR-01, F-02, F-13): mọi message nêu một execution phải đến từ đúng node đang giữ execution đó, với cặp (execution, fence) đã từng được gửi cho node; fence cao hơn hiện tại là vi phạm giao thức; subagent dùng fence của execution gốc; control plane tự suy id tenancy; event bị từ chối trên stream daemon để lại một hàng giữ chỗ (`fenced` hoặc `quarantined`) thay vì làm kẹt stream. Sau review lần 2 (N-2, N-3, H4, M1, M2): mọi id mà message nêu (worker, command, stream, execution con) cũng phải thuộc đúng node đó; vượt tốc độ của node chỉ làm control plane chậm lại, không bao giờ xoá event của daemon trung thực, còn rác có trần mỗi giờ; event bị từ chối trên stream worker kết thúc execution với lỗi không retry. Mặc định: chấp nhận. Câu trả lời: "ĐX-18: đồng ý."
- **ĐX-41** (mục 08 §11, §12; ADR-0010): cơ chế tài khoản cục bộ (Argon2id, session cookie `wb_session` 12 giờ tuyệt đối và 30 phút nhàn rỗi) và audit có chuỗi hash. Sau review SR-09: chuỗi dùng HMAC với khoá ở file `WB_AUDIT_KEY_FILE` ngoài DB, đầu chuỗi xuất ra log mỗi giờ; theo ĐX-62 (duyệt cùng nhóm) chuỗi này làm sau DoD. Hướng chung đã duyệt theo Q-22. Mặc định: chấp nhận. Câu trả lời: "ĐX-41: đồng ý."
- **ĐX-46** (mục 10 AT-17; G-27): loại xác minh của AC-17 là "recovery test". Mặc định: chấp nhận. Câu trả lời: "ĐX-46: đồng ý."
- **ĐX-57** (mục 06 §2.1, §4, §7.1, §7.2; ADR-0013; D-10, D-11, D-13, D-17): 7 event type mới; `UPLOAD_ARTIFACT` giữ tên, chỉ để yêu cầu upload lại và không cài trong P0; `RESOLVE_APPROVAL` thay `REQUEST_APPROVAL` trên dây; trường tuỳ chọn mở rộng cho event chỉ của node; envelope command thêm `nodeId`, `executionId`, `fence`. Mặc định: chấp nhận. Câu trả lời: "ĐX-57: đồng ý."
- **ĐX-59** (ADR-0016; mục 08 §8, §9, mục 04 §9.5; review SR-02): ở chế độ `api-key`, key của cài đặt không vào sandbox. Daemon giữ key trong một relay của egress proxy; agent chỉ thấy một giá trị giữ chỗ và địa chỉ relay; relay chỉ cho đường inference và gắn key thật. Hệ quả: agent bị prompt injection không đọc hay gửi key đi được. Phụ thuộc SP-02 câu 10 (CLI tôn trọng biến base URL). Giai đoạn tạm, tới khi spike đạt hoặc nếu spike trượt: `api-key` chỉ chạy cho người submit có `secret.write`, key nằm trong môi trường worker như trước. Sau review lần 2 (N-4, N-7): relay theo tám luật cụ thể (đích cố định, chỉ đúng đường inference, không theo redirect, không log header hay body, ...), và giai đoạn tạm được thực thi bằng công tắc của operator `WB_API_KEY_RELAY_VERIFIED` (mặc định tắt, bật khi spike đạt). Phương án khác: giữ key trong môi trường worker cho mọi người (rủi ro lộ key cấp cài đặt qua mọi run). Mặc định: chấp nhận relay và giai đoạn tạm. Câu trả lời: "ĐX-59: đồng ý."
- **ĐX-60** (mục 05 §2.1; D-14; review F-22): rẽ nhánh có điều kiện chuyển sang P1; P0 chỉ có phụ thuộc `depends_on`. Phương án khác: làm rẽ nhánh trong P0 (thêm cú pháp điều kiện, test và công sức, không AC nào cần). Mặc định: chuyển sang P1. Câu trả lời: "ĐX-60: đồng ý, rẽ nhánh sang P1."
- **ĐX-61** (mục 08 §5, mục 09 §2 hàng 6; D-15; review F-23): tool call quá hạn dừng cả agent và kết thúc attempt bằng `tool.timeout` (retry theo lớp của mục 09), thay vì chỉ huỷ riêng tool call như source. Phương án khác: chỉ ghi cảnh báo và để agent chạy tiếp tới giới hạn thời gian của execution. Mặc định: dừng cả attempt. Câu trả lời: "ĐX-61: đồng ý."
- **ĐX-62** (mục 10 §10, §11.1; review F-21): phạm vi nền tảng của DoD. DoD được tuyên bố khi 13 mục đạt trên Linux với hồ sơ `process` và `container`. Hồ sơ `process` trên macOS, vỏ Tauri, chuỗi hash audit (SEC-45) và spike S-10, S-11 làm sau DoD, không chặn DoD. Hệ quả: trải nghiệm local trên Mac ở thời điểm DoD chỉ qua `container` hoặc chưa có; đường găng ngắn khoảng 3 đến 5 tuần công. Phương án khác: DoD gồm cả macOS `process` và chuỗi audit (dài hơn, phụ thuộc SP-01). Mặc định: DoD chỉ Linux. Câu trả lời: "ĐX-62: đồng ý, DoD tính trên Linux process và container."
- **ĐX-63** (ADR-0019; mục 06 §13; review F-19): bỏ đường lùi `Poll`/`Report` khỏi P0 (thay ADR-0002 điểm 6). P0 chỉ có gRPC stream hai chiều; mạng chặn stream lâu dài chỉ được hỗ trợ khi SP-04 hoặc một bản sau thêm lại đường lùi (thay đổi cộng thêm). Phương án khác: giữ `Poll`/`Report` trong P0 (thêm một đường giao thức phải test và bảo vệ, không AC nào cần). Mặc định: bỏ khỏi P0. Câu trả lời: "ĐX-63: đồng ý, bỏ Poll/Report khỏi P0."
- **ĐX-64** (mục 08 §12a; D-16; review SR-12): thêm lệnh break-glass của operator để thay secret đã lọt vào event, evidence hay audit bằng tombstone, có audit và chạy bằng role chủ sở hữu. Trái luật "event bất biến" của source. Phương án khác: không có cách xoá; muốn xoá phải khôi phục bản sao lưu cũ hơn hoặc sửa DB bằng tay ngoài quy trình. Mặc định: thêm lệnh. Câu trả lời: "ĐX-64: đồng ý, thêm lệnh break-glass."

### (ii) Kỹ thuật, EM chấp nhận (2026-12-14)

EM chấp nhận cả nhóm, gồm ADR-0018 (ĐX-65) và thứ tự khoá (ĐX-66). Đây là chấp nhận kỹ thuật của EM, không phải duyệt của PM. Mục nào dựa trên điểm còn proposed của ADR-0001 đến ADR-0007 thì có hiệu lực cùng điểm đó (ví dụ ADR-0018 với ADR-0005 điểm 3 đến 7 và ADR-0002 điểm 5); các điểm đó được PM duyệt ngày 2026-12-15 (ĐX-67), nên các mục này có hiệu lực từ ngày đó.

- **ĐX-04** (mục 01 §4.2, §11): listener node chỉ hỗ trợ TLS passthrough; edge L7 kết thúc TLS không được hỗ trợ cho daemon. Thu hẹp ghi chú Cloudflare của ADR-0002.
- **ĐX-06** (mục 01 §3, §4.3): Windows chạy daemon Linux trong WSL2, chỉ hồ sơ `container`; daemon trong container không được hỗ trợ. Nằm trong mặc định Q-10.
- **ĐX-08** (mục 01 §5.4, mục 04 §9.1, mục 08 §9a, §6.4): node dùng chung clone repo bằng daemon; token git không vào worker. Clone chạy trong hồ sơ hạn chế theo luật của mục 08 §9a (chỉ `https`, kiểm dải riêng, cấu hình git cố định, không redirect, không hook, submodule hay LFS, credential theo host); node dùng chung bắt buộc runtime container rootless (sau review SR-06).
- **ĐX-17** (mục 07 §6): số lưu giữ (event và audit vĩnh viễn; command 30 ngày; timer đã nổ 7 ngày; session hết hạn 7 ngày; token 30 ngày).
- **ĐX-19** (mục 02 §2, §11): thêm module `secrets`, `node_gateway::pki`, `api::auth`, bốn module của `wb-workflow` (gồm `executions`, ĐX-66), module nhóm bảng của `wb-store`; IPC worker nằm trong `wb-proto`.
- **ĐX-20** (mục 02 §3, §4): ma trận phụ thuộc, cạnh cấm (gồm thư viện bên thứ ba), check CI (mục 10 CI-01 đến CI-03).
- **ĐX-21** (mục 02): `AgentFrameworkId` là newtype chuỗi; capability framework do `wb-worker --capabilities` báo; ánh xạ image nằm trong cấu hình daemon; danh sách adapter đăng ký trong P0 (mục 03 §2).
- **ĐX-22** (mục 02 §6.3, mục 06 §12, ĐX-06-10): SSE resume bằng con trỏ theo từng stream, không dùng `Last-Event-ID`.
- **ĐX-23** (mục 02 §6.4): OpenAPI sinh từ mã Rust; framework HTTP `axum`; kiểu TS sinh từ OpenAPI (CI-04).
- **ĐX-24** (mục 03 §3.3; G-04): kiểu con `AgentError`, `ToolDefinition`, `Permission`, `ResourceUsage`, `AgentExecutionContext`, `AdapterHealth`.
- **ĐX-25** (mục 03 §11.4): `healthCheck` báo phiên bản tối thiểu và mức `Degraded`; thu hẹp ADR-0001 phần 4.
- **ĐX-26** (mục 03 §11.2, §11.6): danh sách trắng biến môi trường của tiến trình agent; daemon dời file cấu hình agent của repo khi chuẩn bị workspace. security-reviewer xem.
- **ĐX-27** (mục 04 §5, §8.1, §10, §15): bố cục thư mục dữ liệu của daemon; spool có fsync, `commands.log` dedupe theo `command_id` và cặp (execution, fence), đối soát khi nối lại.
- **ĐX-28** (mục 04 §9.1): repo trên node cá nhân là bản sao gồm thay đổi chưa commit; cách sao chép và giới hạn kích thước kiểm trên repo lớn.
- **ĐX-29** (mục 04 §11, mục 09 §1): mã lỗi tầng thực thi `worker.*`, `sandbox.*`, `spool.*`, `node.shutdown`, phân biệt chi tiết bằng `reason`.
- **ĐX-30** (mục 04 §11): bảng mã thoát của worker (0, 10, 11, 12, 20, 30, 31).
- **ĐX-31** (mục 04 §14.2): nâng cấp daemon bằng drain; worker không sống qua nâng cấp.
- **ĐX-32** (mục 05: ĐX-05-1, -2, -4 đến -12): huỷ là cờ trên run; sub-state suy ra và thứ tự ưu tiên; trạng thái của `WorkflowTask`; retry framework và agent reasoning tạo `AgentExecution` mới; thứ tự giữa stream và `finalWorkerSeq`; trường retry; luật an toàn cho task không idempotent; thứ tự khoá chung; tiêu chí spike Temporal. ĐX-05-9 (đối soát khi daemon nối lại) và ĐX-05-10 (ân hạn khởi động) được thay bằng ADR-0018 (ĐX-65); thứ tự khoá chung được viết lại theo ĐX-66.
- **ĐX-33** (mục 06: ĐX-06-1, -6, -7): luật chọn domain event; control plane không đệm event lệch thứ tự; không ký từng command trong P0.
- **ĐX-34** (mục 07: ĐX-07-1 đến -10, cộng phần thêm khi đối chiếu): enum là `text` có `CHECK`; khoá ngoại ghép giữ tenancy; không dùng RLS trong P0; bảng `user_session`, `enrollment_token`, `node_project_consent`, `event_stream`, `pki_ca`; luật bên ghi duy nhất; hai role Postgres; artifact trong thư mục theo hash; cột `default_policy`, `prev_cert_serial`, `reenroll_node_id`, `chain_seq`, `prev_hash`, `hash`. Thêm sau review: bảng `secret_fetch`; cột `platform_event.disposition`, `approval.command_sha256`, `execution_node.cert_first_used_at`, `activated_at`, `activated_by`, `secret_ref.project_id`, cột sinh `project.repo_secret_purpose` với FK ghép tới `secret_ref`; UQ một phần trên `command (agent_execution_id, fence)` cho `DISPATCH_TASK`, giữ `DISPATCH_TASK` vĩnh viễn; `hash` của audit là HMAC; lệnh `wb-server migrate` với role chủ sở hữu. Thêm sau review lần 2: cột `execution_node.pubkey_sha256`, `disabled_by`, `agent_execution.last_rejected_at`, `reconcile_started_at`; UQ `worker_instance (agent_execution_id, fence)`.
- **ĐX-35** (mục 08 §2, §3, §10): bốn vai trò và ma trận quyền, schema policy snapshot v1, chứng chỉ node 7 ngày, công tắc cấp cài đặt là biến môi trường của operator (`WB_CLI_LOGIN_ENABLED`, `WB_API_KEY_TO_PERSONAL_NODES`, và sau review lần 2 `WB_API_KEY_RELAY_VERIFIED` của ĐX-59) có audit `install.config_changed`; route bật lại node `POST /nodes/{nodeId}/enable`. security-reviewer xem.
- **ĐX-36** (mục 09 §1): mã `limit.memory`, `limit.processes`, `limit.output`, lớp `policy`, không retry.
- **ĐX-37** (mục 01 §10): lệch phiên bản N và N-1, thứ tự nâng cấp; P0 chạy một bản `wb-server`.
- **ĐX-38** (mục 09 §6, §7, §8): schema log, tên metric, `/metrics` sau bearer `WB_METRICS_TOKEN` (trống thì 404); xuất trace OTLP tuỳ chọn, tắt mặc định.
- **ĐX-39** (mục 06 §4, mục 08 §12, mục 09 Quyết định mở 1): từ chối của egress proxy đi trong `EXECUTION_PROGRESS` `kind = policy.denied` trên stream daemon, gộp, tối đa một lần mỗi 10 s.
- **ĐX-40** (mục 05 §6.2, mục 09 hàng 8): lỗi upload artifact không tạo attempt mới (E8 là trạng thái cuối, E10 không áp từ Completed); daemon retry trong suốt; `evidence_wait` nổ thì `artifact.lost`, T12.
- **ĐX-42** (mục 08 Quyết định mở 4): xoay CA nội bộ sau P0; P0 ghi quy trình thủ công.
- **ĐX-43** (mục 07 Quyết định mở): partition `platform_event` sau P0; phải tính đổi PK trước khi bảng lớn.
- **ĐX-44** (mục 10 §6, §7): danh sách check CI, harness `wb-acceptance`, feature `failpoints` tắt trong bản phát hành.
- **ĐX-45** (mục 10 §7.4): khoá `[adapters.claude-code] binary` trong `daemon.toml` để trỏ adapter tới binary CLI (test dùng agent giả). Mục 01 §9.2 thêm khoá này ở ticket khung xương.
- **ĐX-65** (ADR-0018; mục 05 §8, §10, mục 06 §6, §7.1, mục 04 §7.3, §8.2; review F-01, F-12, F-14, F-15, F-16): khi daemon nối lại không liệt kê execution, control plane chờ replay (hai lease kể từ lần replay tiến gần nhất, neo theo execution, trần 30 phút) rồi mới kết luận; ân hạn khởi động bằng trần backoff cộng một lease, hạn lease và timer được đẩy trong DB, chạy cả khi control plane mất rồi có lại kết nối Postgres; trần backoff và giờ của control plane gửi trong `Welcome`; `DISPATCH_TASK` đã gửi chưa có biên nhận luôn được gửi lại ở fence hiện tại và chỉ bị đánh hết hạn khi fence tăng hoặc node được enroll lại; khi gửi lần đầu một `DISPATCH_TASK` còn `pending`, hạn của nó và lease được làm mới; node vừa từ chối chỉ bị loại khi còn node khác, không thì được chọn lại sau backoff; `evidence_wait` mặc định bốn lease, kéo dài khi node Unreachable hoặc heartbeat đã cũ, trần 24 giờ. Huỷ có thêm `kill_grace` (mặc định một heartbeat) để worker tự leo thang trước khi daemon kill.
- **ĐX-66** (mục 05 §10, mục 02 §2 đến §4, mục 07 §4; review F-04, F-05): thứ tự khoá đầy đủ (stream nguồn, run, task, approval, execution, worker, evidence, command, timer, secret_fetch, node, stream của run hoặc node, khoá audit cuối cùng; bản đầy đủ sau review lần 2, M4), dispatcher và sweeper chọn không khoá rồi kiểm lại dưới khoá hàng, mức cô lập READ COMMITTED; module `wb-workflow::executions` (ngoài trait) ghi nhóm cột trạng thái của `agent_execution` và được dùng `wb-store`; `app_user` do `api::auth` ghi.

### (iii) Chưa xác minh, chứng minh bằng spike (chưa duyệt, chờ spike)

- **ĐX-47** (SP-01; ADR-0003 điểm 3, 6): hồ sơ `process` trên macOS bằng `sandbox-exec` lồng nhau; đạt khi có kết cục 1 của mục 08 §7 (S-01, S-03, S-04, S-05, S-08, S-10, S-11 đạt; S-07 không chặn). Kết quả 2026-12-14 (`docs/p0/spikes/sp-01-seatbelt.md`): phần không cần CLI thật đạt (S-04, S-05, S-08 sau hai luật bổ sung, S-11; S-07 survivor ghi giới hạn); S-02 lồng nhau không được (đã xác nhận); phần quyết định (S-01, S-03, S-10 đúng nghĩa, phản ứng của CLI khi sandbox riêng tắt) chờ CLI thật + tài khoản thử. Chưa đạt, chưa trượt. **Kết quả 2026-12-15 (ghi chú §10, `claude` 2.1.346): kết cục 3 cho `cli-login`, PM chấp nhận (duyệt lần 6, "SP-01: (a)").** S-01 PASS có điều kiện (cần mở Keychain), S-02 CLI chạy tiếp khi sandbox riêng tắt hoặc hỏng, S-03 PASS phần file, S-10 mục mồi BLOCKED. Đã đóng cho `cli-login`; còn mở: hồ sơ `process` macOS cho `api-key` với Keychain đóng (cần API key thử, chưa quyết), S-10 mục mồi trên tài khoản macOS thử (có thể đảo quyết định).
- **ĐX-48** (SP-01; ADR-0007): credential `cli-login` chạy được trong Seatbelt với phần mở giới hạn. Kết quả 2026-12-14: Keychain chỉ tách được theo file keychain, không theo mục; credential nằm trong keychain đăng nhập thì nghiêng về kết cục 3, trừ khi ACL theo mục hay hộp thoại nhắc chặn được mục khác (chưa thử) hoặc CLI đọc credential ở nơi khác (mục 08 §6.2). Vị trí credential của CLI chưa biết; chờ CLI thật + tài khoản thử. **Kết quả 2026-12-15: trượt trên macOS.** Credential `cli-login` nằm trong login Keychain; phần mở tối thiểu là `com.apple.SecurityServer` cộng đọc cả `login.keychain-db`, không phải phần mở giới hạn; `CLAUDE_CONFIG_DIR` trỏ thư mục rỗng thì mất đăng nhập. PM chấp nhận kết cục 3 (duyệt lần 6). Trên Linux ĐX-48 vẫn chờ SP-02 câu 11, 13.
- **ĐX-49** (SP-02; mục 03 §11.5): hình dạng NDJSON, cờ CLI, cổng duyệt trong luồng, `--bare` và subagent, usage theo subagent, hành vi sau SIGINT; sau review lần 2 thêm câu 13: file mà CLI đọc và ghi ở `cli-login`, và `CLAUDE_CONFIG_DIR` riêng mỗi execution.
- **ĐX-50** (SP-03; ADR-0014): `tonic` 0.14 cho client auth tuỳ chọn và đọc chứng chỉ peer theo request; giới hạn giải mã mặc định. Kết quả 2026-12-14 (`docs/p0/spikes/sp-03-tonic-tls.md`): đạt cả năm câu với `tonic` 0.14.10 trên macOS arm64; còn chạy lại trên Linux trước khi đóng M0. Mặc định decode 4 MiB, encode không giới hạn; vượt là `OUT_OF_RANGE`. Phương án lùi của ADR-0014 không cần trừ khi Linux khác kết quả. **Bổ sung 2026-12-22:** chạy lại trên Linux x86_64 (runner GitHub `ubuntu-24.04`, Rust 1.99.0): 50 check đạt, 0 trượt, như macOS. Phương án lùi của ADR-0014 không dùng.
- **ĐX-51** (SP-04; ADR-0002): connector HTTP CONNECT qua proxy công ty.
- **ĐX-52** (SP-05; mục 03 §12): hợp đồng adapter v1 đủ cho adapter thứ hai `acp`; cổng G2.
- **ĐX-53** (SP-06; mục 05 §13): trait `WorkflowBackend` hiện thực được bằng Temporal Rust SDK; cổng G3.
- **ĐX-54** (SP-07; ADR-0012): Tauri không cấp IPC cho URL từ xa; WKWebView giữ cookie session.
- **ĐX-55** (SP-08; mục 08 §6.1): user namespace không đặc quyền trên runner CI và bản phân phối đích; chọn crate seccomp hoặc `bwrap`.
- **ĐX-56** (S-09 trong SP-01; mục 08 §7): bind mount Unix socket của egress proxy vào container qua VM trên macOS và Windows.
- **ĐX-58** (ADR-0010; mục 01 §4.1): cookie `Secure` của session được trình duyệt và WKWebView giữ trên `http://127.0.0.1` ở chế độ local. Không cần spike riêng: kiểm ở mốc M1 khi AT-01 chạy trên stack local bằng Chrome, Firefox, Safari. Trượt thì bỏ cờ `Secure` chỉ khi origin là loopback (security-reviewer duyệt). **Kết quả đến 2026-12-22 (còn mở):** Safari 27.2 thật (qua `safaridriver`, chưa kiểm cửa sổ thường), Chrome 159 thật, Chromium 156 và WebKit 27.2 của Playwright trên macOS 27.2.1, và Firefox 157 của Playwright trên Linux arm64 đều giữ cookie ở cả `127.0.0.1` và `localhost`; WebKitGTK 27.2 trên Linux bỏ cookie (PM đã quyết không đổi sản phẩm). Firefox bản phát hành không chạy: PM chọn không cài, kết quả Firefox của Playwright trên Linux đứng thay (5B-02). Phần còn mở là WKWebView, kiểm cùng ĐX-54 khi làm vỏ Tauri. Bảng từng trình duyệt ở ADR-0010, ghi chú 2026-12-22. **Bổ sung cùng ngày:** Safari 27.2 thật trên macOS 26.7.3 và 15.8.3 (runner GitHub) **bỏ** cookie ở cả hai địa chỉ; cookie đối chứng được giữ. PM-13 (a) có hiệu lực: sửa đổi WB-003, security-reviewer duyệt.

Các điểm **Chưa xác minh** còn lại trong mục 01 đến 08 không chặn P0 và được chốt trong ticket triển khai hoặc bởi security-reviewer: tên crate và gói sinh kiểu (02 §6.4), tham số Argon2id, phiên bản ASVS và mã OWASP LLM (08 §11, §14), Landlock trong WSL2 (sau P0), lớp lỗi clone kiểu CVE-2024-32002 (04 §9.1, security-reviewer), `RLIMIT_AS` với CLI dựa trên Node (SP-08), biến môi trường tắt traffic không thiết yếu của Claude Code và danh sách file cấu hình agent đầy đủ (SP-02). Log vi phạm của Seatbelt đã đóng bởi SP-01: `/usr/bin/log stream` với predicate `sender == "Sandbox"` thấy từng thao tác bị từ chối, phải lọc thêm theo tên tiến trình (mục 08 §5).

## Chưa có câu trả lời duyệt

**Đã đóng ngày 2026-12-15 bằng ĐX-67.** Câu trả lời nguyên văn của PM: "ĐX-67: duyệt các điểm còn proposed của ADR-0001 đến ADR-0007, approve WB-001". Mọi điểm dưới đây chuyển sang accepted (PM, 2026-12-15, ĐX-67) trên dòng Status của ADR tương ứng và ở `00-overview.md` §3. Duyệt không xoá điều kiện spike đã gắn: ADR-0001 phần 4 chờ SP-02 cho sự kiện về CLI (ĐX-49), phần 5 là spike SP-05 và cổng G2 (ĐX-52); ADR-0002 connector proxy công ty chờ SP-04 (ĐX-51); ADR-0003 điểm 6 là SP-01 (ĐX-47, ĐX-48), `container` trên macOS và Windows chờ S-09 (ĐX-56), phần Linux chờ SP-08 (ĐX-55); ADR-0004 điểm 4 là SP-06 và cổng G3 (ĐX-53). Cùng câu trả lời, PM duyệt `docs/specs/WB-001.md` với mọi mặc định khuyến nghị; OQ-1 của spec đó được trả lời bởi ĐX-67, nên G1 không còn chờ câu hỏi này. Phần B của WB-001 chuyển sang `docs/specs/WB-002.md`, chờ tài nguyên PM cấp. Danh sách dưới đây giữ nguyên để truy vết.

**Quyết định thay PM (advisor) 10 (2026-12-26): chấp nhận phần "không chép .env" của WB-010 (file mà git bỏ qua).** Bằng chứng ở `WB-010.md`, mục "Files that git ignores, results": run 51892258081, lần chạy đầu, trial commit `1d79233`, cây `02ca4eee`, mười một job xanh. Job `linux` (git 2.47.3) và `macos` (git 2.56.1) chạy trên đúng cây đó; `d_ignored` đạt 6/6 ở cả hai, và phép so với git thật (10.000 mẫu luật, 80.504 file) không lệch file nào. Sandbox Linux 28 và container 26 (Docker và podman) đạt. Security-reviewer và code-reviewer chấp nhận. Hai lần đỏ trước đó đã được tìm nguyên nhân và sửa, không chạy lại cho xanh: git 2.47.3 đọc `a**/b` khác git mới (thêm luật G9, từ chối các dòng đó); một lỗi chạy đua trong hàm hỗ trợ của bài kiểm trên macOS.
- Không có tiêu chí đã duyệt nào bị làm yếu đi: mọi luật mới đều là từ chối. ADR-0030 chuyển sang "accepted".
- Hệ quả mới, PM cần biết: một dòng G9 trong file ignore toàn cục của chính người dùng làm mọi lần chạy trên node đó dừng cho tới khi dòng được viết lại (`deploy/README.md` nói cách viết). Repo bare nằm trong thư mục nguồn được chép như thư mục `.git` (có lịch sử, không có cấu hình, remote, log, hook); repo bare đã commit làm dữ liệu kiểm thử trông như bị sửa; worktree trỏ vào `.bare` bằng đường dẫn tương đối không chạy trong bản sao; `--separate-git-dir` trong nguồn: `git status` lỗi trong bản sao (chưa đo).
- Việc phải làm trước M4 (ngoài danh sách ở quyết định 9): phát hiện việc xoá file bị bỏ ra và cả `config` đổi của repo bare đã commit trước khi nhận commit hay bản vá của agent; mỗi lần đổi phiên bản `gix-ignore` hay `gix-glob` chạy lại I-2 với một git cũ và một git mới và xem lại từng chốt chặn; macOS cần luật riêng về chữ hoa chữ thường của tên repo bare trước khi mở hồ sơ macOS.
- Chưa chạy hoặc chưa chứng minh: CLI thật, máy Linux thường, arm64, thiết bị làm `.gitignore` và `/etc/gitconfig` thật (cần root), tên không phải UTF-8 trên macOS, git 2.34.0, thử phá mã trên Linux.
- PM có thể đảo quyết định này. Chưa có đường giao việc thật nào khởi động worker.

**Duyệt lần 49 (PM, 2026-12-26): làm phần khác trước, để phần dở lại sau.** PM viết nguyên văn: "làm phần khác trước, note các phần còn dở lại làm sau".
- Hoãn, chờ PM (không làm nữa cho tới khi PM trả lời): phần E của WB-010 (API key, trần chi tiêu và trần số agent con, tài khoản thử, máy thử, lần chạy Claude thật, máy Linux thường), lời đề nghị cài target Linux trên máy PM (câu duyệt: "cho phép cài target Linux"), hai mục của lần 44 trước khi M4 giao việc (khoá lặp do bản sao khoá; PH-04), câu chữ mới của 10D-03.
- Việc khác làm trước: ticket cho M4 và cho nợ cần xong trước khi M4 giao việc; chỉ viết spec. Spec mới hay phạm vi mới vẫn do PM duyệt (lần 16 chỉ cho chọn giữa phương án đã trình), nên mã chỉ bắt đầu sau khi PM trả lời "approve WB-NNN".

**Duyệt lần 50 (PM, 2026-12-26): duyệt spec mới cũng hỏi advisor thay.** PM viết nguyên văn: "vẫn theo cách trước, hỏi ý kiến advisor duyệt thay cho anh".
- EM hiểu là: lần 46 nay cũng phủ cổng 1, duyệt một spec mới (WB-011, WB-012 và các spec sau). EM hỏi advisor, làm theo, ghi dưới nhãn "Quyết định thay PM (advisor)" và báo PM sau. Spec vẫn phải có kết quả đọc của product-analyst và solution-architect, và câu hỏi mở phải có phương án đã chọn.
- Giữ nguyên ngoại lệ của lần 46: API key, tài khoản thử, trần chi tiêu, lần chạy Claude thật; phát hành, giấy phép, hosted, thêm người, remote mới, viết lại lịch sử; việc trên máy của PM; hai mục của lần 44; câu chữ mới của 10D-03; lỗi mức cao chưa sửa, bỏ một biện pháp bảo mật, hay làm yếu một tiêu chí đã duyệt (một spec mới không được làm yếu tiêu chí đã duyệt).

**Quyết định thay PM (advisor) 11 (2026-12-26): duyệt spec WB-011 (M4, đường thành công) và WB-012 (nợ phải xong trước lần giao việc đầu tiên).** Căn cứ: lần 46 và lần 50. Spec do product-analyst viết, solution-architect đọc và chốt phần kỹ thuật (ADR-0031 đến ADR-0034), security-reviewer đọc ba vòng và chấp nhận; năm điểm mức vừa cuối của vòng ba đã được sửa vào chữ.
- Duyệt phần câu chữ của tiêu chí: WB-011 gồm 135 tiêu chí và 2 tiêu chí có điều kiện, WB-012 gồm 98 tiêu chí. Không tiêu chí nào đã duyệt bị làm yếu đi (nếu có, đã đẩy về PM). ADR-0031 đến 0034 vẫn "proposed" cho tới khi phần của chúng được nghiệm thu, như ADR-0030.
- Advisor quyết các câu có phương án khuyên dùng: 11-PM-5 (a) (thử luật của relay ở M4); 11-PM-9 (a) (route policy để M6 hoặc WB-013); 11-PM-4 (a) (màn hình chạy không nằm trong WB-011, một ticket web riêng WB-013, chưa mở); 12-PM-3 (a) (cờ rootful do admin cài đặt đặt, quyền `node.enroll_shared` có sẵn, một route ghi, không quyền mới); 12-PM-4 (a) (sau khi xoá bằng chứng không còn mã băm nào; thay dòng 122 của WB-009 theo hướng chặt hơn); 12-PM-5 (a) (M4 chưa có bước nào nhận commit hay bản vá của agent; điều kiện phát hiện việc xoá ở quyết định 9 và 10 theo sau ticket đầu tiên làm việc đó).
- Còn của PM (đã đánh dấu "PM" trong spec): 11-PM-1, 2, 3, 6, 7 và việc kiểm tay giao diện; 12-PM-1 (câu chữ mới của 10D-03), 12-PM-2, 12-PM-6 và 12-PM-7 (khoá cài đặt giữ chỗ và PH-04), 12-PM-8, 12-PM-9; và 12-R-1 (cách hiểu "trước khi M4 giao việc" của lần 44: có cho chạy build `failpoints` với agent giả trên máy dùng một lần hoặc trong tiến trình kiểm thử không). Quy tắc bắt đầu: một câu hỏi của PM chỉ chặn phần có tiêu chí sẽ bị đổi (không chỉ thêm) theo câu trả lời kia; 12-R-1 chỉ chặn các lần chạy `failpoints` của đường giao việc mới (tiêu chí [L], [K] và phần F của WB-011); 11-PM-7 chỉ chặn phần G.
- Không cắt WB-011 sang WB-014 lúc này; phần G ở yên như phần E của WB-010 (theo lần 49). Xem lại khi phần F được nghiệm thu.
- Trước khi xây phần C của WB-012, security-reviewer đọc lại ADR-0033 (điểm 4, 5, 11). Trước phần D của WB-011, kiểm tiêu chí của relay với `egress.rs`.
- Rủi ro đã nêu rõ cho PM (12-PM-6, 12-PM-7): sau M4, kẻ cướp phiên của node có thể đọc `DISPATCH_TASK`, lấy khoá nhà cung cấp của cả bản cài đặt và làm giả kết quả; cách xử lý là vô hiệu node và đổi khoá.
- PM có thể đảo quyết định này. Chưa có mã nào được xây từ hai spec này.

**Quyết định thay PM (advisor) 26 (2026-12-28): mở việc sửa mã kết thúc khi hết bộ nhớ trên podman, theo cách 1.** Căn cứ: lần 46, 49 và 50; advisor được hỏi sau khi lần đo SP-09 thứ ba có kết luận hợp lệ.
- Quyết định này thay đúng câu "Chưa đổi mã backend: cần xác nhận một spec đã duyệt phủ việc này (12E-11 treo ở 12-PM-2 chưa có trả lời) trước; nếu chưa phủ thì chờ PM" của quyết định 24. Tiêu chí A đến I và các thay đổi câu chữ của `docs/specs/WB-012-podman-memory-kill.md` được nhận; việc P3 đến P6 được mở cho cách 1 (bộ theo dõi `memory.events` gắn trước khi agent chạy).
- Số đo (run 52266766625, đọc từ dòng `VERDICT`): cách 1 không hụt lần nào trong 631 lần hợp lệ, cách 2 không hụt trong 366, không có kết luận sai ở lần đối chứng. Giới hạn phải nói rõ: ở khoảng cách như run đỏ (dưới 1,5 ms, có tải) chỉ có 30 lần, nên tỷ lệ hụt thật ở đó vẫn có thể tới khoảng 9,5%, không phải 0,5%; và bài đo dùng bộ quan sát riêng, không phải mã sản phẩm.
- Điều kiện: security-reviewer đọc bản cuối và thiết kế của P3 trước khi viết mã; một lần hụt phải kết thúc như hôm nay (`worker.crashed`), không bao giờ thành kết quả sai khác; P3 ở mức critical.
- Security-reviewer đã đọc bản cuối cùng kết quả đo và nhận, với một thay đổi đã đưa vào: bài đo theo dõi hai tệp (`memory.events` của scope và của cgroup con), nên sản phẩm cũng phải theo dõi cả hai; tệp con chỉ đánh thức, không bao giờ là bằng chứng.
- Hồ sơ `container` vẫn bị giữ nghiệm thu. Để gỡ cần đủ: bài kiểm của sản phẩm trên podman ép đúng hai lần giết (P4), một lần đo khoảng cách ngắn qua chính launcher của sản phẩm (P8, ít nhất 59 lần dưới 2,5 ms không hụt), `t10d` và `t12e10k_` xanh trên podman, và một quyết định ghi lại. Nếu bài đó hụt, ghi lại, không chạy lại, và chuyển sang cách 2 qua ADR.
- Không trả lời 12-PM-2; câu đó vẫn của PM. PM có thể đảo quyết định này.
- Cùng ngày, run `main` 52281200422 (commit `cfa2b62`) đỏ ở `t12e10k_` trên podman theo một kiểu KHÁC: sản phẩm báo đúng `limit.memory`, kernel chỉ giết agent (log kernel: 1 lần giết của scope này, 0 lần không rõ), nhưng bài kiểm chỉ biết bộ đếm lấy mẫu mỗi 50 ms nên không thấy lúc chạm giới hạn. Lỗi của bài kiểm, có từ trước phần chẩn đoán; đã thêm log kernel làm bằng chứng. Run đó vẫn ghi ĐỎ ở job ấy, không chạy lại, và không tính vào ba run đỏ vì mã sai.

**Duyệt lần 52 (PM, 2026-12-28): mở phần B, C của WB-011 và duyệt WB-013.** PM viết nguyên văn: `"11-PM-1: (a)" và "11-PM-1, 403: (i)", "12-PM-1: (a)" hoặc "(b)", và "approve WB-013"`.
- EM hiểu là ba câu trả lời: "11-PM-1: (a)" (M4 chỉ tính đường thành công và các ca không cần thử lại, hết hạn lease hay lần thử thứ hai; phần còn lại, kể cả AT-03 (e), ghi NOT RUN tới M5); "11-PM-1, 403: (i)" (giữ ca 403 của AT-13, ghi NOT RUN tới khi có vai trò thiếu `evidence.read`; 11E-15a là bài kiểm đơn vị); "approve WB-013" (Gate 1 của màn hình chạy, 86 tiêu chí).
- 12-PM-1 CHƯA được trả lời: tin nhắn nêu cả (a) và (b). Phần D của WB-012 vẫn chờ một lựa chọn. EM đọc lại cách hiểu này cho PM trong báo cáo cùng ngày.

**Quyết định thay PM (advisor) 25 (2026-12-28): bắt đầu đợt 3 bằng phần B của WB-011 theo bản tách đã có.** Căn cứ: lần 46, 49, 50 và 52; advisor được hỏi sau khi PM trả lời.
- Thứ tự: 11B-T0, T1, rồi T2 và T3; T4 sau lần đọc bảo mật của mục 3.7; T5 (bài kiểm) sau khi phần chẩn đoán bộ nhớ đã vào `main`. Security-reviewer đọc 3.3, 3.5, 3.7 của `WB-011-tasks-2.md` và ADR-0031 trước T2, T3, T4. Phần A của WB-013 dùng chung `dto.rs`, `openapi.json` và `schema.d.ts` nên đi sau T0. Kiến trúc sư tách phần C của WB-011 và WB-013.
- Tên cộng thêm được duyệt: trường `waitingReason` cùng danh sách mã đóng của mục 3.3, tên hành động audit `run.dispatch_denied`, công tắc thử `WB_TEST_DISPATCH` (chỉ có trong build `failpoints`). Không có quyền, vai trò, route, loại sự kiện hay mã lỗi HTTP mới.
- Hai điểm còn treo của quyết định 15 theo phương án khuyên dùng, báo PM vì chúng giới hạn bản cài mặc định: (a) tổ chức chưa đặt chính sách thì không được dùng `process`, và M4 chưa có route đặt chính sách, nên người dùng M4 chỉ có `container`; (b) không bật `WB_API_KEY_TO_PERSONAL_NODES` thì không lần chạy nào tới node cá nhân.
- Vẫn đóng: 11B-06, 11B-08, 11B-12, 11B-14 và ca [K] của 12A-14 được viết nhưng ghi NOT RUN tới "12-R-1: (a)"; mã của phần D theo H2 đến H5 của `WB-011-tasks-d.md`; phần E; phần D của WB-012; bản nháp podman. Hồ sơ `container` vẫn bị giữ nghiệm thu.
- PM có thể đảo quyết định này.

**Duyệt lần 51 (PM, 2026-12-28): đẩy thẳng lên `main`, không mở pull request.** PM viết nguyên văn: "đẩy thẳng lên main chứ ko cần PR đâu".
- EM hiểu là: việc đã xong, đã qua kiểm cục bộ và đọc của security-reviewer và code-reviewer thì đẩy thẳng lên `main`; bằng chứng là run `main` trên đúng cây đó. Không còn PR cho việc của chính repo; PR của người ngoài vẫn cần người duyệt. Đẩy lên `main` hủy run `main` đang chạy, nên đợi run đó xong trước. Không có dòng ghi công AI; quét riêng tư các dòng thêm trước khi đẩy.

**Quyết định thay PM (advisor) 24 (2026-12-28): `t12e10k_` đỏ lần thứ hai trên podman, nguyên nhân đã xác nhận; hồ sơ `container` bị giữ; không chạy lại cho xanh.** Căn cứ: lần 46, 49 và 50; advisor được hỏi sau run `main` 52224548743 (commit `bd22ce5`).
- Run 52224548743: job `sandbox-container` đỏ ở `t12e10k_` trên podman (`d_container.rs:2934`, kết thúc `worker.crashed` với SIGKILL thay vì `limit.memory`); docker và 31 bài còn lại của job đạt. Log của kernel (đọc trong thông tin chẩn đoán đã gộp ở `8f4db12`) cho thấy kernel giết `claude-code` rồi khoảng 1 ms sau giết `wb-worker` trong cùng scope; chính worker gọi bộ giết khi cấp phát lúc trang của agent chưa được trả. Cả hai có `oom_score_adj` 200. Nguyên nhân ĐÃ XÁC NHẬN cho run này; với run 52104227392 vẫn chỉ là suy ra. Thay đổi `87000a2` (bỏ `.max`) không liên quan: bộ đếm `oom_kill` của máy là +2 cả trong vòng lặp lẫn sau khi kết thúc.
- Run đó vẫn ĐỎ ở job ấy; không chạy lại. Bằng chứng cho hai thay đổi đã đẩy cùng lúc (chẩn đoán 5A-34, tài liệu tách phần D) tính theo từng job: job `linux` (có bước quét 5A-64, `g_records`, kiểm tĩnh) và macOS thật sự chạy (cả hai đã đạt, dòng `12C-52a-event-part 1/1` có trong log macOS; hai job macOS bị hủy 0 bước được chạy lại theo mã job, `sandbox-container` không bị chạy lại); không bao giờ ghi "run xanh" cho run này.
- Tiêu chí 12E-10 không nêu mã kết thúc (mã `limit.memory` thuộc 12E-11), nên việc nghiệm thu 12E-10 không đổi; phát hiện thuộc về 12E-11 và giới hạn đã ghi ở `WB-010-tasks-d.md`. Theo quy tắc đã ghi, lần đỏ thứ hai chặn thêm việc nghiệm thu trên hồ sơ `container` cho đến khi chẩn đoán xong.
- Security-reviewer xếp mức TRUNG BÌNH, không cần advisory riêng: giới hạn bộ nhớ vẫn giữ, không biên nào vỡ; mã kết thúc sai và có thể bị thử lại (chưa có mã thử lại nào chạy trước M5; tối đa 2 lần thử lại mặc định, 10 do tác giả đặt, và chỉ với tác vụ idempotent); bằng chứng của lần chạy đó mất vì worker không kịp công bố tệp nên workspace bị xoá (sự kiện đã ghi vẫn còn). Cách sửa không được: tắt OOM kill, đặt `OomScoreAdj` để che worker, tăng giới hạn hay swap, đoán từ mã 137, lấy tín hiệu từ nguồn agent ghi được, làm `worker.crashed` không thử lại ở mọi nơi.
- Hướng sửa (kiến trúc sư, 2026-12-28): daemon đọc bộ đếm out-of-memory của scope container từ phía máy chủ và chỉ đặt `limit.memory` khi có bằng chứng đó, sau một lần đo trên podman và Docker (cần máy podman: chỉ chạy trên CI, nhánh `wip` có workflow riêng như SP-08, không bao giờ vào `main`). Chưa đổi mã backend: cần xác nhận một spec đã duyệt phủ việc này (12E-11 treo ở 12-PM-2 chưa có trả lời) trước; nếu chưa phủ thì chờ PM. Câu chữ dự phòng cho 12E-11 trên podman thuộc PM, CHƯA hỏi.
- Ghi vào danh sách báo PM: job `sandbox-container` đỏ không ổn định, đã có nguyên nhân; hồ sơ `container` bị giữ.
- Lần đo SP-09 thứ hai (run 52247209728): đã ép được đúng hình dạng của run đỏ, hai lần giết cách nhau 1 đến 9 ms. Kết luận theo quy tắc đặt trước là CHƯA ĐỦ MẪU (VOID), không phải đạt: cần 100 lần hợp lệ mỗi phép đo, chỉ có 84 (cách 1, rảnh), 52 (cách 1, có tải) và 48 (cách 2, có tải). Trong các lần hợp lệ đó không có lần hụt nào, và 150 lần đối chứng không có kết luận sai; đọc lúc pid 1 chết hụt 26/52 khi có tải. Ngưỡng không bị hạ; một run mới, lớn hơn, lấy mẫu riêng và không cộng dồn số cũ. (Job kết luận của run này báo xanh dù kết luận là VOID: lỗi của script đo, đang sửa; phải đọc dòng `VERDICT`, không đọc màu của run.)
- Lần đỏ thứ ba (2026-12-28, run `main` 52244171949, commit `c875e6a`, chỉ đổi tài liệu): trên podman, lần này đỏ bài `t10d_the_limits_of_memory_and_of_the_size_of_a_file_hold` của WB-010 (tiêu chí 10D đã nghiệm thu; `d_container.rs:2302`, `["worker.crashed"]` thay vì `["limit.memory"]`), còn `t12e10k_` trên podman đạt ở run đó. Cùng kết quả sai, nên cùng nguyên nhân được suy ra (worker bị giết cùng agent); bài này chưa có thông tin chẩn đoán của kernel nên chỉ là suy ra. Vậy đã có ba run `main` đỏ vì cùng một kết quả sai trên podman (52104227392, 52224548743, 52244171949), trên hai bài khác nhau, trong khi nhiều run khác của cùng ngày xanh: lỗi này không hiếm, và nó chạm cả tiêu chí của WB-010.
- Kết quả đo SP-09 (nhánh thử `wip/sp-09-podman-oom`, run 52232981975 trên máy chủ của GitHub, podman 4.9.3, Docker 28.0.4, nhân 7.0; workflow chỉ nằm trên nhánh đó, không bao giờ vào `main`): hai cách đều ĐẠT quy tắc của bài đo. Cách 1 (daemon gắn trước một bộ theo dõi sự kiện lên `memory.events` của scope và một pidfd của pid 1, đọc khi có sự kiện): 300 lần rảnh và 300 lần có tải, 0 lần hụt, 0 kết luận sai ở 150 lần kiểm đối chứng (ba loại, mỗi loại 50). Cách 2 (cgroup cha riêng cho mỗi lần thử, đọc sau khi container mất): 300 lần có tải, 0 hụt, 0 kết luận sai. Docker: 50/50 có dấu `OOMKilled`. Hai điều phải nói rõ: (a) đọc ngay lúc pid 1 chết KHÔNG đáng tin (hụt 3/300 khi rảnh, 190/300 khi có tải), nên chỉ cách theo dõi sự kiện đến trước mới dùng được; (b) khoảng cách giữa hai lần giết trong bài đo ít nhất là 3,4 đến 6,2 giây, không phải khoảng 1 ms như ở run đỏ, nên bài đo chưa tái hiện đúng hình dạng đó: với cách 1 bộ theo dõi thức dậy ở lần giết đầu, trước khi worker chết, nhưng việc đọc kịp trong 1 ms CHƯA được chứng minh. Bước tiếp theo (kiến trúc sư, devops): một lần đo thứ hai ép khoảng cách xuống dưới 10 ms, rồi mới viết tiêu chí và giao việc cho backend. Chưa đổi mã sản phẩm; việc sửa mã vẫn cần quyết định đã ghi hoặc câu trả lời của PM.
- PM có thể đảo quyết định này.

**Quyết định thay PM (advisor) 23 (2026-12-28): gộp pull request #23 (đóng các mức thấp của rào chắn máy), ghi kết quả đọc mã của #20 và #21, chẩn đoán 5A-34, bản tách phần D thành tài liệu, danh sách việc mở khoá của đợt 3.** Căn cứ: lần 46, 49 và 50; advisor được hỏi sau run `main` của T19 (xanh, macOS chạy thật, dòng `12C-52a-event-part 1/1` có trong log của cả hai máy).
- Pull request #23: bỏ một khối của `g_records.rs` đúng theo cấu tạo, bài con `t12e20_guard_machine_child` từ chối chạy khi một biến của rào chắn được đặt, chú thích của `guard_machine()` và của `check.sh` sửa cho đúng. Run 52154549695 trên đầu `9d65366` xanh cả macOS; security-reviewer và code-reviewer đều nhận. Mức thấp tuỳ chọn còn lại: `GUARD_VARIABLES` trong `harness_selftest.rs` là bản chép tay tên biến của `support/sandbox.rs`; lần sau thêm biến thì import từ `guard_allows`.
- Code-reviewer đã đọc #20 và #21 sau khi gộp: không có gì phải sửa gấp. Các mức thấp gom vào một nhánh nhỏ sau (bỏ `.max(kills_sampled)` ở nhân chứng `oom_kill`, thêm `read_out(` và `StopGate(` vào danh sách từ của bài quét, sửa 51 thành 52 ở `WB-012.md`, chú thích `nodes.spec.ts`). Phát hiện đáng kể: trường hợp podman "worker bị giết thì báo `worker.crashed`" đã là giới hạn được ghi trong `WB-010-tasks-d.md` và nằm trong mã của `contained.rs`; kiến trúc sư phải quyết hoặc đóng giới hạn trong sản phẩm hoặc định nghĩa 12E-10 chấp nhận gì khi worker là nạn nhân. Bài kiểm giữ nguyên nghiêm ngặt; không nới. Đổi một tiêu chí đã nghiệm thu là việc của PM.
- Chẩn đoán 5A-34 (WebKit, `tree.spec.ts`): chỉ thêm thông tin khi lỗi (che chuỗi truy vấn và chuỗi dài trước khi cắt), không đổi khẳng định nào, không đoán nguyên nhân; chưa chứng minh gì về nguyên nhân gốc. Gộp bằng pull request riêng sau #23.
- Phần D của WB-011 được tách thành 35 tác vụ dưới dạng tài liệu (`WB-011-tasks-d.md`) cùng danh sách việc mở khoá của đợt 3; security-reviewer nhận như tài liệu. Chưa có tác vụ mã nào của phần D được bắt đầu: quyết định 15 vẫn giữ phần D cùng B, C, E và chờ "11-PM-1: (a)". ADR-0034 chưa được nhận bởi lần đọc này.
- Không tiêu chí nào đổi trạng thái. PM có thể đảo quyết định này.

**Quyết định thay PM (advisor) 22 (2026-12-28): gộp T19 (bỏ hash khỏi tham chiếu kết quả), pull request #20 và #21; 12C-52 vẫn MỘT PHẦN.** Căn cứ: lần 46, 49 và 50. Việc gộp T19 trễ một ngày so với ngày xây (2026-12-27); kết quả được ghi trong `docs/specs/WB-012.md` trước khi gộp.
- T19 gồm T19a (backend), T19b (qa) và T19c (kiến trúc sư); mục 11 của `change-procedure.md`; phiên bản workspace lên 0.1.1. Bằng chứng: run 52131004418 trên đầu pull request lúc đó (`6e21476`; các commit sau chỉ đổi tài liệu và đưa vào hàm hỗ trợ e2e `375902f` từ main, không có tệp Rust, script hay deploy nào khác); run của đầu cuối là 52144424215. Security-reviewer đã đọc văn bản và bản sửa mã, code-reviewer đã đọc bản sửa mã (2026-12-27, nhận, chỉ có mức thấp). Hai bản đọc vòng cuối (2026-12-28, đầu `edd4b45`): security-reviewer nhận, code-reviewer nhận, mỗi bên ba mức thấp; các mức thấp về văn bản đã sửa trong commit gộp. Còn mở một mức thấp về script (cả hai cùng thấy): `chk_check_sh_12c` trong `scripts/pipeline-check.sh` đếm đúng chữ `t12c52a_`, nên một khoá dựng bằng vòng lặp (`t12c${i}`) lọt qua; đóng khi các khoá của phần C được thêm vào `check.sh`.
- Pull request #20: thêm thông tin chẩn đoán cho `t12e10k_`. Pull request #21: sửa hàm hỗ trợ của bài e2e Firefox `8E-11` (commit `375902f`).
- 12C-52 vẫn một phần: mới chứng minh nửa sự kiện của (a), tức worker và daemon không ghi hash vào tham chiếu kết quả. Các cột của (a) chờ phần C và E của WB-011; nửa (b) chờ lệnh của phần C của WB-012. 12C-01 đến 12C-51 và 11E-21 vẫn NOT RUN. Không tiêu chí nào khác đổi trạng thái; Cut 2 giữ nguyên như quyết định 21.
- Bài kiểm đỏ không ổn định (cùng danh sách với `t12e10k_` và 5A-34): Firefox `8E-11` (`apps/web/e2e/nodes.spec.ts`) đỏ một lần trên máy linux của GitHub, run `main` 52116790741, `Expected: 0, Received: -1` ở bộ đếm yêu cầu đang mở. Nguyên nhân CHƯA xác nhận: có thể một yêu cầu được báo kết thúc hai lần, hoặc một yêu cầu bắt đầu trước khi gắn bộ nghe. Không tái hiện được trên máy của người bảo trì vì Firefox không khởi động ở đó. Bản sửa (`375902f`) theo dõi các yêu cầu đang mở bằng một `Set` theo từng yêu cầu; CHƯA chứng minh là hết lỗi, một run xanh không phải bằng chứng. Đỏ lần thứ hai thì phải chẩn đoán trước khi nghiệm thu thêm phần web.
- Đưa vào danh sách sẽ báo PM: từ bản 0.1.1, mỗi node dùng hồ sơ `container` phải dựng lại image của worker và chép dòng `image` mới vào `daemon.toml`; nếu không, node báo `version_differs`.
- PM có thể đảo quyết định này. Quyết định kế tiếp mang số 23.

**Quyết định thay PM (advisor) 21 (2026-12-27): phê chuẩn lại quyết định 20 và các việc nhỏ theo nó.** Căn cứ: lần 46, 49 và 50. Quyết định 20 được ghi trước khi hỏi advisor (lỗi quy trình của EM) và được advisor phê chuẩn sau; từ nay không đánh số quyết định là của advisor trước khi hỏi. Tiêu chí 12C-52 chỉ THÊM một bài kiểm cho quy tắc của câu trả lời 12-PM-4 (a) của chính PM ("không hash nào còn lại"), nên advisor duyệt dưới uỷ quyền lần 50, như quyết định 12 và 13 đã làm với tiêu chí chặt hơn: nay nằm trong khoảng 12C-01 đến 12C-52 (tổng 121). Việc 6 của mục 2.2 (bỏ hash khỏi tham chiếu kết quả trước đợt 4) được duyệt làm dòng kế hoạch; nó đổi hợp đồng nên vẫn cần văn bản việc của kiến trúc sư, mục trong `change-procedure.md` và một lần đọc bảo mật trước khi viết mã. Cut 2, nói một lần: mọi việc của đợt 2 đã xong; mọi tiêu chí của mục 5 đã nghiệm thu hoặc "một phần" đúng như kế hoạch ghi; mục còn mở duy nhất là chạy 12E-20 trên máy Linux thường (câu hỏi 12-PM-8). Đợt 3 chờ 11-PM-1 và một bản tách việc; phần D chờ 12-PM-1; WB-013 chờ "approve WB-013".
- Lỗi mới của một tiêu chí đã nhận (ghi nhận, chưa kết luận): `t12e10k_` (12E-10, hồ sơ `container`) đỏ một lần trên podman ở run `main` 52104227392 (worker bị báo `worker.crashed` thay vì `limit.memory`, hai lần OOM trên máy thay vì một); đã xanh ở bốn run podman trước và mọi run docker. Nguyên nhân chưa tái hiện: có thể worker bị kernel giết cùng agent và bài thử lỡ bộ đếm trong một khoảng 50 ms; có thể là khoảng trống của sản phẩm (podman không phân loại được worker chết trong sự kiện hết bộ nhớ). Bài thử giữ nguyên yêu cầu nghiêm; việc sửa thêm chứng cứ chịu được lúc dọn dẹp và in `dmesg`. Nghiệm thu 12E-10 giữ nguyên trên các lần xanh, kèm ghi chú này; lần đỏ thứ hai là phát hiện sản phẩm cần chẩn đoán trước khi nghiệm thu thêm cho hồ sơ container.
- Kiểm sau khi đẩy quyết định 20 (cây `580ccd0`): `g_records` 23, `ci01_deps` 18, `ci02_modules` 15, `ci03_writers` 26, `ci06_migrations` 7, `wb-domain` 162 và các bộ khác đều xanh, `pipeline-check.sh static` 104/104; chạy `main` của commit này theo dõi tiếp.
- PM có thể đảo quyết định này.

**Quyết định thay PM (advisor) 20 (2026-12-27): tài liệu đợt 2: 11D-T0 và văn bản T16 (ADR-0033) đã được security-reviewer đọc và nhận; ghi một việc mới cho đợt sau.** Căn cứ: lần 46, 49 và 50. Chỉ có tài liệu, không có mã. 11D-T0: danh sách xung đột (C1 đến C10) giữa tiêu chí relay phần D của WB-011 và proxy hiện có đã được kiểm với mã và nhận; không mục nào làm yếu tiêu chí đã duyệt; các ghi chú của lần đọc bảo mật là đầu vào cho việc tách phần D. T16: văn bản trả về một lần vì một hash của bằng chứng đã bị xoá còn nằm trong tham chiếu kết quả của `EXECUTION_COMPLETED`; đã sửa (điểm 13 của ADR; đổi hợp đồng KHÔNG làm trong ADR mà là việc riêng, mục 6 của phần 2.2 trong kế hoạch, xong trước phần C của WB-011; đồng thời bỏ SHA-256 của đối số công cụ bị cắt ở `docs/p0/03`). Thêm tiêu chí 12C-52 (không hash nào của chỗ khớp còn trong sự kiện hay cột khác) đánh dấu CHƯA được PM duyệt, nên chưa vào các khoảng "12C-01 đến 12C-51". Phần lệnh của WB-012 phần C vẫn chờ 12-PM-9. Chữ `submitter_not_allowed` đã được đọc và nhận.
- Chưa làm (ghi để tách phần D): C1 máy chủ anh em của nhà cung cấp còn đi qua CONNECT khi allowlist có `*.anthropic.com`; đường thoát dữ liệu qua công cụ của nhà cung cấp; danh sách cố định cho `anthropic-beta`; vị trí ổ cắm relay (trong `run/` của thư mục làm việc, nếu không thì đổi 10D-03 là việc của PM).
- PM có thể đảo quyết định này.

**Quyết định thay PM (advisor) 19 (2026-12-27): gộp bước 4 của đợt xây thứ hai (T13b, chốt chặn ở mọi bài đổi cấu hình máy); 12E-20 nghiệm thu MỘT PHẦN; Cut 2 chưa đủ.** Căn cứ: lần 46, 49 và 50. Bằng chứng: pull request #19, run 52090737501 trên commit `a62cbca`, 11 job xanh (chỉ `service-macos` bị huỷ 0 bước ở lần đầu và được chạy lại riêng; lần chạy trước của `acaa3a6` cũng xanh). Security-reviewer đọc cây chưa commit trở thành `acaa3a6`: không có phát hiện nghiêm trọng, cao hay trung bình (bốn mức thấp, đã sửa); code-reviewer đọc `acaa3a6`: hai phát hiện trung bình (chữ vận hành của bước 3 chưa được kiểm; chưa có bài chứng minh `guard_machine()` tự nó từ chối), đã sửa ở `a62cbca`. Cả hai đọc lại phần sửa từ `acaa3a6` đến `a62cbca` trước khi gộp. Kết quả đã ghi trong `docs/specs/WB-012.md` trước khi gộp.
- 12E-20 nghiệm thu một phần: đã chứng minh bằng bài chạy trên mọi máy rằng chốt từ chối khi thiếu tuỳ chọn (kể cả một tiến trình con phải từ chối), chốt không bị làm yếu, chữ vận hành nêu đủ mọi thay đổi (địa chỉ `198.51.100.53/32` trên `lo`, cổng khởi đầu 53, tên máy `a.z...test`, `b.z...test`), mọi bài đổi máy đều gọi chốt đầu tiên (quét mã nguồn, một tệp `d_*.rs` mới cũng bị buộc). Phía "nhận khi có tuỳ chọn" của `guard_machine()` chỉ dựa trên đầu vào giả của bài thử (lần chạy `proc_visibility` dùng bản chốt riêng của daemon). CHƯA chạy: chạy `sandbox-check.sh` hoặc `container-check.sh` với tuỳ chọn trên một máy Linux thường, cần máy của câu hỏi 12-PM-8; bằng chứng đầu tiên sẽ tới cùng 12F-01.
- Giới hạn đã ghi: bài quét là văn bản (không thấy macro, `unsafe fn`, thư mục con, hàm cục bộ che tên `guard_machine`); chốt riêng của các bài trong `crates/wb-daemon/tests` thuộc T13a và không nằm trong bài quét này.
- Cut 2: mọi tiêu chí của mục 5 trong kế hoạch đã nghiệm thu hoặc "một phần" đúng như kế hoạch ghi (12E-13), trừ việc chạy 12E-20 trên máy Linux thường (chưa chạy). Cut 2 CHƯA đủ vì còn việc của đợt 2: 11D-T0 (danh sách xung đột của tiêu chí relay với `egress.rs`, kiến trúc sư và security-reviewer, không có mã) và việc đọc văn bản T16 (ADR-0033). T6, T17, T18 đã xong và đã báo ở bước 1. 12B-24, 12B-25b, 12B-27a thuộc đợt 3 và cổng.
- Việc kế tiếp (không chờ PM): 11D-T0 và việc đọc T16 (đợt 2); cập nhật `change-procedure.md` mục 10 (b) do kiến trúc sư (còn nợ); rồi đợt 3 cần kiến trúc sư tách việc và một quyết định kế hoạch trước, các phần phụ thuộc câu trả lời 11-PM-1 chờ PM. Việc cần PM giữ nguyên danh sách chờ (nay thêm 12-PM-8 vì nó giữ 12E-20, 12-PM-6 và 12-PM-7 vì cổng cần).
- PM có thể đảo quyết định này.

**Quyết định thay PM (advisor) 18 (2026-12-27): gộp bước 3 của đợt xây thứ hai (nửa `container` của 12E-07 và 12E-10, 12E-09 đủ, các sửa sau review); các tiêu chí 12E-01 đến 12E-10 nay đều đã nghiệm thu; Cut 2 chưa đạt.** Căn cứ: lần 46, 49 và 50. Bằng chứng: pull request #18, run 52072358023 trên commit `5b9b628`, 11 job xanh, đã chạy trên cả Docker 28.0.4 (rootful) và podman 4.9.3 (rootless) cho `container-check` (32 trên 32). Trước đó run của `a57b12b` bị huỷ do đẩy bản sửa sau review, không phải đỏ. Security-reviewer đọc cây chưa commit (F1 đến F7, đã sửa) và đọc lại `5b9b628`: không có phát hiện nghiêm trọng, cao hay trung bình; code-reviewer đọc `a57b12b` và log (sáu phát hiện, đã sửa). Kết quả đã ghi trong `docs/specs/WB-012.md` trước khi gộp.
- Nghiệm thu đủ: 12E-07 (cả `process` và `container`; giới hạn: chỉ UDP tới cổng 53 trên hai địa chỉ), 12E-10 (cả hai hồ sơ; giới hạn: container không báo `max_rss_bytes`, chứng cứ đỉnh là mẫu `memory.peak` của chính bài thử, swap luôn bằng 0 nên chưa thử trường hợp P9), 12E-09 (hồ sơ `process`, tiêu chí chỉ `[L]`; bom trong container chưa chứng minh; "bước đánh số" là các dòng trong tệp do agent ghi vì giao thức không có sự kiện bước). Cùng 12E-01 đến 12E-06, 12E-08, 12E-22 đã nhận ở lần 17: điều kiện 12E-01 đến 12E-10, 12E-21 và 12E-22 của "Gate before the first dispatch" đã đạt; cổng vẫn đóng (phần A đến D của WB-011 và phần C của WB-012, 12B-24, 12B-25b, 12B-27a, trả lời 12-PM-6 và 12-PM-7 của PM, đọc bảo mật bản gộp mở cổng; 12F-01 trên máy Linux thường trước khi gõ khoá, vì mọi lần chạy đến nay ở máy chủ GitHub). 12E-09: chữ của tiêu chí là "nhịp tim đi đúng giờ và lần thực thi thứ hai của node giữ tiến độ"; cách đọc ghi nhận: tiến độ = các dòng đánh số trong tệp do fake agent ghi, vì sự kiện nền tảng tiến độ gộp tối đa một sự kiện mỗi 2 giây nên bài thử không đếm được; đưa vào danh sách sẽ báo.
- Chưa nghiệm thu: 12E-13 (một phần, chờ 11C-16), 12E-20 (T13b), 12B-24, 12B-25b, 12B-27. Cut 2 chưa đạt.
- Lỗi chưa tái hiện: `t10d06` đỏ một lần; nguyên nhân khả dĩ nhất, tìm bằng đọc code và CHƯA tái hiện: bài thử chạy đua với việc worker chưa tới bước `ignore`. Đã sửa và thêm bài đối chứng `t10d06b_` (chứng minh cơ chế có thật, không chứng minh nó là nguyên nhân của lần đỏ đó). Một lần xanh không xác nhận nguyên nhân.
- Mức thấp để nhánh sau: `t12e10k_` bắt buộc đọc được `memory.peak` hoặc `max_rss_bytes`; bắt buộc có số đếm đầu của `memory.events` cha; nhánh "not compared" phải khẳng định tối đa một lần giết trên máy. Chưa chứng minh: khoá `machine_lock()` chưa từng bị tranh chấp, nhánh "not compared" chưa chạy.
- Việc kế tiếp (không chờ PM): T13b (chốt chặn ở các điểm gọi) và các mức thấp trên; sau đó các phần của WB-011 và WB-012 đợt 3 theo `WB-012-tasks-2.md`. Việc cần PM giữ nguyên danh sách chờ.
- PM có thể đảo quyết định này.

**Quyết định thay PM (advisor) 17 (2026-12-27): gộp bước 2 của đợt xây thứ hai (T9b, T11, T12a, T12b, T15 và các sửa); "Cut 1" của kế hoạch nay ĐÃ đạt, Cut 2 chưa.** Căn cứ: lần 46, 49 và 50. Bằng chứng: pull request #17, run 52056773646 trên commit `d479459` (cây `314c716af5a4`, trùng cây hợp nhất mà CI dựng), 11 job xanh ngay lần đầu, không phải chạy lại job nào. Trước đó từng nhánh có run riêng; hai lần đỏ được ghi trung thực trong `docs/specs/WB-012.md` (job `linux` của nhánh T9b đỏ một lần ở bài Playwright WebKit và được chạy lại TRƯỚC khi biết nguyên nhân, nguyên nhân chưa rõ; `t10d06` dưới Docker đỏ một lần ở nhánh T11, chưa rõ nguyên nhân, không tái hiện trên cây mới). Security-reviewer và code-reviewer đọc cây cuối: không có phát hiện nghiêm trọng hay cao; F1 đến F3 của security-reviewer đã đóng. Kết quả đã ghi trong `docs/specs/WB-012.md` trước khi gộp.
- Nghiệm thu: 12E-12, 12B-23, 12B-25a (có ghi giới hạn: ở 4096 MB không phân biệt được yêu cầu bộ nhớ bị bỏ; nhánh thời gian cho thấy yêu cầu được đọc), 12B-26, 12E-01 đến 12E-06, 12E-22 (khoá tấn công `pass=8 fail=0` trên `sandbox-linux`; 12E-06 chữ là "daemon not blocked", một lần chạy thứ hai trên cùng daemon chứng minh điều đó), 12E-08 (`pids.peak` 260 bằng `pids.max`, 6769 lần fork bị từ chối).
- Nghiệm thu một phần: 12E-07 và 12E-10 chỉ nửa hồ sơ `process` (tiêu chí nói "per profile"; nửa `container` cần T12c). 12E-09 một phần (nhịp tim và lần chạy thứ hai chứng minh; "bước đánh số vẫn giữ tiến độ" chưa phủ vì fake agent chưa có hành động phát bước theo thời gian). 12E-13 một phần (còn bản ghi audit, chờ 11C-16).
- Chưa nghiệm thu: 12E-20 (T13b và danh sách in còn mở; chưa nói tên địa chỉ `198.51.100.53` trên `lo` và cổng khởi đầu 53 trong văn bản vận hành và lệnh dọn). Cổng M4 (12E-01 đến 12E-10 đủ) vẫn đóng cho tới T12c và phần còn lại của 12E-09.
- Lệch so với kế hoạch, ghi nhận: các bài tấn công chưa từng được thấy đỏ trên cây trước T7 (chỉ có thử đột biến mức đơn vị của T7; security-reviewer chấp nhận cho riêng bài proxy); `check.sh` chưa có khoá cho bài đơn vị `t12e01_` đến `t12e06_`, `t12e22_`, `t12e18_`, `t12e20_`, `t12e21_` và `service-check.sh` in `PASS` cho 12E-09 (đáng in PARTIAL); các mức thấp khác ghi trong spec (đưa sang nhánh sau).
- Chỉ chạy trên máy này: `pipeline-check.sh static` 103/103.
- Chưa rõ nguyên nhân, đưa vào danh sách sẽ báo: `t10d06` dưới Docker (tiêu chí 10D-06 đã nghiệm thu; giả thuyết cần kiểm: ca "deaf" chỉ chờ `started` rồi giết daemon, chưa chắc worker đã tới bước `ignore`); Playwright WebKit 5A-34; một lần nộp bị khoá giữ chờ tới 15 giây rồi trả 500 và chưa có gì khôi phục một run bị bỏ lại ở `validating` (chờ bộ điều phối); archive project sau lúc nộp chưa được kiểm ở Validating (chưa có chức năng archive).
- PM có thể đảo quyết định này.

**Quyết định thay PM (advisor) 16 (2026-12-27): gộp bước 1 của đợt xây thứ hai; chỉ hai tiêu chí được nghiệm thu, "Cut 1" của kế hoạch CHƯA đạt.** Căn cứ: lần 46, 49 và 50. Bằng chứng: pull request #13, run 52007481102 trên commit `d1b87be` (cây `e71c4c5cfd0d`, trùng cây hợp nhất mà CI dựng), 11 job xanh; job `macos` bị huỷ 0 bước hai lần vì không có máy, chỉ job đó được chạy lại, lần thứ ba xanh. Security-reviewer và code-reviewer đọc vòng cuối, không còn phát hiện nghiêm trọng hay cao. Code-reviewer tính lại C1 đến C6 của `freeze.json` từ git, khớp (thay cho lời xác nhận của architect ở mục 10 của `change-procedure.md`). Kết quả ghi trong `docs/specs/WB-012.md` và `docs/specs/WB-011.md` trước khi gộp.
- Nghiệm thu: 12E-18, 12E-21 (dòng `ok` trên `linux` và `macos`).
- Đã xây, chưa nghiệm thu (chỉ có bằng chứng ở mức đơn vị; nghiệm thu khi chưa có bài kiểm chấp nhận T12a/T12b là làm yếu tiêu chí đã duyệt, việc đó thuộc PM): 12E-12, 12B-23, 12B-25a. Chưa chứng minh: 12E-13 (chưa có bài kiểm), 12B-26 (T9b chưa xây, mới có mã lỗi `validation.submitter`).
- 12E-20: chưa nghiệm thu (kế hoạch xếp vào Cut 2; T13b chưa xong; bước chứng minh trên job `sandbox-linux` chỉ mô phỏng, `container-check.sh` mới chứng minh phần từ chối). 12E-01 đến 12E-06 và 12E-22 [L]: chưa nghiệm thu; bài kiểm đơn vị của T7 xanh, thử đột biến trong bản sao riêng đều làm ít nhất một bài đỏ (danh sách tên bài trong spec); còn thiếu: byte từ server tới client trước phán quyết chưa đột biến, nhánh `Interrupted` chưa có bài kiểm.
- Kế hoạch (`WB-012-tasks-2.md` dòng 106) nói T12a và T12b "đã gộp" ở Cut 1: sai, hai việc này chưa có trong cây. Giữ nguyên chữ của dòng đó; việc kế tiếp là T12a và T12b.
- Chỉ chạy trên máy này (ghi rõ là cục bộ): `pipeline-check.sh static` 101/101; vòng kiểm T18 chạy 100 lần (kế hoạch ghi 200), không tái hiện được lỗi cũ; T17 chưa có phép kiểm "thấy đỏ trên mã cũ" nên phần đó chưa chứng minh.
- Bài kiểm `probe::tests::a_reset_after_the_send_is_a_close` có thể đỏ ngẫu nhiên trên macOS với lỗi `Invalid argument` (N1). Job `macos` đỏ trên `main` với đúng dấu hiệu này đã được chẩn đoán; dấu hiệu khác là lỗi mới. Sửa nằm trong commit tiếp theo (nhánh `wip/wb-wave2-followup`: N1, N2 đếm byte sau lần gửi lỗi, N3 hạn chót, chữ kế hoạch); N2 cần thử đột biến trước khi T11 dựa vào `received: 0`.
- Chưa chứng minh: bom thật dưới giới hạn cgroup (chưa có bài nào chạy bom), T9b, T11, T12a/b/c, T13b, T15, 11D-T0, arm64, Docker không root.
- Cần báo PM: một lần chạy hơn 1.500 luồng sự kiện trả lỗi 500 khi phân trang (con trỏ lưu sẽ sửa sau).
- PM có thể đảo quyết định này.

**Quyết định thay PM (advisor) 15 (2026-12-27): kế hoạch tách việc của đợt xây thứ hai (WB-012 và WB-011).** Căn cứ: lần 46, 49 và 50. Tệp: `docs/specs/WB-012-tasks-2.md`, `docs/specs/WB-011-tasks-2.md`. Đợt hai chỉ gồm việc không cần câu trả lời nào của PM (12B-23, 12B-25 nửa nộp, 12B-26, 12E-01 đến 12E-10, 12E-12, 12E-13 một phần, 12E-18, 12E-20 đến 12E-22, cùng văn bản ADR-0033). Phần B, C, D, E của WB-011 và phần C, D của WB-012 chờ PM (11-PM-1, 12-PM-9, 12-PM-1).
- Mã lỗi `validation.submitter` được duyệt là tên cộng thêm: `docs/p0/05` R4 buộc lý do của lần kiểm lại lúc Validating là mã `validation.*`; lúc E3 vẫn dùng `policy.revoked`.
- 12B-27 chia đôi: 12B-27a (E3) nằm trong Gate; 12B-27b (T9(b)) cần trạng thái Suspended của M5, ghi NOT RUN tới khi có. 12B-25 chia đôi tương tự 12B-21.
- 12E-05 giữ nguyên chữ (cũng chặn TLS tới địa chỉ IP trần). 12E-07: chữ của tiêu chí giữ nguyên; qa chỉ ra rằng ca bộ phân giải công cộng dựng được theo mẫu `t10c05` (địa chỉ vùng tài liệu trên `lo`, người nghe riêng, đối chứng không có hồ sơ), nên không còn ghi NOT RUN. 12E-08 đến 12E-10 chạy ở job `service-linux`. 12E-13 chỉ một phần cho tới 11C-16.
- Tiêu chí mới 12C-35 đến 12C-51 và 11E-21 chấp nhận khi security-reviewer xác nhận chúng bao đủ các điểm đã nêu (văn bản ADR-0033 đã đọc, ba điểm medium đã sửa); 12C-17 giữ nguyên.
- 12B-23 và 12B-24: mức tối đa áp cho mọi loại node (cách đọc chặt hơn); 12B-24 chứng minh trên snapshot đã nới tay. Không hỏi PM; ghi vào danh sách sẽ báo.
- 12-PM-9, khôi phục thư mục rồi `--orphans`: khuyến nghị (b) giữ cấm (12C-17 đã duyệt, chưa có thiết kế cho guard); ý security-reviewer (a) với guard ghi bên cạnh. Câu về file đánh dấu bị mất không còn là câu hỏi cho PM: security-reviewer chấp nhận cách gỡ thủ công (12C-49, 12C-51), không tiêu chí nào phụ thuộc; ghi vào danh sách sẽ báo.
- Phần B và C của WB-011 có thể bắt đầu chỉ với "11-PM-1: (a)"; riêng 11E-15a chờ câu "11-PM-1, 403: (i)". Dòng 110, 111, 113 của `WB-011.md` ("không cần PM") phải sửa cho khớp dòng 74.
- Điểm 10 và 11 của đợt ba (tổ chức không có chính sách có được dùng `process` không; `WB_API_KEY_TO_PERSONAL_NODES` phải bật để một lần chạy tới node cá nhân) chưa quyết; ghi vào danh sách sẽ báo PM vì chúng đổi những gì một bản cài mặc định chạy được.
- PM có thể đảo quyết định này.

**Quyết định thay PM (advisor) 14 (2026-12-27): nghiệm thu đợt xây đầu của WB-012 và WB-011 theo danh sách tiêu chí.** Căn cứ: lần 46, 49 và 50. Bằng chứng: pull request #12, run 51972678934 trên cây `08145c9af1da` (commit `dfe318e`), 11 job xanh (lần 1 xanh chín job, hai job macOS bị huỷ vì không có máy nên chỉ hai job đó được chạy lại, xanh). Security-reviewer và code-reviewer đã đọc vòng cuối, không còn phát hiện nghiêm trọng hay cao. Kết quả đã ghi trong `docs/specs/WB-012.md` và `docs/specs/WB-011.md` trước khi nghiệm thu.
- Nghiệm thu: 12A-01 đến 12A-07, 12A-09, 12A-12; 12B-01 đến 12B-05, 12B-20, 12B-22; 12E-14; 11A-01 đến 11A-15.
- Chưa nghiệm thu: 12A-08 (câu "không có khoá nào được yêu cầu" chưa có bài kiểm), 12A-10 (lần dừng sạch bình thường đã chứng minh; hai trường hợp ngoại lệ chờ PM, xem quyết định 13), 12B-21 (chưa có 12B-21b), 12A-11, 12A-13 đến 12A-15. Không tính chúng cho Gate.
- Chưa chứng minh: một bài kiểm của server (`a_token_needs_a_visible_scope_first_404_and_then_the_kind_403`) đỏ một lần trên cụm PostgreSQL thử trên máy PM, ba lần chạy lại xanh. Nhật ký cụm ghi `database "wb_t_srv_<pid>_0" already exists`: tên cơ sở dữ liệu thử trùng với một cơ sở còn sót từ lần chạy trước có cùng số tiến trình (lệnh xoá thất bại vì còn kết nối). Không phải mã sản phẩm; CI dùng cụm mới mỗi lần nên không gặp. Sửa tên thử (thêm phần ngẫu nhiên hoặc xoá bản còn sót) để sau, vì sửa bây giờ làm cây khác cây đã thử.
- Sau khi gộp vào `main`: ADR-0035 chuyển sang "accepted" trong một commit tài liệu riêng.
- PM có thể đảo quyết định này.

**Quyết định thay PM (advisor) 13 (2026-12-26): đợt xây đầu của WB-012 và WB-011, các điểm phát sinh khi xây.** Căn cứ: lần 46, 49 và 50. Người bảo mật và người duyệt mã đã đọc bản cuối của đợt, không có phát hiện nghiêm trọng hay cao chưa xử lý.
- Cho phép đẩy nhánh `wip/wb-wave1` lên kho công khai và mở pull request để chạy CI (việc thường, lần 46). Toàn bộ phần thêm vào của nhánh đã quét tên, thư mục cá nhân, khoá và trailer ghi công: sạch.
- Thêm tiêu chí chặt hơn, không làm yếu tiêu chí đã duyệt: WB-012 12B-23 đến 12B-27 (mức tối đa bộ nhớ và thời gian cho mỗi lần chạy; kiểm lại quyền `run.submit` của người nộp lúc Validating và lúc E3), nằm trong điều kiện trước khi gửi việc đầu tiên (đúng như phần "Gate" của WB-012 và `docs/p0/08` §3). Tổng 103 tiêu chí. Mã lỗi `validation.submitter` chỉ là đề xuất, chưa đặt tên cho tới khi được xây.
- Mọi route chỉ nhận thân request là một đối tượng JSON (`ApiBody::parse`); mảng lồng nhau trong chính sách agent hoặc spec bị từ chối bằng 422. Đây là sửa một điểm yếu có sẵn, do T2 phát hiện.
- Giới hạn do kỹ sư chọn, chưa có trong tài liệu duyệt trước, nay được ghi nhận: tối đa 50 task trong một định nghĩa, `maxRetries` tối đa 10, prompt tối đa 32 KiB, `subagents.maxDepth` tối đa 1 và bị từ chối khi tạo agent, thời hạn phê duyệt mặc định bị cắt xuống dưới thời hạn của task. Mức tối đa bộ nhớ/thời gian toàn hệ thống là mức nền cố định của `docs/p0/08` §3, chưa có route đổi trong M4.
- Nghiệm thu theo danh sách tiêu chí, không theo "phần A". Chưa nghiệm thu: 12B-21 (chưa có 12B-21b), 12A-11, 12A-13 đến 12A-15. 12A-08: câu "không có khoá nào được yêu cầu" chưa có bài kiểm (giao thức chưa có yêu cầu khoá), ghi là một phần. 12A-10 chỉ được chứng minh cho `process` và `container` bởi các job CI trên máy chủ.
- Đọc hẹp một tiêu chí đã duyệt, cần PM xác nhận: 12A-10 nói "trong 60 giây sau lần dừng sạch cả ba thư mục không còn"; bản xây xoá cả ba thư mục ngay khi bằng chứng đã được chép, nhưng nếu việc chép bằng chứng dùng hết thời gian dừng thì thư mục còn lại tới lần khởi động sau (đã ghi log; người bảo mật xem là chấp nhận được).
- PM có thể đảo quyết định này.

**Quyết định thay PM (advisor) 12 (2026-12-26): tách việc và bắt đầu đợt xây đầu của WB-012 và WB-011.** Căn cứ: lần 46, 49 và 50. Tệp nhiệm vụ: `docs/specs/WB-012-tasks.md`, `docs/specs/WB-011-tasks.md`, ADR-0035 (policy freeze, còn "proposed"). Security-reviewer chấp nhận T0 đến T3 và chặn 11A-T2 cho tới khi một điểm mức cao được ghi vào chữ (đã ghi: điền baseline vào tầng organization trước khi so sánh và gộp, rồi kiểm snapshot cuối với mọi trần).
- Đợt này gồm: một lần đổi hợp đồng cộng thêm (loại và chủ node trong `EnrollResponse`, `ignoredEntries`, giá trị `damaged`, ba mã `validation.*`), WB-012 phần A và B-1, WB-011 phần A. Nghiệm thu theo danh sách tiêu chí, không theo "phần A": 12A-13 đến 12A-15 chuyển sang phần B của WB-011, 12A-11 chờ 11-PM-2, 12B-21 chia đôi (12B-21b chưa chạy tới phần B).
- Đã quyết: mã `validation.*` là tên cộng thêm; chỉ thêm mã HTTP `input.unprocessable` (422) vì 11A-05, 11D-03 và 11D-25 đòi 422 mà `docs/p0/02` buộc `input.invalid` vào 400 (PM sẽ được báo). Khoá `Idempotency-Key` lặp với thân request khác trả 409 `conflict.duplicate` (đúng với `docs/p0/02`, bản nháp đầu của 11A-07 sai và đã sửa); "cùng thân" là cùng id định nghĩa và `inputs` bằng nhau theo `jsonb`.
- Hệ quả cần báo PM khi xong: sau khi cập nhật, mọi node đã ghi danh từ chối việc cho tới khi ghi danh lại (12A-04, theo thiết kế); ghi chú nâng cấp nằm ở T5 (`deploy/README.md`).
- PM có thể đảo quyết định này. Chưa có mã nào được xây.

Phát hiện khi ghi lần duyệt 2026-12-14: các điểm dưới đây vẫn "proposed (chờ PM duyệt)" trên dòng Status của ADR, nhưng không nằm trong mục ĐX nào và không nằm trong Q-05 đến Q-25. Lần duyệt nhóm (i) không phủ chúng. Câu "mỗi quyết định của PM có đúng một câu trả lời duyệt, nằm ở nhóm (i)" ở đầu file vì vậy không đúng với các điểm này; câu trả lời duyệt của chúng là ĐX-67.

- ADR-0001 phần 4 và 5 (hợp đồng adapter, adapter `claude-code` và spike `acp`).
- ADR-0002 điểm 1, 3, 4, 5, 7 (AD-008: gRPC có mTLS, daemon quay ra, một bidi stream; điểm 6 đã bị ADR-0019 thay).
- ADR-0003 điểm 1, 2, 4 đến 7 (AD-009: sandbox theo OS, container cho workload không tin cậy, proxy allowlist).
- ADR-0004 điểm 1 đến 4 (AD-010: trait `WorkflowBackend`, triển khai native trên Postgres, Temporal chỉ spike).
- ADR-0005 điểm 3, phần còn lại của điểm 4, điểm 5 đến 8 (outbox, lease, fence, đối soát).
- ADR-0006 điểm 1, 3, 4, 5 (bố cục monorepo).
- ADR-0007 điểm 3 gạch đầu dòng 2, 3, 5 (mã hoá khi nghỉ, chỉ ghi qua API và audit, key chỉ gửi tới node dùng chung), dù ADR-0011 làm rõ chúng đã được duyệt qua ĐX-12.

Các ADR đã duyệt (ADR-0008, 0011, 0014 đến 0017, 0019) và ADR-0018 (EM) sửa hoặc chi tiết hoá một số điểm này. Đề xuất cũ cho EM (đã làm, 2026-12-15): xin PM một câu trả lời duyệt riêng, "ĐX-67: duyệt các điểm còn proposed của ADR-0001 đến ADR-0007", trước khi viết mã của các workstream phụ thuộc chúng (WS-02 đến WS-07).
