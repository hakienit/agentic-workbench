# SP-09, candidate 1: the host-side observer of one container (throwaway).
# usage: watch.py <scope dir> <host pid of container pid 1> <gate file> <result file>
# One poll() over an inotify descriptor (memory.events of the scope and of its "container" child, written by the
# kernel) and a pidfd of pid 1. It is armed first, then it creates the gate file that lets the worker start. On
# every wake it reads memory.events again. It records what the LAST successful reads saw before the scope was removed.
import ctypes
import os
import select
import sys
import time

scope, pid, gate, out = sys.argv[1], int(sys.argv[2]), sys.argv[3], sys.argv[4]
levels = {"scope": scope, "ctr": scope + "/container"}
IN_MODIFY, IN_DELETE_SELF = 0x2, 0x400

libc = ctypes.CDLL(None, use_errno=True)
ino = libc.inotify_init1(os.O_NONBLOCK | os.O_CLOEXEC)
watched = 0
scope_file_watched = False
for p in levels.values():
    for path, mask in ((p + "/memory.events", IN_MODIFY), (p, IN_DELETE_SELF)):
        if libc.inotify_add_watch(ino, path.encode(), mask) >= 0:
            watched += 1
            if path == scope + "/memory.events":
                scope_file_watched = True

last = {}  # level -> last successful read of memory.events


def snap():
    """Read memory.events of both levels. Returns (a read worked, a successful read saw oom_kill > 0)."""
    seen_kill = False
    worked = False
    for name, p in levels.items():
        try:
            with open(p + "/memory.events") as f:
                d = {k: int(v) for k, v in (line.split() for line in f)}
        except OSError:
            continue
        last[name] = d
        worked = True
        seen_kill = seen_kill or d.get("oom_kill", 0) > 0
    return worked, seen_kill


def fmt(name):
    d = last.get(name)
    return "-" if d is None else "%d/%d" % (d.get("oom", 0), d.get("oom_kill", 0))


def finish(arm, watch, exit_read, gone_ms):
    hit = any(d.get("oom_kill", 0) > 0 for d in last.values())
    line = "arm=%s watched=%d watch=%s exit=%s hit=%d scope=%s ctr=%s gone_ms=%s" % (
        arm, watched, watch, exit_read, 1 if hit else 0, fmt("scope"), fmt("ctr"), gone_ms)
    with open(out + ".tmp", "w") as f:
        f.write(line + "\n")
    os.rename(out + ".tmp", out)


try:
    pfd = os.pidfd_open(pid)
except OSError as e:
    finish("pidfd_open_errno_%d" % e.errno, "NONE", "NA", "-")
    open(gate, "w").close()
    sys.exit(0)

poller = select.poll()
poller.register(ino, select.POLLIN)
poller.register(pfd, select.POLLIN)
arm = "ok" if scope_file_watched else "memory_events_not_watchable"
snap()  # the counters at arm time
open(gate, "w").close()  # released: the worker may start

watch_hit = False
t_exit = None
exit_read = "NA"
gone_ms = "-"
deadline = time.monotonic() + 90
while time.monotonic() < deadline:
    # Waiting for the container: no timeout games, 1 s is only a safety wake. After pid 1 is gone: 1 ms, to time the removal.
    for fd, _ in poller.poll(1 if t_exit is not None else 1000):
        if fd == ino:
            try:
                os.read(ino, 65536)
            except BlockingIOError:
                pass
            if snap()[1]:
                watch_hit = True
        elif fd == pfd and t_exit is None:
            t_exit = time.monotonic()
            worked, killed = snap()
            exit_read = "HIT" if killed else ("NONE" if worked else "GONE")
            poller.unregister(pfd)
    if t_exit is not None:
        if not os.path.isdir(scope):
            gone_ms = "%d" % round((time.monotonic() - t_exit) * 1000)
            break
        if time.monotonic() - t_exit > 10:
            gone_ms = "-1"
            break
finish(arm, "HIT" if watch_hit else "NONE", exit_read, gone_ms)
