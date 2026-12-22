# 0025: Image dựng bản build web trong một stage Node ghim SHA-256, chép `dist` vào `/srv/web`, compose đặt `WB_WEB_DIR`

Status: accepted (kiến trúc sư, 2026-12-18, cho WB-007 phần B; có hiệu lực khi EM duyệt phần B của spec)
Ticket: WB-007 (phần B, vùng G)

## Context
- PM đã yêu cầu phần B (2026-12-18, "làm phần B của WB-007"): stack compose phải phục vụ UI. Hôm nay image không có bản build web và `compose.yaml` không đặt `WB_WEB_DIR`, nên stack compose không có trang nào (`docs/p0/01` §8, `deploy/README.md`).
- ADR-0021 điểm 1: image hai stage, cú pháp Dockerfile thường (4B-01: `docker build` không cần cú pháp riêng của BuildKit), image chạy chỉ có `wb-server` và entrypoint, uid 10001, không có `cargo`, `rustc`, `curl`.
- ADR-0024: `wb-server` nạp `WB_WEB_DIR` vào bộ nhớ lúc khởi động, từ chối file có số link lớn hơn 1, symlink bên trong, thư mục con trong `assets/`. Phần Consequences của nó đã nói: "khi thêm thì chép `dist` vào image và đặt biến".
- ADR-0023 điểm 1: `npm ci` không chạy install script (`.npmrc` `ignore-scripts=true`). `scripts/ci-linux-setup.sh` bước 2 đã cài Node của `.nvmrc` từ tarball chính thức với SHA-256 ghim theo kiến trúc (x64, arm64), và 4B-20 đã chạy `npm ci` cùng `npm run build` trên Linux arm64.
- `vite`, `@tailwindcss/vite` và `tailwindcss` là `devDependencies` của gói gốc, nên `npm ci --omit=dev` không build được. `packages/ui/src/styles.css` có `@source "../../../apps/web/src"`, nên stage build phải giữ bố cục thư mục của repo.

## Decision
1. Dockerfile có ba stage, vẫn cú pháp thường: `build` (Rust, không đổi), `web` (mới), stage chạy (không đổi base). Stage `web` dùng đúng chuỗi `FROM` của stage chạy (`debian:trixie-slim@sha256:...`), không thêm image gốc hay digest mới.
2. Stage `web`, theo thứ tự: cài `ca-certificates`, `curl`, `xz-utils` và `libatomic1` bằng `apt-get` (`libatomic1`: biện pháp phòng ngừa, binary `node` nêu `libatomic.so.1`; chưa chứng minh trên base slim, xác nhận trong bản ghi Colima); chọn kiến trúc bằng `uname -m` (không dùng `TARGETARCH`, biến đó chỉ BuildKit đặt); tải tarball Node của `.nvmrc` từ `nodejs.org`, kiểm `sha256sum -c` với SHA-256 ghim trước khi giải nén; kiến trúc lạ thì dừng build. Hai SHA-256 chép nguyên từ `scripts/ci-linux-setup.sh`; một dòng static (7B-02) đòi hai nơi bằng nhau và bằng `.nvmrc`.
3. Chép `package.json`, `package-lock.json`, `.npmrc`, `.nvmrc` và hai `package.json` của workspace, chạy `npm ci --ignore-scripts --no-audit --no-fund` (đủ `devDependencies`, chỉ theo lockfile), xoá cache npm trong cùng `RUN`. Sau đó chép `tsconfig.base.json`, `apps/web/` và `packages/ui/` (theo `.dockerignore`), chạy `npm run build` với `npm_config_offline=true`, rồi ghi danh sách SHA-256 của mọi file trong `apps/web/dist` vào `/src/web-dist.sha256`. Không lệnh mạng nào sau `npm ci`.
4. Stage chạy thêm đúng hai `COPY --from=web`: `/src/apps/web/dist` vào `/srv/web`, `/src/web-dist.sha256` vào `/usr/local/share/wb/web-dist.sha256`; không `--chown` (chủ là root, file 0644, thư mục 0755), cả hai trước bước gỡ setuid và trước `USER`. Image chạy không có Node, `npm` hay `node_modules`.
5. `compose.yaml` đặt `WB_WEB_DIR: /srv/web` cho `wb-server` (không cho `wb-migrate`). Image không đặt `ENV WB_WEB_DIR`: `docker run <image> serve` không có biến thì vẫn chạy không UI như hôm nay.
6. `.dockerignore` thêm `**/dist`, `apps/web/e2e`, `docs`. Nguồn web đã nằm trong build context từ trước; mới là việc loại bản build của máy host và các thư mục không stage nào cần.

## Consequences
- Dễ hơn: `compose up --build` trên một bản clone sạch cho ra UI cùng origin với API; bản build không phụ thuộc Node của máy host; luật phục vụ và header của ADR-0024 không đổi; không đổi code Rust, route, `openapi.json` hay C5.
- Khó hơn: build image cần thêm mạng tới `deb.debian.org`, `nodejs.org` và registry npm (trước chỉ Docker Hub và crates.io), thêm vài phút và khoảng 1 GB cache build trong engine. Một thay đổi trong `apps/web` làm mất cache của `COPY . .` ở stage `build`, nên cũng build lại `wb-server` (trần đã biết; muốn tránh thì stage `build` chỉ chép `Cargo.*`, `crates/`, `proto/`, việc của ticket khác).
- Cách đọc luật mạng của `docs/specs/WB-004-tasks.md` §2.17 ("Network: pulls from Docker Hub by tag and digest only"): câu đó chỉ áp cho việc pull IMAGE; các stage build với tới `deb.debian.org`, `crates.io`, `nodejs.org` và registry npm, như stage Rust và stage Debian đã làm từ trước. Đây là cách đọc của EM, PM có thể bác bỏ; nếu bác thì phần B phải đổi sang build không cần mạng ngoài Docker Hub.
- Pin Node nằm ở hai nơi (Dockerfile và `scripts/ci-linux-setup.sh`); 7B-02 bắt chúng lệch nhau. Nâng Node: sửa `.nvmrc` và hai nơi cùng một commit (`deploy/README.md`, "Pin bumps").
- Bảo mật: chuỗi cung ứng mới chỉ ở stage `web` (tarball Node ghim SHA-256, gói npm kiểm `integrity` của lockfile, không install script, gói apt của Debian đã ký nhưng phiên bản trôi, giống `ci-linux-setup.sh`). Image chạy chỉ thêm byte tĩnh mà trình duyệt vốn đã tải. Không thêm secret, cổng, tiến trình hay quyền. security-reviewer đọc Dockerfile, `.dockerignore`, `compose.yaml`.
- Postgres: không migration, không đổi role.
- Local (compose): trang ở `http://127.0.0.1:<WB_HOST_PORT>/`; trên http loopback cookie session không có `Secure`, với `https` luôn có (sửa 2026-12-22, WB-003 D-3, ADR-0010 điểm 2); cổng vẫn chỉ trên loopback (4A-24). Hosted: không có gì mới; vẫn cần front TLS do operator đặt và `WB_PUBLIC_URL=https://...`; front đó thêm HSTS (`docs/p0/08` §11).
- Đảo ngược được: bỏ `WB_WEB_DIR` khỏi `compose.yaml` là stack về như cũ (không UI); bỏ stage `web` và hai `COPY` là image về như cũ. Không có dữ liệu nào phụ thuộc.
- Bổ sung ADR-0021 điểm 1 (hai stage thành ba; image chạy có thêm `/srv/web`); các điểm khác của ADR-0021 giữ nguyên. Liên quan: ADR-0023 (toolchain JS), ADR-0024 (phục vụ tĩnh), ADR-0022 (job `compose` của CI dựng image này).

## Alternatives
- Chép `apps/web/dist` đã build trên máy host vào image: không cần Node trong build, nhanh và nhẹ đĩa hơn; nhưng bản clone sạch không có `dist` nên `compose up --build` hỏng hoặc ra image không UI, kết quả phụ thuộc Node và trạng thái máy host, và một `dist` cũ có thể lọt vào image. Không chọn.
- Image `node:26.15.0-*` chính thức, ghim digest: gọn hơn, nhưng thêm một image gốc và một digest mới phải tra (chưa có nguồn đã xác minh) và một lần pull. Không chọn; có thể đổi sau mà không đổi stage chạy.
- Tách bước cài Node của `ci-linux-setup.sh` thành script dùng chung cho Dockerfile: một nơi ghim, nhưng đổi script mà job `linux` và 4B-20 đang dùng. Chép hai giá trị và có dòng static kiểm bằng nhau nhỏ hơn.
- Nhúng bản build vào binary: ADR-0024 đã để cho ticket đóng gói.
