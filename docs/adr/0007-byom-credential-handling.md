# 0007: BYOM có hai chế độ credential: đăng nhập CLI chỉ trên node cá nhân, API key mã hoá trên cài đặt hosted; platform không bao giờ giữ credential gói thuê bao

Status: accepted (BYOM: PM quyết định AD-006, 2026-12-14); accepted với điều kiện spike (PM, 2026-12-14, theo câu trả lời mặc định Q-15 và Q-19) cho điểm 1, 2, 4 và gạch đầu dòng đầu của điểm 3 (một key mỗi nhà cung cấp mỗi cài đặt): `cli-login` trên macOS chỉ bật khi spike Seatbelt cho kết cục 1 (S-01, S-03, S-04, S-05, S-08 đạt; ADR-0003 điểm 6); cách đọc điều khoản nhà cung cấp vẫn là của researcher, không phải ý kiến pháp lý. Accepted (PM, 2026-12-15, ĐX-67) cho gạch đầu dòng 2, 3, 5 của điểm 3, theo dạng ADR-0011 làm rõ; ADR-0011 (accepted, PM, 2026-12-14, ĐX-12) làm rõ chúng: khoá chủ đọc từ file `WB_MASTER_KEY_FILE` thay vì giá trị trong biến môi trường, daemon lấy key bằng `FetchSecret` gắn với execution và fence. Gạch đầu dòng 4 của điểm 3 ("tiêm vào worker dưới dạng biến môi trường lúc spawn") bị ADR-0016 thay (relay credential, key không vào sandbox; accepted, điều kiện spike SP-02 câu 10, ĐX-59; tới khi spike đạt và `WB_API_KEY_RELAY_VERIFIED` bật, giai đoạn tạm vẫn để key trong môi trường worker, chỉ cho người submit có `secret.write`). (2026-12-15: điều kiện spike của `cli-login` macOS đã có kết quả, xem "Update 2026-12-15" dưới đây.)
Ticket: P0 Architecture Deep Dive

Update 2026-12-15 (PM, câu trả lời "SP-01: (a)"; không sửa phần đã ghi ở trên): điều kiện spike của `cli-login` trên macOS đã có kết quả, và điểm 2 chuyển sang **accepted với hệ quả: `cli-login` không chạy trên macOS**. SP-01 (`docs/p0/spikes/sp-01-seatbelt.md` §10.6, `claude` 2.1.346) cho thấy credential `cli-login` trên macOS nằm trong login Keychain; "chỗ lưu credential" mà gạch đầu dòng 4 của điểm 2 cho mở là cả file `login.keychain-db` cộng `com.apple.SecurityServer`, vì Seatbelt tách theo file chứ không theo mục, nên không có "phần mở giới hạn" (ĐX-48 trượt cho macOS). PM chấp nhận kết cục 3 (`docs/p0/08-security-sandbox.md` §7). Điểm 2 vẫn đúng cho Linux (còn chờ SP-02 câu 11, 13). Câu "`cli-login` không dùng được trong container trên macOS" ở Consequences giữ nguyên và nay áp cho mọi hồ sơ trên macOS. Mục "Node cá nhân: mặc định `cli-login`" chỉ còn đúng với Linux; node cá nhân macOS chỉ dùng `api-key`, theo điểm 3 gạch đầu dòng 5 (key chỉ tới node cá nhân khi bật `allow_personal_nodes`). Không thêm cách nào đọc credential ở nơi khác: chép credential sang keychain hay file riêng vẫn bị điểm 2 cấm.

## Context
- PM chốt AD-006 = BYOM: local dùng đăng nhập CLI có sẵn, hosted dùng API key mỗi cài đặt. AD-007: self-hosted trước.
- Luật goal: không secret trong prompt hay log; tiêm secret có kiểm soát; hành động đặc quyền phải audit.
- Research §4, cách đọc của researcher, KHÔNG phải ý kiến pháp lý: điều khoản Anthropic cấm bên thứ ba cung cấp đăng nhập Claude.ai, định tuyến request qua credential gói Free/Pro/Max/Ultra thay người dùng, thu thập, lưu hay trung gian credential/session token; không cấm người dùng tự đăng nhập binary Claude Code nguyên bản, mỗi người dùng một credential của chính họ. `--bare` chỉ dùng API key. Điều khoản OpenAI chưa đọc. **PM cần xác nhận với Anthropic trước khi xây trên cách đọc này (Q-19).**
- Chuỗi rủi ro "đăng nhập CLI buộc chạy không `--bare`" ở ADR-0003.

## Decision
1. Hai chế độ, ghi trong snapshot policy của task: `cli-login` và `api-key`.
2. `cli-login`:
   - Chỉ chạy trên node đăng ký loại `personal`, và chỉ cho task do chính chủ node submit, dù control plane chạy local hay hosted. Node dùng chung (gồm CI và node do cài đặt vận hành) chỉ dùng `api-key`.
   - Worker spawn binary CLI nguyên bản đã cài trên node; platform không phát hành bản CLI sửa đổi.
   - Platform không đọc, sao chép, lưu, truyền hay làm trung gian credential hoặc session token của CLI. Control plane không bao giờ có chúng.
   - Sandbox chỉ mở cho CLI đúng chỗ lưu credential của nó; mạng ra chỉ tới host của nhà cung cấp mô hình qua proxy allowlist (ADR-0003).
   - Admin tắt được `cli-login` cho cả cài đặt bằng cấu hình.
3. `api-key`:
   - Một key mỗi nhà cung cấp mỗi cài đặt control plane (Q-15).
   - Lưu mã hoá khi nghỉ (envelope encryption, khoá chủ lấy từ biến môi trường hoặc KMS, không nằm trong DB).
   - Chỉ ghi qua API, không bao giờ trả lại; mọi lần đặt, đổi, dùng đều audit.
   - Tiêm vào worker dưới dạng biến môi trường lúc spawn, cho đúng một execution (với Claude Code: chế độ `--bare`). Không vào prompt, không vào file workspace, bị redact khỏi event và log.
   - Key của cài đặt chỉ gửi tới node dùng chung. Gửi tới node cá nhân bị tắt mặc định, vì chủ node đọc được môi trường tiến trình trên máy của mình.
4. Adapter Codex không bật `cli-login` cho tới khi điều khoản OpenAI được đọc.

## Consequences
- Dễ hơn: người dùng local không phải mua API riêng; control plane không thành nơi tập trung credential thuê bao.
- Khó hơn: hai đường test cho mỗi adapter; `cli-login` không dùng được trong container trên macOS (ADR-0003, mục 6).
- Bảo mật: agent bị prompt injection có thể đọc credential mà sandbox buộc phải mở cho CLI. Biện pháp: allowlist mạng chỉ tới nhà cung cấp, node cá nhân, chính chủ. Với `api-key`, key nằm trong môi trường worker suốt execution, nên shell của agent đọc được (allowlist mạng giới hạn nơi gửi đi); tăng cường về sau bằng proxy tự gắn key để key không vào worker (khả năng ghi đè base URL của CLI cần xác minh).
- Node cá nhân: mặc định `cli-login`. Node dùng chung: chỉ `api-key`. Như nhau dù control plane chạy local hay hosted; cài đặt chỉ có node dùng chung thì thực tế chỉ dùng `api-key`.
- Rollback: tắt `cli-login` bằng cấu hình là về trạng thái chỉ API key, không mất dữ liệu; xoay key là thao tác ghi mới.

## Alternatives
- Platform cung cấp "đăng nhập bằng Claude" hoặc giữ session token để chạy trên node bất kỳ: bị cấm theo cách đọc điều khoản, và biến control plane thành kho credential.
- Chỉ API key ở mọi nơi: an toàn pháp lý nhất, nhưng trái quyết định AD-006 của PM về local; giữ làm công tắc lùi.
