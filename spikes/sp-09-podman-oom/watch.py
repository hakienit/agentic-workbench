# SP-09, candidate 1: the host-side observer of one container (throwaway).
# usage: watch.py <scope dir> <host pid of container pid 1> <gate file> <result file> <full container id>
# One poll() over an inotify descriptor (memory.events of the scope and of its "container" child, written by the
# kernel) and a pidfd of pid 1. It is armed first, then it creates the gate file that lets the worker start. On
# every wake it reads memory.events again.
#
# THE HIT RULE (the draft product rule): in ONE read of the memory.events of the SCOPE, `oom` > 0 AND `oom_kill` > 0, and the
# last component of the scope path is exactly `libpod-<full container id>.scope`. The `container` child is read and
# printed for information only; it never makes a hit. A path of another shape, or a file that cannot be read, is no
# evidence: no hit (a miss in a valid repeat, never an invalid repeat). The first good read is kept; a later read
# error does not erase it.
import os
import select
import sys
import time

IN_MODIFY, IN_DELETE_SELF = 0x2, 0x400


def hit_of(d):
    """The rule for one read: both counters above 0 in the same read."""
    return d is not None and d.get("oom", 0) > 0 and d.get("oom_kill", 0) > 0


def read_events(path):
    try:
        with open(path + "/memory.events") as f:
            return {k: int(v) for k, v in (line.split() for line in f)}
    except (OSError, ValueError):
        return None


class Tracker:
    """What the reads say. Only a read of the scope, and only with the right path shape, can make a hit."""

    def __init__(self, shape_ok):
        self.shape_ok = shape_ok
        self.last = {}  # level -> last successful read (for printing)
        self.first = None  # where the first hit came from: arm, watch or exit

    def note(self, level, d, src):
        """One read. Returns True when this read is a hit."""
        if d is None:
            return False  # an error changes nothing that was kept
        self.last[level] = d
        if level == "scope" and self.shape_ok and hit_of(d):
            if self.first is None:
                self.first = src
            return True
        return False

    @property
    def hit(self):
        return self.first is not None

    def fmt(self, level):
        d = self.last.get(level)
        return "-" if d is None else "%d/%d" % (d.get("oom", 0), d.get("oom_kill", 0))


def scope_shape_ok(scope, cid):
    return bool(cid) and os.path.basename(scope.rstrip("/")) == "libpod-%s.scope" % cid


def main():
    import ctypes

    scope, pid, gate, out, cid = sys.argv[1], int(sys.argv[2]), sys.argv[3], sys.argv[4], sys.argv[5]
    levels = {"scope": scope, "ctr": scope + "/container"}
    shape_ok = scope_shape_ok(scope, cid)
    tr = Tracker(shape_ok)

    libc = ctypes.CDLL(None, use_errno=True)
    ino = libc.inotify_init1(os.O_NONBLOCK | os.O_CLOEXEC)
    scope_file_watched = False
    for p in levels.values():
        for path, mask in ((p + "/memory.events", IN_MODIFY), (p, IN_DELETE_SELF)):
            if libc.inotify_add_watch(ino, path.encode(), mask) >= 0 and path == scope + "/memory.events":
                scope_file_watched = True

    def snap(src):
        """Read both levels. Returns (the scope could be read, the scope read is a hit)."""
        scope_read = read_events(levels["scope"])
        hit = tr.note("scope", scope_read, src)
        tr.note("ctr", read_events(levels["ctr"]), src)  # information only
        return scope_read is not None, hit

    def finish(arm, watch, exit_read, gone_ms):
        line = "arm=%s shape=%s watch=%s exit=%s hit=%d first=%s scope=%s ctr=%s gone_ms=%s" % (
            arm, "ok" if shape_ok else "bad", watch, exit_read, 1 if tr.hit else 0, tr.first or "-",
            tr.fmt("scope"), tr.fmt("ctr"), gone_ms)
        with open(out + ".tmp", "w") as f:
            f.write(line + "\n")
        os.rename(out + ".tmp", out)

    try:
        pfd = os.pidfd_open(pid)
    except OSError as e:
        finish("pidfd_open_errno_%d" % e.errno, "NONE", "NA", "-")
        open(gate, "w").close()
        return

    poller = select.poll()
    poller.register(ino, select.POLLIN)
    poller.register(pfd, select.POLLIN)
    # Not watching the scope's memory.events is information, not a void: no evidence is a miss.
    arm = "ok" if scope_file_watched else "scope_file_not_watched"
    snap("arm")  # the counters at arm time
    open(gate, "w").close()  # released: the worker may start

    watch_hit = False
    t_exit = None
    exit_read = "NA"
    gone_ms = "-"
    deadline = time.monotonic() + 90
    while time.monotonic() < deadline:
        # Waiting for the container: 1 s is only a safety wake. After pid 1 is gone: 1 ms, to time the removal.
        for fd, _ in poller.poll(1 if t_exit is not None else 1000):
            if fd == ino:
                try:
                    os.read(ino, 65536)
                except BlockingIOError:
                    pass
                if snap("watch")[1]:
                    watch_hit = True
            elif fd == pfd and t_exit is None:
                t_exit = time.monotonic()
                worked, hit = snap("exit")
                exit_read = "HIT" if hit else ("NONE" if worked else "GONE")
                poller.unregister(pfd)
        if t_exit is not None:
            if not os.path.isdir(scope):
                gone_ms = "%d" % round((time.monotonic() - t_exit) * 1000)
                break
            if time.monotonic() - t_exit > 10:
                gone_ms = "-1"
                break
    finish(arm, "HIT" if watch_hit else "NONE", exit_read, gone_ms)


if __name__ == "__main__":
    main()
