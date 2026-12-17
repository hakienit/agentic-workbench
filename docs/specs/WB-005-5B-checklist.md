# WB-005 phần B: danh sách kiểm tay cho PM (Safari và Firefox thật)

Khoảng 15 phút. Tài liệu này dành cho PM. Nó đi kèm `docs/specs/WB-005.md` (tiêu chí 5B-01 đến 5B-04) và `docs/specs/WB-005-tasks.md` mục 7 (bảng kết quả). Nếu hai nơi khác nhau, tiêu chí trong spec thắng.

## Vì sao cần kiểm tay

- Trình duyệt chỉ giữ cookie đăng nhập (cờ `Secure`) trên `http://127.0.0.1` và `http://localhost` nếu nó coi địa chỉ đó là an toàn. Mỗi trình duyệt quyết khác nhau (ĐX-58).
- Chrome đã được kiểm tự động trên Mac. Firefox chỉ được kiểm tự động trong Linux. Bản Firefox của bộ test không mở được trên Mac này, kể cả ngoài sandbox ("Could not find profile folder").
- Safari thật và Firefox bản phát hành chỉ kiểm được bằng tay. Đây là việc còn thiếu để WB-005 đạt điều kiện "trên Mac".

## Trước khi bắt đầu

1. Cài Firefox bản phát hành từ `https://www.mozilla.org/firefox/` nếu Mac chưa có (PM-8 (a) cho phép). Nếu PM không muốn cài, báo EM. Khi đó 5B-02 ghi "Firefox của Playwright đứng thay (chỉ trên Linux)".
2. Nếu Firefox không mở được (ví dụ báo lỗi profile), không sửa gì cả. Chụp màn hình thông báo lỗi và ghi "setup error" cho 5B-02.
3. Đóng mọi cửa sổ riêng tư (private). Dùng cửa sổ thường.

## Khởi động hệ thống (khuyến nghị: EM làm)

Cách khuyến nghị là EM khởi động sẵn, PM chỉ mở trình duyệt.

1. PM nhắn EM: "EM khởi động demo 5B giúp anh".
2. EM chạy bản demo trên Mac (cụm Postgres dùng một lần ở cổng 54329, không bao giờ 5432; `wb-server` ở `http://127.0.0.1:18080`) theo `docs/specs/WB-005-tasks.md` mục 7, bước 1 đến 5.
3. Chỉ có một bước PM phải tự làm: tạo tài khoản admin trong Terminal, để mật khẩu chỉ PM biết. EM đưa đúng một lệnh dạng:
   ```
   target/debug/wb-server admin create --email pm@local.test --display-name "PM"
   ```
   PM gõ mật khẩu hai lần khi được hỏi. Mật khẩu không hiện trên màn hình, và EM không thấy nó.
4. EM báo "demo sẵn sàng". Khi PM kiểm xong, EM dừng server và xoá cơ sở dữ liệu demo.

Cách tự làm (chỉ khi PM muốn tự khởi động, từ thư mục repo, theo đúng thứ tự):
1. `scripts/pg-test-cluster.sh start`, rồi `eval "$(scripts/pg-test-cluster.sh env)"`.
2. `npm run build` và `cargo build -q -p wb-server`.
3. Tạo cơ sở dữ liệu `wb_manual` (chủ là `wb_owner`), rồi chạy `target/debug/wb-server migrate` với `WB_MIGRATION_DATABASE_URL` trỏ vào nó. EM ghi sẵn hai lệnh này cho PM.
4. Tạo admin như bước 3 ở trên, với `WB_DATABASE_URL` trỏ vào `wb_manual`.
5. Chạy `target/debug/wb-server serve` với `WB_HTTP_ADDR=127.0.0.1:18080`, `WB_PUBLIC_URL=http://127.0.0.1:18080`, `WB_WEB_DIR=<repo>/apps/web/dist`.

## A. Safari (5B-01, 5B-03)

Chuẩn bị Safari một lần:
1. Menu Safari, chọn About Safari. Ghi số phiên bản.
2. Mở Safari, Settings, tab Advanced. Bật "Show features for web developers".

Làm lần lượt với hai địa chỉ: trước là `http://127.0.0.1:18080/`, sau là `http://localhost:18080/`.
1. Mở địa chỉ. Trang đăng nhập phải hiện. Nếu không hiện, ghi "setup error" và báo EM; đây không phải kết quả "dropped".
2. Mở Develop, Show Web Inspector, tab Console. Để nó mở trong suốt bước này.
3. Đăng nhập bằng `pm@local.test` và mật khẩu của PM. Đầu trang phải hiện "PM".
4. Bấm Cmd-R để tải lại trang.
   - Đầu trang vẫn hiện "PM": kết quả **kept**.
   - Trang đăng nhập hiện ra: kết quả **dropped**.
5. Trong Web Inspector, mở tab Storage, chọn Cookies. Chụp màn hình. Che hoặc cắt cột Value trước khi gửi; giá trị cookie không bao giờ được gửi đi.
6. Xem tab Console. Nó không được có dòng đỏ nào nhắc "Content Security Policy" hay "Refused to load". Chụp màn hình nếu có.
7. Bấm Sign out. Trang đăng nhập phải hiện. Bấm Cmd-R: vẫn là trang đăng nhập.

Đi một vòng sản phẩm (5B-03; chỉ trên `127.0.0.1`, khoảng 5 phút):
1. Đăng nhập lại.
2. Tạo một organization, rồi một workspace trong nó, rồi một project trong workspace đó.
3. Mở Users. Tạo một user thứ hai (email bất kỳ dạng `test2@local.test`).
4. Mở tab Members của organization. Thêm user thứ hai với một vai trò.
5. Bấm Sign out.
6. Ghi lại từng bước: xong, hoặc không xong kèm ảnh chụp.

Bàn phím (khoảng 2 phút):
1. Ở trang đăng nhập, chỉ dùng Tab, Space và Enter. Không dùng chuột.
   - Trên Safari, Tab có thể bỏ qua nút bấm. Nếu vậy, bật Settings, Advanced, "Press Tab to highlight each item on a webpage".
2. Đăng nhập được bằng bàn phím: ghi đạt.
3. Mở hộp tạo organization bằng bàn phím, rồi bấm Escape. Hộp phải đóng, và viền focus trở về nút đã mở nó.

Màn hình hẹp 320 px (khoảng 1 phút):
1. Develop, Enter Responsive Design Mode. Chọn chiều rộng 320.
2. Mở project vừa tạo và danh sách project. Trang không được có thanh cuộn ngang, và tên dài phải xuống dòng.

## B. Firefox bản phát hành (5B-02)

1. Menu Firefox, About Firefox. Ghi số phiên bản.
2. Làm đúng các bước 1 đến 7 của phần Safari, với cả hai địa chỉ. Console và Storage nằm ở Tools, Browser Tools, Web Developer Tools (Cmd-Opt-I). Cookies nằm trong tab Storage.
3. Màn hình hẹp: bấm Cmd-Opt-M, đặt chiều rộng 320, rồi kiểm như ở Safari.
4. Không cần đi lại vòng sản phẩm 5B-03 trên Firefox.

## Báo lại cho EM

Gửi EM một tin, theo mẫu dưới. Đừng gửi mật khẩu hay giá trị cookie.

```
Safari <phiên bản>: 127.0.0.1 kept|dropped, localhost kept|dropped
Firefox <phiên bản>: 127.0.0.1 kept|dropped, localhost kept|dropped  (hoặc: setup error / không cài)
Đăng xuất: đạt|không (trình duyệt nào)
Console CSP sạch: đạt|không (trình duyệt nào, kèm ảnh)
Bàn phím: đạt|không
320 px: đạt|không
Vòng sản phẩm Safari: xong hết | dừng ở bước <n>
```

Kèm các ảnh chụp tab Storage (đã che cột Value) và ảnh lỗi nếu có.

Sau đó EM làm tiếp:
- EM ghi kết quả vào bảng ở `docs/specs/WB-005-tasks.md` mục 7, rồi vào ADR-0010 và `docs/p0/00-gaps.md` ĐX-58 (5B-04).
- Nếu có dòng "dropped", EM mở bản sửa WB-003 theo PM-13 (a) và báo PM. Kết quả "dropped" không làm ticket thất bại.
