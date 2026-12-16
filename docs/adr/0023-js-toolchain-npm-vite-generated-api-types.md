# 0023: Công cụ JS: npm workspaces, Node ghim bằng `.nvmrc`, Vite, kiểu API sinh từ `openapi.json`, Playwright; kiểm giấy phép bằng script trên lockfile

Status: accepted (PM, 2026-12-16, câu trả lời "approve WB-004 và approve WB-005": WB-005 T-W1 đến T-W17 theo mặc định đề xuất; kiến trúc sư chọn phần T-W3, T-W14, T-W15 mà mặc định để lại)
Ticket: WB-005

## Context
- ADR-0006 điểm 5 để công cụ JS cho ticket làm web đầu tiên chọn; `docs/p0/02` §6.4 chọn hướng A: mô tả OpenAPI sinh từ Rust, kiểu TS sinh từ mô tả đó, commit vào `apps/web`.
- PM-15 (b) của WB-005: không sao chép design system cũ, nên không có công cụ nào "lấy theo Test Bench"; `.claude/README.md` đã ghi npm.
- Ràng buộc: kiểm tra chạy bằng một lệnh `scripts/check.sh` (WB-001, 3C-09), không bỏ qua khi thiếu công cụ (WB-003); máy dev có bốn bản Node (nvm 20.20.2, 22.12.0, 26.8.1; Homebrew 24.3.0), nvm chỉ nạp trong shell tương tác; `cargo test` không được cần Node.
- Giấy phép: WB-004 PM-7 (a) (danh sách cho phép, ngoại lệ từng cái) và WB-005 PM-14 (a) (file ngoại lệ có tên).

## Decision
1. npm workspaces ở gốc repo: `apps/web` và `packages/ui`; một `package-lock.json` được commit; cài bằng `npm ci --ignore-scripts`. Repo không có `postinstall`. Gói chạy trong bản build nằm ở `dependencies`, mọi công cụ build và test nằm ở `devDependencies`, để cờ `dev` của lockfile chứng minh một gói không vào `dist`.
2. Node ghim đúng một phiên bản `X.Y.Z` trong `.nvmrc` (dòng LTS do tech-researcher xác minh, trong các bản đã cài); `engines.node` cùng dòng major. `scripts/check-web.sh` dùng `node` trên `PATH` nếu đúng bản đó, nếu không thì `${NVM_DIR:-$HOME/.nvm}/versions/node/v<X.Y.Z>/bin`, không source `nvm.sh`; sai bản hoặc không có thì thất bại, không bỏ qua.
3. Build bằng Vite (React, Tailwind v4 qua plugin Vite), đầu ra tĩnh `apps/web/dist` gồm `index.html` và `assets/` phẳng; không source map, không inline asset (`assetsInlineLimit` 0), để CSP của `docs/p0/08` §11 giữ nguyên.
4. Kiểu API: `openapi-typescript` đọc `crates/wb-server/openapi.json` đã commit (không đọc binary), ghi `apps/web/src/api/schema.d.ts` được commit; gọi API bằng `openapi-fetch`. Một script duy nhất vừa ghi (`--write`) vừa so (mặc định), nên CI-04 phần TS là "sinh lại vào bộ nhớ, so với file đã commit".
5. Test: Vitest (môi trường node, chỉ hàm thuần) và Playwright (Chromium, Firefox, WebKit, Chrome đã cài) chạy trên `wb-server` thật phục vụ bản build. Lint: ESLint và Prettier, không cảnh báo nào được phép.
6. Kiểm giấy phép bằng một script Node không phụ thuộc thêm, đọc trường `license` của mọi mục trong `package-lock.json` và file chính sách `scripts/web/licence-policy.json` (danh sách PM-7 (a) và các ngoại lệ có tên, mỗi ngoại lệ có phạm vi `dev` hoặc `dist`). CI-15 (Mermaid) dùng trình phân tích của gói `mermaid` chạy trong Chromium mà Playwright đã tải, không dùng `mmdc` và Puppeteer.
7. Mọi bước JS nằm trong `scripts/check-web.sh`; `scripts/check.sh` chỉ gọi nó ở cuối. Tên gói và phiên bản do tech-researcher ghim (WB-005-tasks, R-01); ADR này không ghi số phiên bản.
8. Ghi chú sau R-01 (2026-12-16; bảng ghim ở WB-005-tasks 2.1, không đổi các điểm trên):
   - Node dòng 26 (LTS). Phiên bản chính xác trong `.nvmrc` chờ PM (WB-005-tasks mục 10, N-1).
   - TypeScript giữ dòng 5: `typescript-eslint` và `openapi-typescript` chưa nhận dòng 6 và 7. Lên dòng mới khi `openapi-typescript` hỗ trợ.
   - Vite dòng 8 build bằng Rolldown; cây không có esbuild hay rollup. `lightningcss` (MPL-2.0) đi kèm chính Vite, nên ngoại lệ giấy phép của nó cần dù không có Tailwind.
   - React Aria Components chèn một thẻ `<style>` inline lúc mount (`usePress`, id `react-aria-pressable-style`), CSP của `docs/p0/08` §11 chặn thẻ đó. Quyết định của EM (2026-12-16): CSP giữ nguyên; `apps/web/index.html` có sẵn một phần tử `<template>` mang id đó để React Aria bỏ qua việc chèn; quy tắc CSS tương ứng nằm trong stylesheet của `packages/ui`; một unit test báo đỏ nếu bản React Aria đã cài đổi id. `usePreventScroll` còn chèn `<style>` trên iOS WebKit; đây là giới hạn đã biết, không có môi trường test ở M1.
   - Script giấy phép đọc biểu thức SPDX có ngoặc, `OR` và `AND`. Cờ `devOptional` của lockfile được tính là dev. Lockfile v3 không có cờ `peer`.
   - Danh sách cho phép của cây JS có thể được mở rộng thêm các giấy phép dễ dãi (BlueOak-1.0.0, Unlicense, 0BSD, CC-BY-4.0, Python-2.0) nếu PM duyệt (L-1). Các ngoại lệ còn lại cần PM duyệt từng cái (L-2): `lightningcss`, axe, `elkjs` qua `mermaid`, font Inter.

## Consequences
- Dễ hơn: kiểu TS không lệch được khỏi `openapi.json` (CI-04); một lockfile; Node chọn được trong shell không tương tác; không thêm công cụ kiểm giấy phép hay trình duyệt thứ hai cho Mermaid.
- Khó hơn: CSP chặt buộc chặn đường chèn `<style>` của React Aria bằng một id nội bộ của thư viện (điểm 8); nâng React Aria phải qua unit test bẫy id và 5A-61. `scripts/check.sh` cần Node, trình duyệt Playwright (với bản Playwright đã ghim chỉ Firefox phải tải, khoảng 0,2 đến 0,3 GB, ước lượng) và mạng cho lần `npm ci` đầu; chạy lâu hơn vài phút. Script giấy phép phải tự đọc biểu thức SPDX (`OR`, `AND`); biểu thức lạ bị coi là không rõ và thất bại.
- Postgres: không có migration; e2e tạo một database riêng trên cụm thử (cổng 54329) và xoá khi xong. Không đổi role.
- Bảo mật: `--ignore-scripts` chặn script cài đặt của chuỗi cung ứng npm; lockfile là nguồn duy nhất của cây phụ thuộc; file ngoại lệ giấy phép đi qua PM. Không có CDN lúc build hay lúc chạy.
- Local (native, compose) và hosted: như nhau; bản build là file tĩnh do `wb-server` phục vụ (ADR-0024). Job hosted của WB-004 gọi `scripts/check.sh` nên cần Node và trình duyệt Playwright trên runner (việc của WB-004).
- Đảo ngược được: đổi sang pnpm chỉ đổi lockfile và lệnh cài; đổi bộ sinh client chỉ đổi `apps/web/src/api/`; không mất dữ liệu.
- Liên quan: ADR-0006 điểm 5 (được trả lời ở đây), ADR-0024 (phục vụ bản build), `docs/p0/02` §6.4.

## Alternatives
- pnpm (sản phẩm HBA dùng): `node_modules` chặt hơn và nhanh hơn, nhưng thêm corepack, trái README, và không có lợi ích nào ở M1.
- Bộ sinh client đầy đủ (`orval`, `hey-api`): sinh nhiều mã hơn cần, thêm phụ thuộc chạy; `openapi-fetch` mỏng và kiểu đi thẳng từ `schema.d.ts`.
- `mmdc` cho CI-15: kéo Puppeteer và một Chrome tải riêng qua script cài đặt (trái `--ignore-scripts`); cùng một trình phân tích chạy được trong Chromium của Playwright.
- Công cụ kiểm giấy phép npm có sẵn: thêm phụ thuộc cho việc lockfile v3 đã ghi sẵn; chọn lại nếu tech-researcher thấy lockfile thiếu trường `license` ở nhiều gói.
- Nới CSP cho thẻ `<style>` của React Aria (hash `sha256` trong `style-src-elem`, hoặc nonce): hash đổi chuỗi CSP đã chốt ở `docs/p0/08` §11 và đổi theo mỗi bản React Aria; nonce trái với CSP hằng và việc phục vụ từ bộ nhớ (ADR-0024). Phần tử `<template>` không chứa CSS nên không cần nới gì.
