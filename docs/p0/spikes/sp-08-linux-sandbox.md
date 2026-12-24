# SP-08: nền sandbox Linux: user namespace, Landlock, seccomp, `RLIMIT_AS`, EOF trên stdin của container

Ngày chạy: 2026-12-24, runner GitHub `ubuntu-24.04`, run 51506243832. Mã: `spikes/sp-08-linux-sandbox/` (spike bỏ đi, không phải mã sản phẩm; cách chạy trong `README.md` của nó), cùng mã ở nhánh `wip/sp-08-linux-sandbox`. Câu hỏi và tiêu chí: `docs/p0/10-implementation-plan-acceptance-tests.md` §4 SP-08. Quyết định rút ra: ADR-0029 (accepted 2026-12-24).

## Kết luận

| # | Câu hỏi | Kết quả |
|---|---|---|
| 1 | User namespace không đặc quyền trên Ubuntu 24.04 | **KHÔNG trên máy nguyên trạng** (AppArmor chặn); **CÓ** sau khi cài một profile AppArmor nhỏ cho đúng một binary |
| 2 | Crate seccomp; tự dựng namespace hay gọi `bwrap` | Cả hai cách đạt 38 trên 38 khi có profile. Chọn tự dựng, `landlock` và `seccompiler` (ADR-0029) |
| 3 | `RLIMIT_AS` với runtime kiểu Node | **Không dùng được**: từ 8 GiB trở xuống Node hỏng, từ 16 GiB chạy. Đo trên Node, không phải CLI thật |
| 4 | Worker trong container có thấy EOF trên stdin khi daemon chết không | **CÓ, khi `StdinOnce = true`**. Docker rootful với `StdinOnce = false`: không EOF, container chạy tiếp |

Tổng: `SUMMARY pass=135 fail=15 not_run=2 info=66 complete=yes`. Job kết thúc đỏ vì có dòng FAIL; đó là kết quả, không phải lỗi của spike.

**Tiêu chí "Đạt" của mục 10 §4:** đạt trên runner này chỉ sau khi cài profile AppArmor; máy nguyên trạng thì trượt. Theo 10-PM-2 (a) của `docs/specs/WB-010.md`, runner được tính vừa là runner CI vừa là bản phân phối đích cho M3; phải chạy lại trên một máy Linux thường trước khi đóng M4.

15 dòng FAIL:
- 2: `own` và `bwrap` không khởi động trên máy nguyên trạng (câu 1).
- 12: profile seccomp mặc định của podman không từ chối 12 lời gọi (câu 2, phần container).
- 1: ghi được `/var/tmp` trong container (câu 2, phần container).

2 dòng NOT RUN: mọi phép kiểm của `own` và của `bwrap` khi không có profile, vì sandbox không khởi động.

Chưa làm hoặc chưa kiểm:
- Chỉ một máy, một lần chạy: runner của GitHub, x86_64. Chưa chạy trên máy Linux thường, arm64, hay bản phân phối khác.
- **CLI `claude` thật chưa chạy** trong sandbox này. Node chỉ là chương trình thay thế.
- Luật của egress proxy, SEC-06 đến SEC-09, watchdog, và tấn công giới hạn tài nguyên (SEC-14, SEC-15) không nằm trong spike.
- Tác dụng của `cpu.max` và `--cpus` chưa đo.
- Docker rootless, Docker Desktop và chính crate `bollard` chưa chạy; spike gọi tay cùng API attach.
- `perf_event_open`, socket `AF_PACKET` và lời gọi `unshare` kiểu x32: chỉ là INFO, vì trên máy này chúng thất bại cả khi không có sandbox (không có đối chứng dương).
- Bộ lọc của ta chồng lên profile mặc định của runtime trong container: chưa đo.
- Giấy phép của `landlock` và `seccompiler`: chưa kiểm (`cargo deny` kiểm khi thêm vào workspace).

## Máy và phiên bản

Ubuntu 24.04.5, kernel 7.0.0-1020-azure x86_64, uid 1001, không trong container. Landlock ABI 8. AppArmor bật, `kernel.apparmor_restrict_unprivileged_userns=1`, `kernel.apparmor_restrict_unprivileged_unconfined=0`, `kernel.unprivileged_userns_clone=1`, `kernel.yama.ptrace_scope=1`, `kernel.io_uring_disabled=0`. `bubblewrap` 0.9.0-1ubuntu0.3, Node v22.23.5, podman 4.9.3 rootless, docker 28.0.4 rootful. Crate: `landlock` 0.4.8, `seccompiler` 0.5.0, `libc` 0.2.192.

## Câu 1: user namespace không đặc quyền

Máy nguyên trạng (nguyên văn):
```
FAIL Q1 [own needs=none] the sandbox does not start: rc=70 probe: setup: write setgroups: Permission denied (os error 13)
FAIL Q1 [bwrap needs=none] the sandbox does not start: rc=1 bwrap: loopback: Failed RTM_NEWADDR: Operation not permitted
```

Profile đủ để cả hai cách chạy:
```
abi <abi/4.0>,
include <tunables/global>
profile <tên> "<đường dẫn binary>" flags=(unconfined) {
  userns,
}
```
- Cài một lần, cần quyền root. Không đổi sysctl nào.
- Profile trên `bwrap` cho mọi chương trình trên máy mượn `bwrap` để mở user namespace. Profile trên binary của ta hẹp hơn.
- **Giới hạn, suy luận từ cách AppArmor hoạt động, chưa thử:** profile gắn theo đường dẫn và không giam binary. Một chương trình cùng máy chạy binary đó với `LD_PRELOAD` hoặc theo dõi nó bằng `ptrace` vẫn có thể mượn quyền `userns`. Nó hẹp hơn, không kín.
- Tiến trình con giữ nhãn của profile sau `exec` (thấy ở `bwrap`). Việc agent tạo namespace mới do seccomp chặn, không phải AppArmor.

Session trên runner không có cgroup được uỷ quyền (`/system.slice/hosted-compute-agent.service` không ghi được). Trong một unit người dùng của systemd với `Delegate=yes`: `memory.max=64M` giết tiến trình xin 256 MiB, `pids.max=16` trả `EAGAIN`. Tiến trình phải tự chuyển vào một cgroup lá trước khi bật controller.

## Câu 2: cách dựng, crate, độ phủ

| Cách | Cần gì | PASS / FAIL / NOT RUN |
|---|---|---|
| `own` (tự dựng) | profile trên binary của ta | 38 / 0 / 0 |
| `bwrap` | gói `bubblewrap`, profile trên `bwrap` | 38 / 0 / 0 |
| `lsm` (chỉ Landlock và seccomp) | không gì | 26 / 0 / 0 của phần nó phủ; **không phủ** mạng, socket của host, đối số tiến trình, tiến trình con tự tách |

- SEC-01, SEC-04, SEC-05 dạng thô đạt với `own` và `bwrap`. Kill worker hoặc tiến trình giám sát kéo theo cháu đã tự tách (10C-09).
- **`PR_SET_DUMPABLE = 0` là bắt buộc.** Thiếu nó, tiến trình cùng user đọc được bộ nhớ và descriptor của worker trong mọi hồ sơ, kể cả container (`errno=0`); có nó thì bị từ chối (`errno=13`). Spike cố ý đặt `PR_SET_PTRACER_ANY` để Yama không che kết quả. `exec` xoá cờ này, nên chính worker phải đặt nó.
- `seccompiler` không tự kiểm bit x32 của số lời gọi hệ thống: cần một đoạn chặn viết tay. `clone3` trả `ENOSYS` để `libc` lùi về `clone`, vì seccomp không đọc được cờ của `clone3`.
- **Netlink bị từ chối**, nên `os.networkInterfaces()` của Node ném lỗi. Chương trình thử bắt lỗi và chạy tiếp; đọc repo, ghi `out/`, git, thread và gọi qua relay đều đạt. CLI thật (Bun) có gọi hàm này và chịu được lỗi không: **chưa xác minh**.

### Container (podman 4.9.3 rootless, không đổi máy)

Chạy với `--network none --cap-drop all --security-opt no-new-privileges --read-only --tmpfs /tmp`, user không phải root, giới hạn bộ nhớ và số tiến trình.
- Profile seccomp mặc định **không từ chối**: `ptrace`, `process_vm_readv`, `mount`, `unshare`, `unshare` có user namespace, `setns`, `clone` có user namespace, `clone3`, `keyctl`, socket `AF_NETLINK`, `AF_VSOCK`, `AF_ALG`. Nó từ chối `bpf`, `perf_event_open`, `io_uring_setup`. Hồ sơ `container` cần bộ lọc của ta.
- **Rootfs:** spike **có** truyền `--read-only`. Dòng FAIL "write to the root filesystem" ghi vào `/var/tmp`. Podman mặc định gắn tmpfs vào `/run`, `/tmp`, `/var/tmp` khi dùng `--read-only` (`--read-only-tmpfs`, mặc định bật), nên nhiều khả năng đây là tmpfs bỏ đi, không phải rootfs ghi được. Đó là suy luận từ tài liệu podman, log không chứng minh. Sản phẩm tắt tmpfs tự động đó, và test ghi cả `/usr` lẫn `/var/tmp`.

## Câu 3: `RLIMIT_AS`

Node với giới hạn 1, 2, 4, 8 GiB: hỏng khi cấp buffer hoặc bộ nhớ WebAssembly. Với 16 và 64 GiB: chạy. Giới hạn cao như vậy không bảo vệ gì. Giữ quyết định của 08 §6.1: cgroup khi có, không thì watchdog.

## Câu 4: EOF trên stdin khi tiến trình giám sát chết

| Runtime | `StdinOnce` | EOF | Container sau đó |
|---|---|---|---|
| podman rootless | true | có | kết thúc |
| podman rootless | false | có | kết thúc |
| docker rootful | true | có | kết thúc |
| docker rootful | false | **không** | **chạy tiếp** |

Tìm container theo nhãn rồi xoá đạt trong mọi trường hợp, và vẫn là đường bảo đảm của ADR-0009.
