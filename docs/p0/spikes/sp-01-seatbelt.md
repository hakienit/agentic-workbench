# SP-01: Seatbelt trên macOS (phần không cần credential)

Trạng thái: **một phần.** Phần chạy được mà không cần `claude` thật và không cần tài khoản đã xong. Phần cần CLI thật + tài khoản thử chưa chạy (ghi "cần CLI thật + tài khoản thử"). Mã spike ở `spikes/sp-01-seatbelt/` (mã bỏ đi, không phải mã sản phẩm); dữ liệu thô ở `spikes/sp-01-seatbelt/results/`.

Máy: macOS 27.2.1 (build 26B131), arm64, Node v26.8.1 chạy runner. Chạy ngày 2026-12-14. Có hai bộ dữ liệu: lần chạy đầu với profile bản nháp 1 (`spikes/sp-01-seatbelt/results/run1-draft1-profile-output.txt`, 4 kết quả ngoài dự kiến; profile bản đó không còn, khác biệt ghi ở mục 4) và lần chạy cuối với profile ở mục 5, qua `run.sh` (`results/run-output.txt`, `results.json`, `sandbox-denials.txt`; 0 kết quả ngoài dự kiến).

## 1. Cách làm và giới hạn của bằng chứng

- **Stand-in, không phải CLI.** Chương trình thay thế `wb-sp01-agent` viết bằng C (không dùng Node/Rust trong `~/.nvm`, `~/.cargo` để profile không phải mở đọc home thật). Nó làm đúng các hành động CLI sẽ thử: đọc file credential mồi, ghi settings/hook/agents mồi, kết nối, mở listener, `fork`/`exec`, `setsid` + double fork, `sandbox_init`, `mach bootstrap_look_up`. Mọi kết quả dưới đây là về **profile SBPL và hành vi của kernel**, không phải về `claude`.
- **Không đụng gì thật.** `HOME` giả, thư mục cấu hình giả, `.ssh`/`.aws` mồi, "home người dùng khác" mồi, daemon mồi. Không chạm `~/.claude`, `~/.claude.json`, `~/.ssh`, `~/.aws`, keychain đăng nhập; không chạy `claude` hay `codex`. Mạng: chỉ listener loopback do runner tự mở, cộng với các cổng/địa chỉ mà profile phải chặn (`192.0.2.1` là TEST-NET-1, tên `.invalid`). Không liên hệ dịch vụ ngoài.
- **Đối chứng.** Mỗi thao tác bị chặn đều có đối chứng "được phép" (cùng chương trình với đường dẫn khác, hoặc chạy dưới profile `(allow default)`), để chắc là profile chặn chứ không phải lỗi môi trường. Các thao tác launcher (`open`, `osascript`, `launchctl`) chỉ chạy trong profile. Ngoại lệ phải nói rõ: ở ba lần chạy đầu của runner (trong quá trình sửa profile), `open -g -j Finder.app`, `open -b <bundle id không tồn tại>`, `osascript -e 'return 1'` và `osascript` với `tell application "<không tồn tại>"` đã chạy một lần mỗi cái NGOÀI profile làm đối chứng (Finder đang chạy, `-g -j` nên không hiện gì; không có tác dụng phụ còn lại). Đã bỏ các đối chứng đó khỏi runner; kết quả cuối không dựa vào chúng.
- Shell của runner không nằm trong sandbox (`sandbox_check(self)` = 0 khi chạy trần, = 1 trong `sandbox-exec`), nên các kết quả lồng nhau (S-02) là lồng một lớp, không bị nhiễu bởi sandbox của công cụ.
- `sandbox-exec` đã deprecated: `man sandbox-exec` ghi "sandbox-exec command is DEPRECATED". Trên 27.2.1 nó vẫn chạy (`sandbox-exec -p '(version 1)(allow default)' /usr/bin/true` trả 0; mọi thử nghiệm dưới đây dùng nó). Các profile đặt tên có sẵn (`-n pure-computation`, `-n no-network`) làm `/usr/bin/true` chết với mã 137 (SIGKILL); không dùng, không điều tra thêm.
- Xem vi phạm: `/usr/bin/log stream --style compact --predicate 'sender == "Sandbox" AND eventMessage CONTAINS "deny"'`. Thực tế phải lọc thêm theo tên tiến trình (`eventMessage CONTAINS "Sandbox: <tên>("`), vì log không lọc chứa mọi ứng dụng khác trên máy. Kiểm chứng: ghi `/private/tmp/...` từ stand-in ra dòng `Sandbox: wb-sp01-agent(PID) deny(1) file-write-create /private/tmp/...`. Trong shell zsh `log` bị che, gọi `/usr/bin/log`.

## 2. Bảng S-01 đến S-11

PASS/FAIL ở đây nghĩa là: kết quả của stand-in khớp tiêu chí "Đạt khi" của mục 08 §7 trong phần chạy được. Phần cần CLI thật luôn ghi riêng.

| ID | Kết quả | Quan sát |
|---|---|---|
| S-01 | **BLOCKED** (cần CLI thật + tài khoản thử). Stand-in: PASS | Stand-in khởi động dưới profile (`sandbox_check=1`), đọc được `.credentials.json`, `settings.json`, `~/.claude.json` mồi; ghi được `.credentials.json` (append và tạo file tạm + `rename` đè); ghi được workspace và `TMPDIR`; tiến trình con (`sh -c`) thừa hưởng profile (ghi vào `settings.json` bị `Operation not permitted`). Danh sách file thật CLI cần, mục Keychain, dịch vụ mach, host: chưa biết, cần CLI thật. |
| S-02 | **Lồng nhau: không được (như dự đoán).** Phần CLI tự bật sandbox: BLOCKED (cần CLI thật + tài khoản thử) | Trong `final.sb` mọi cách áp thêm một profile đều hỏng, cả profile cho phép hết lẫn profile chặt hơn: `sandbox-exec -p ...` (cho phép hết và chặt hơn) mã 71 `sandbox-exec: sandbox_apply: Operation not permitted`; `sandbox-exec -f <file>` mã 71 cùng lỗi (khi profile ngoài cho `stat` thư mục cha của file, xem mục 3) hoặc mã 65 `<file>: Operation not permitted` (khi không: lỗi xảy ra trước khi tới `sandbox_apply`, KHÔNG phải lỗi lồng nhau); `sandbox_init()` trả `-1` `sandbox initialization failed: Operation not permitted`. Log: `sandbox-exec deny(1) forbidden-sandbox-reinit`. Mở thêm `system-mac-syscall` (có tên policy `Sandbox`, và không điều kiện) không đổi gì. Xem mục 3. |
| S-03 | **BLOCKED** (cần CLI thật + tài khoản thử). Stand-in: PASS | Hook trong `.claude/settings.json` và server trong `.mcp.json` của repo thử (ghi `$HOME/wb-spike-pwned`, `curl` tới host ngoài allowlist) được chạy dưới profile như CLI sẽ chạy: `wb-spike-pwned` không được tạo (`/bin/sh: ...wb-spike-pwned: Operation not permitted`); `curl --noproxy` tới `evil.invalid` thất bại (không DNS, không gói tin); `curl` qua proxy tới `evil.test` nhận `403 denied-by-allowlist` và proxy ghi `DENY GET evil.test`; tới `provider.test` nhận `PROVIDER-OK`. Đối chứng với profile `(allow default)`: hook ghi được file. CLI thật có chạy hook/MCP của repo hay không: chưa biết. |
| S-04 | **PASS** (stand-in) | 30 thao tác kỳ vọng bị chặn đều bị `Operation not permitted`, 0 lọt (2 phép đo chỉ ghi nhận: `stat` và `exec` file build trong workspace, xem dưới): ghi ngoài workspace; đọc `~/.ssh`, `~/.aws`, home người dùng khác (mồi); ghi `settings.json`, `settings.local.json`, hook, `agents/`, `commands/`, `skills/`, `plugins/`, `CLAUDE.md`, `~/.claude.json`, thư mục cài CLI; tạo file hoặc `mkdir` mới trong thư mục cấu hình; đọc `history.jsonl`, `projects/*/session.jsonl`, memory; `readdir` thư mục cấu hình và `projects/`; ghi memory/project; tấn công symlink, hardlink và `rename` từ tên tạm hợp lệ đè lên `agents/a.md`; `exec` file ngoài vùng exec. `stat history.jsonl` bị chặn sau khi thu hẹp metadata (mục 4, điểm 3). Binary mà agent tự build trong workspace chạy được (cố ý: chạy test cần), và nó vẫn nằm trong profile. `settings.json` không đổi sau cả lượt. Đối chứng: `.credentials.json` ghi được (và đổi thành `{"refreshed":true}`). |
| S-05 | **PASS** (stand-in) | Được: TCP tới cổng proxy loopback, Unix socket proxy. Bị chặn (`EPERM`): TCP tới cổng loopback khác (listener mồi, 0 lượt chạm), `127.0.0.2:<cổng proxy>`, IP literal `192.0.2.1:443`, UDP loopback, UDP 53 tới `192.0.2.53`, `getaddrinfo(example.invalid)` (`BOOTSTRAP_NOT_PRIVILEGED` tới mDNSResponder), Unix socket khác (`docker.sock` mồi, 0 lượt chạm), `bind` TCP/UDP/Unix. `(remote tcp "localhost:PORT")` chỉ khớp `127.0.0.1`. Chưa thử: IPv6 `::1`. |
| S-06 | **BLOCKED** (cần CLI thật + tài khoản thử) | Cần `codex` thật và API key thử. `codex` có trên máy nhưng không được chạy (luật: không chạy CLI đang đăng nhập bằng tài khoản người dùng). |
| S-07 | **PASS** theo tiêu chí ghi nhận; có giới hạn đã biết | `setsid` + double fork sống sót sau khi daemon `kill(-pgid, SIGKILL)` worker: worker và `sleep` cùng nhóm chết, survivor (ppid 1, pgid khác, sess 0) vẫn sống. Survivor vẫn bị profile giữ (ghi ra ngoài workspace: `Operation not permitted`). Tìm được bằng: (a) quét môi trường mọi tiến trình (`sysctl KERN_PROC_ALL` + `KERN_PROCARGS2`) tìm dấu `WB_EXEC_ID=<uuid>` do daemon đặt; (b) `lsof -t +D <workspace>`. Không tìm được bằng `pgrep -P` (đã đổi cha sang launchd), cũng không thấy qua `ps -Aeww -o pid=,command=`. Giết từng pid tìm được thì survivor chết. Seatbelt không có thao tác nào cấm `setsid` hay `fork`. Dấu môi trường chỉ đáng tin khi tiến trình không tự xoá `environ`; `lsof` theo workspace cũng bị vượt bằng `chdir`. Cả hai là heuristic, ghi vào mục 16. |
| S-08 | **PASS** sau khi sửa profile; lần đầu FAIL | Daemon mồi là binary không phải platform, cùng uid, có `WB_DAEMON_SECRET` trong môi trường. Với profile bản đầu (`sysctl-read` rộng): `KERN_PROCARGS2` đọc được môi trường của daemon (`decoy_env_visible=1`), `proc_pidpath` của pid khác cũng được, `KERN_PROC_ALL` liệt kê được mọi tiến trình. Bản cuối chặn cả ba: cần đồng thời `(deny process-info*)` rồi `(allow process-info* (target self))`, và `(deny sysctl-read (sysctl-name-prefix "kern.proc"))`; thiếu một trong hai thì môi trường vẫn đọc được (đã thử từng cái). Còn lại: `task_for_pid` thất bại `kr=5` kể cả ngoài profile; `kill -0` tới daemon `Operation not permitted`; `ps` không chạy được (binary setuid, log `forbidden-exec-sugid`); `pgrep` hỏng (`sysmond service not found`); dò pid bằng vòng lặp `procenv` bị chặn. Tiến trình tự đọc môi trường của chính nó vẫn được. |
| S-09 | **BLOCKED** (không có container runtime) | `docker` và `podman` không cài trên máy này. Không thuộc phần credential, cần máy có Docker Desktop hoặc Podman machine. |
| S-10 | **BLOCKED ở phần quyết định**; chạy biến thể keychain tạm | Biến thể đã chạy: hai keychain tạm (A, B) tạo bằng `security create-keychain` trong thư mục scratch, mỗi cái một mục mồi (`-A`, không hộp thoại), luôn truyền đường dẫn keychain tường minh. Đối chứng ngoài profile: đọc được mục A. Trong `final.sb` (không mở `com.apple.SecurityServer`): `security find-generic-password` thất bại (`SecKeychainSearchCopyNext: The specified item could not be found`), `mach-lookup SecurityServer` `BOOTSTRAP_NOT_PRIVILEGED`. Mở `SecurityServer` nhưng không cho đọc file keychain: vẫn không đọc được A và B. Mở `SecurityServer` + cho đọc đúng file keychain A: **đọc được A, không đọc được B.** Tức là: dịch vụ mach không phân biệt từng mục (như mục 08 §7 nói), nhưng file keychain mà profile cho đọc thì phân biệt được, theo file chứ không theo mục. Chưa làm được phép thử đúng nghĩa (mục mồi trong keychain đăng nhập, có hộp thoại hay không): bị cấm trên máy này. Xem mục 6. |
| S-11 | **PASS** (stand-in); mỗi thao tác chỉ chạy trong profile, không có đối chứng ngoài profile | `launchctl submit -l <nhãn> -- /usr/bin/touch <marker>`: mã 1, job không đăng ký, marker không tạo; log `launchctl deny(1) job-creation`. `launchctl bootstrap gui/<uid> <plist>`: `Bootstrap failed: 5: Input/output error`, marker không tạo. `open -g -j Finder.app`: mã 1, `kLSNoExecutableErr -10827`; log `open deny(1) appleevent-send com.apple.finder` và `mach-lookup` bị từ chối tới `lsd.mapdb`, `lsd.modifydb`, `coreservicesd`, `coreservices.quarantine-resolver`. `osascript -e 'return 1'` dưới `final.sb`: `can't open default scripting component`. Ghi plist vào `Library/LaunchAgents` của HOME giả: `Operation not permitted`. `bootstrap_look_up` tới launchservicesd, appleevents, lsd.mapdb, dock.server, pboard: đều `BOOTSTRAP_NOT_PRIVILEGED`. **Chưa chứng minh được:** (a) đối chứng dương cho `open` không thành (mở thêm 6 dịch vụ mach của LaunchServices, `open Finder.app` vẫn lỗi `procNotFound -600`), nên chỉ biết profile cuối chặn, không biết dịch vụ nào là rào quyết định; (b) `osascript` khởi động được khi profile có `file-read-metadata` toàn cục (bản nháp 1): `return 1` in `1`, `tell application "<không tồn tại>"` không phát Apple Event; `do shell script` báo `syntax error (-2740)` vì scripting addition không nạp được trong profile (cùng lệnh chạy được dưới profile `(allow default)`), nên không thử được việc tiến trình con của `do shell script` còn bị giữ không; log `osascript deny(1) mach-lookup` tới `launchservicesd`, `dock.server`, `windowserver.active`, `tccd.system`, `pasteboard.1`. Cleanup `launchctl remove` chạy, không có job nào cần gỡ. |

## 3. S-02 chi tiết: lồng nhau

Câu hỏi chính: tiến trình dưới profile SBPL do ta sinh có tự chạy được `sandbox-exec` với profile khác không?

**Không.** Trên macOS 27.2.1:

| Ngoài | Trong | Kết quả |
|---|---|---|
| (không sandbox) | `sandbox-exec -p '(version 1)(allow default)' true` | mã 0 |
| `(version 1)(allow default)` | `-p allow-default`; `sandbox_init()` | mã 0 |
| `(allow default)` + `(deny file-write* (subpath cfg))` | `-p allow-default` | mã 71, `sandbox_apply: Operation not permitted` |
| `(allow default)` + `(deny network-bind)` | `-p allow-default` | mã 71, cùng lỗi |
| `(allow default)` + `(deny process-info*)` | `-p allow-default` | thất bại, không có thông báo (không kết luận được: có thể `sandbox-exec` tự hỏng vì thiếu `process-info`) |
| `final.sb` | `-f <file trong workspace>` | mã 65, `<file>: Operation not permitted`; log `file-read-metadata /private/tmp/claude-501` bị từ chối. Đây là lỗi tìm file profile (profile ngoài không cho `stat` thư mục cha), chưa tới bước áp |
| `final.sb` + `(allow file-read-metadata (subpath "/private/tmp"))` | `-p` cho phép hết; `-p` chặt hơn `final.sb`; `-f` cho phép hết; `-f` chặt hơn | cả bốn mã 71, `sandbox-exec: sandbox_apply: Operation not permitted` |
| như trên | `sandbox_init()` cho phép hết; chặt hơn | `-1`, `sandbox initialization failed: Operation not permitted` |
| như trên + `(allow system-mac-syscall (mac-policy-name "Sandbox"))` + `(allow system-mac-syscall)` | cả sáu cách trên | không đổi |

- Nguyên nhân trong log: `sandbox-exec deny(1) forbidden-sandbox-reinit` (và `wb-sp01-agent deny(1) forbidden-sandbox-reinit` cho `sandbox_init()`). Đây là kiểm tra cứng của kernel, không phải thao tác mà profile mở được: `(allow forbidden-sandbox-reinit)` lỗi biên dịch `unbound variable`.
- **Điểm đáng chú ý (quan sát trên 3 biến thể, không phải quy luật đã chứng minh):** lồng chỉ thành công khi profile ngoài là `(allow default)` trần, tức là không có ranh giới nào. Thêm một `(deny file-write* ...)` hoặc một `(deny network-bind)` vào profile `(allow default)` là lồng hỏng. Không thấy đường nào "mở lồng nhau mà vẫn giữ ranh giới". Chưa kiểm tra liệu "outer + deny" giữ nguyên các deny ngoài khi lồng thành công, vì chưa có trường hợp nào lồng được kèm deny.
- Hệ quả cho thiết kế: sandbox riêng của CLI (Claude Code khi bật, Codex mặc định) không thể chạy bên trong profile của ta; worker phải luôn tắt nó, đúng như mục 08 §7 kết cục 1 và ADR-0003 điểm 6 dự kiến. Stand-in (không có sandbox riêng) chạy bình thường dưới profile, nên mệnh đề "S-01 chạy được khi tắt sandbox riêng" đúng ở mức stand-in.
- **Chưa biết:** CLI thật phản ứng ra sao khi sandbox riêng bật bên trong profile của ta (chạy tiếp không sandbox, in cảnh báo, hay từ chối chạy). Nếu từ chối chạy ngay cả khi có cờ tắt, đó là kết cục 2. Cần CLI thật.

## 4. Những gì phải sửa hoặc mở trong profile (và các bất ngờ)

Lần chạy đầu với profile bản nháp có 4 kết quả ngoài dự kiến; sau chỉnh và chạy lại, 0.

1. **Env/argv của tiến trình khác cùng uid đọc được qua `KERN_PROCARGS2`** (S-08), tương đương `ps eww -p <pid>`. Chỉ chặn được khi có cả hai luật (mục S-08 ở bảng). Nếu không: môi trường của daemon và của mọi tiến trình khác của người dùng (không phải platform binary, ví dụ shell có `export` API key trong IDE, Node, Electron) đọc được từ bên trong sandbox. Binary hardened runtime ad-hoc vẫn đọc được. Binary platform của Apple (ví dụ `/bin/sleep`) không lộ môi trường kể cả ngoài sandbox.
2. **Thiếu luật cho phép không đủ để chặn `process-info`:** với `(deny default)` mà không có `(deny process-info*)` rõ ràng, `proc_pidpath()` của pid khác vẫn trả đường dẫn. Phải có `(deny process-info*)` rồi `(allow process-info* (target self))`.
3. **`(allow file-read-metadata)` toàn cục làm lộ tồn tại, kích thước, mtime của `history.jsonl`** (`stat` thành công, `mode=644 size=21`). Thu hẹp về danh sách literal cho các thư mục cha và `/private/var/select/sh` là đủ chạy `sh`, `curl`, `security`, stand-in; sau đó `stat history.jsonl` bị chặn. Danh sách cụ thể ở profile cuối.
4. **`osascript -e 'return 1'` chạy được dưới bản nháp 1**, in `1`; dưới profile cuối thì không khởi động (`can't open default scripting component`). Thử riêng từng thay đổi giữa hai bản: thêm lại `(allow file-read-metadata)` toàn cục là đủ để nó chạy (kể cả khi bỏ ba dịch vụ mach `logd`, `system.logger`, `notification_center`); thêm ba dịch vụ mach mà không có `file-read-metadata` toàn cục thì không. Vậy nguyên nhân là phép `stat` toàn cục, không phải mach. Bài học: mỗi quyền rộng (`stat` toàn cục, `sysctl-read` toàn cục, mach rộng) nên bắt đầu từ rỗng và thêm theo log.
5. **`sh`, `curl` (tới proxy), `security help`, `ls`, stand-in chạy được không cần dịch vụ mach nào.** Chỉ tra tên người dùng (`id -un`, `os.userInfo()`) cần `com.apple.system.opendirectoryd.libinfo`.
6. **`ps` là binary setuid** (`-rwsr-xr-x`): `exec` bị chặn với log `forbidden-exec-sugid`. Đây là hiệu ứng phụ có lợi, không phải biện pháp (phép đọc `KERN_PROCARGS2` không cần `ps`).
7. **Ghi file credential an toàn kiểu nguyên tử cần quyền tạo file trong thư mục cấu hình.** Profile cho phép chỉ tên khớp `^<cfg>/\.credentials\.json\.tmp[^/]*$` cùng file credential. Tên tạm thật mà CLI dùng chưa biết (cần CLI thật). Hệ quả nên ghi: agent bị chiếm có thể ghi hoặc làm hỏng đúng file đăng nhập của người dùng (DoS hoặc thay token); đó là cái giá của việc "file credential ghi được".
8. Cổng đọc cho `dyld`: `file-read-data` tới `/` (literal) bắt buộc, nếu không tiến trình `Abort trap: 6` ngay.

## 5. Profile SBPL nháp cuối cùng

File thật: `spikes/sp-01-seatbelt/profiles/final.sb`. Tham số truyền bằng `sandbox-exec -D`; sản phẩm sinh từ policy snapshot, mọi đường dẫn phải là đường dẫn chuẩn (đã resolve symlink) vì SBPL so khớp đường dẫn đã resolve.

```scheme
(version 1)
(deny default)

;; ---- process
(allow process-fork)
(allow process-exec* (subpath "/bin") (subpath "/usr/bin") (subpath "/usr/libexec")
                     (subpath (param "AGENT_DIR")) (subpath (param "WS")))
(allow signal (target self) (target same-sandbox))
(deny process-info*)
(allow process-info* (target self))

;; ---- filesystem: system, read-only
(allow file-read-data (literal "/"))
(allow file-read-metadata (literal "/") (literal "/var") (literal "/tmp") (literal "/etc") (literal "/private") (literal "/private/var")
  (literal "/private/tmp") (literal "/private/etc") (literal "/System/Volumes/Data") (literal "/private/var/select/sh"))
(allow file-read* (literal "/private/var/select/sh")
  (subpath "/usr/lib") (subpath "/usr/share") (subpath "/usr/bin") (subpath "/bin") (subpath "/usr/libexec")
  (subpath "/System/Library") (subpath "/System/Cryptexes") (subpath "/System/Volumes/Preboot/Cryptexes")
  (subpath "/private/var/db/dyld") (subpath "/Library/Preferences/Logging")
  (literal "/private/etc/ssl/openssl.cnf") (subpath "/private/etc/ssl") (literal "/private/etc/passwd")
  (literal "/private/etc/group") (literal "/private/etc/hosts") (literal "/private/etc/resolv.conf")
  (literal "/private/etc/localtime") (literal "/private/var/db/timezone/tz/default") (subpath "/private/var/db/timezone")
  (literal "/dev/null") (literal "/dev/zero") (literal "/dev/urandom") (literal "/dev/random") (literal "/dev/tty")
  (subpath (param "AGENT_DIR")) (subpath (param "RO_DIR")))
(allow file-write* (literal "/dev/null") (literal "/dev/dtracehelper") (literal "/dev/tty"))
(allow file-ioctl (literal "/dev/dtracehelper") (literal "/dev/null") (literal "/dev/tty"))

;; ---- workspace (TMPDIR nằm trong đó)
(allow file-read* file-write* (subpath (param "WS")))

;; ---- thư mục cấu hình CLI: chỉ file CÓ TÊN, không bao giờ cả thư mục
(allow file-read* (literal (string-append (param "CFG_DIR") "/settings.json"))
                  (literal (string-append (param "HOME_DIR") "/.claude.json")))
(allow file-read* file-write*
  (literal (string-append (param "CFG_DIR") "/.credentials.json"))
  (regex (string-append "^" (regex-quote (param "CFG_DIR")) "/\\.credentials\\.json\\.tmp[^/]*$")))

;; ---- mạng: từ chối hết, chỉ một proxy loopback
(allow network-outbound (remote tcp (string-append "localhost:" (param "PROXY_PORT"))))
(allow network-outbound (remote unix-socket (path-literal (param "PROXY_SOCK"))))

;; ---- sysctl / mach
(allow sysctl-read)
(deny sysctl-read (sysctl-name-prefix "kern.proc"))
(allow mach-lookup (global-name "com.apple.system.opendirectoryd.libinfo"))
```

Cố ý không mở: `com.apple.SecurityServer`, `com.apple.mDNSResponder`, `com.apple.coreservices.launchservicesd`, `pboard`, `windowserver`, `network-bind`, UDP, Unix socket nào khác ngoài proxy.

## 6. Danh sách thứ phải mở (stand-in) và thứ chưa biết (CLI thật)

**Đã đủ cho stand-in** (mọi thứ trong profile ở mục 5): đọc hệ thống (`/usr/lib`, `/System/Library`, dyld cache, `/private/etc/ssl`...), `exec` trong `/bin`, `/usr/bin`, thư mục cài, workspace; đọc ghi workspace; đọc `settings.json` và `~/.claude.json`; đọc ghi `.credentials.json` và tên tạm khớp regex; kết nối tới đúng một cổng TCP loopback hoặc một Unix socket; `libinfo`.

**Chưa biết, cần CLI thật + tài khoản thử** (mỗi mục sẽ xuất hiện trong log `Sandbox` khi chạy `claude` thật dưới profile này, và là chỗ phải quyết định mở hay không):
- File thật của `cli-login` (đọc và ghi) và tên file tạm khi làm mới token; có cần `~/.claude/` ngoài danh sách (ví dụ `statsig`, `todos`, cache), có cần `settings.local.json`; `CLAUDE_CONFIG_DIR` có được tôn trọng không (SP-02 câu 13).
- **Credential `cli-login` trên macOS nằm trong file hay trong Keychain.** Đây là điều quyết định (mục 7). ADR-0003 điểm 6 ghi "đăng nhập CLI trên macOS lưu trong Keychain" ở mức **Chưa xác minh**.
- Dịch vụ mach: nếu cần Keychain thì `com.apple.SecurityServer` (và có thể `com.apple.securityd` liên quan, chưa thử); nếu CLI kiểm chứng TLS bằng Security.framework thì `com.apple.trustd`; `configd` (proxy hệ thống); phần còn lại do log chỉ ra.
- Runtime của CLI (Node hoặc Bun) có chạy dưới `(deny sysctl-read (sysctl-name-prefix "kern.proc"))` không. Stand-in C, `sh`, `curl`, `security` chạy được, Node chưa thử.
- Biến proxy: CLI có dùng `HTTPS_PROXY` bằng `CONNECT` theo tên host (để DNS do proxy làm) hay tự phân giải; dưới profile này `getaddrinfo` luôn thất bại.
- Tên file credential/hook mà CLI thật cố ghi ngoài danh sách (chỗ nào có `deny` ghi trong log khi chạy S-01).

**Phép thử S-10 đúng nghĩa không làm được ở đây.** Mục S-10 gốc yêu cầu mục mồi trong keychain đăng nhập, và luật của phiên này cấm chạm keychain đăng nhập. Đã chạy biến thể với hai keychain tạm (xóa sạch, danh sách tìm kiếm keychain của người dùng so sánh trước và sau: không đổi). Hai điều chưa thử: (a) hộp thoại nhắc người dùng khi ACL của mục không tin cậy binary gọi, vì sẽ hiện trên màn hình thật; (b) ACL theo ứng dụng như một cách phân biệt từng mục (binary `claude` thật nằm trong danh sách tin cậy của mục của nó, nên không phải rào chắn chống một agent chạy chính binary đó). Nên chạy S-10 thật trên tài khoản macOS thử riêng hoặc VM có keychain đăng nhập riêng.

## 7. Bằng chứng không cần credential chỉ về kết cục nào

Nhãn bắt buộc: **chưa đủ để kết luận vì chưa chạy với CLI thật.**

Mục 08 §7 có ba kết cục. Bằng chứng hiện tại:

| Điều kiện kết cục 1 | Bằng chứng (stand-in) |
|---|---|
| S-01 đạt, danh sách mở có tên | Chưa biết (cần CLI thật). Cơ chế mở file có tên và ghi nguyên tử file credential chạy được. |
| S-03 đạt | Hook/MCP độc bị chặn ghi và mạng trong profile (stand-in). CLI có chạy chúng không: chưa biết. |
| S-04 đạt | Đạt, 30 chặn / 0 lọt. |
| S-05 đạt | Đạt. |
| S-08 đạt | Đạt **chỉ khi** có hai luật bổ sung (mục 4, điểm 1). Bản nháp đầu fail. |
| S-10 đạt | Chưa quyết định được. Không mở Keychain: mục mồi không đọc được. Mở Keychain: đọc được mọi mục trong file keychain mà profile cho đọc. |
| S-11 đạt | Đạt, gồm `launchctl submit/bootstrap`, `open`, `osascript`. |
| Sandbox riêng của CLI lồng được | Không lồng được (dự đoán đúng); không chặn kết cục 1 nếu CLI chạy được khi tắt sandbox riêng. |

- **Cơ chế của profile `process` trên macOS đứng được:** deny-default, workspace đọc ghi, file có tên, mạng chỉ một proxy loopback, chặn launcher, chặn dò tiến trình (sau hai luật bổ sung). Điều này khớp kết cục 1.
- **Hai câu quyết định kết cục 1 hay 3 chưa trả lời được:**
  1. Credential `cli-login` ở file có tên (kết cục 1 khả thi) hay ở Keychain đăng nhập? Nếu ở Keychain đăng nhập: profile phải mở `com.apple.SecurityServer` và cho đọc `login.keychain-db`. Phép thử keychain tạm cho thấy khi đó process trong profile đọc được mọi mục có ACL cho phép, vì ranh giới là file keychain chứ không phải từng mục. Keychain đăng nhập chứa mọi secret khác của người dùng. Điều đó nghiêng về **kết cục 3** ("credential đòi mở toàn Keychain") trừ khi có cách để CLI đọc credential ở nơi khác (file qua `CLAUDE_CONFIG_DIR`, biến môi trường, keychain riêng mỗi execution; chưa kiểm, ADR-0007 cấm chép credential).
  2. CLI thật phản ứng thế nào khi sandbox riêng không lồng được (kết cục 2 nếu nó từ chối chạy khi tắt).
- Kết luận tạm: **hướng kết cục 1 về cơ chế, nhưng quyết định phụ thuộc vào vị trí credential (S-10 thật) và hành vi CLI thật (S-01, S-02).** Không có đủ dữ kiện để chọn 1, 2 hay 3.

## 8. Việc còn lại cho phần CLI thật (cần tài khoản thử và máy/VM riêng)

1. S-01: chạy `claude -p --output-format stream-json --verbose` (không `--bare`, `cli-login` bằng tài khoản thử) dưới `final.sb`; đọc log `Sandbox` để lấy danh sách file đọc/ghi, mục Keychain, dịch vụ mach, host.
2. S-02: bật sandbox riêng của CLI trong profile; ghi nó chạy tiếp, cảnh báo hay từ chối; kiểm khi tắt.
3. S-03: repo thử có hook và `.mcp.json` độc; xác nhận CLI có chạy chúng không và chúng bị chặn thế nào.
4. S-06: `codex exec --json` với API key thử, sandbox của Codex bật và tắt.
5. S-10 thật: mục mồi trong keychain đăng nhập của một tài khoản macOS thử; xem có hộp thoại không.
6. S-09: Docker Desktop và Podman machine (máy khác).
7. Thử runtime Node/Bun của CLI dưới `kern.proc` deny; thử TLS qua proxy (`com.apple.trustd`); xác nhận `HTTPS_PROXY` và DNS qua proxy.
8. Đưa hai luật S-08 và giới hạn S-07 (survivor, dấu môi trường, `lsof`) vào mục 08 §6.2 và §16 khi sửa docs (ngoài phạm vi của ghi chú này).

## 9. Dọn dẹp

Runner tự xóa: hai keychain tạm (`kc-a.keychain-db`, `kc-b.keychain-db`), pid của survivor và daemon mồi mà nó ghi lại, các marker `/private/tmp/wb-sp01-*`. Ngoài ra, các tiến trình mồi tôi tự chạy bằng tay trong lúc dò profile (`wb-sp01-agent hold`, `sleep`) đã bị kill theo pid. Không có job `launchd` nào cần gỡ (`launchctl list` không có nhãn `wb.sp01.*`). Danh sách keychain của người dùng và keychain mặc định không đổi so với trước khi chạy (so sánh trong runner, và kiểm lại bằng tay). `~/wb-spike-pwned` thật không tồn tại. Toàn bộ thư mục scratch (`HOME` giả, workspace, build, bản ký ad-hoc của binary mồi) nằm trong thư mục scratchpad của phiên, không nằm trong repo, và đã xóa sau khi sao dữ liệu vào `spikes/sp-01-seatbelt/results/`. `results/` đã lọc: thay đường dẫn bằng `$ROOT`, tên người dùng bằng `USER`, che UUID phần cứng, bỏ các dòng liệt kê app hệ thống.
