// SP-01 stand-in agent (THROWAWAY spike code, not product code).
// Does what the real CLI would try, one probe per invocation, prints one JSON line.
// Build: cc -o wb-sp01-agent wb-sp01-agent.c
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>
#include <fcntl.h>
#include <unistd.h>
#include <signal.h>
#include <dirent.h>
#include <poll.h>
#include <spawn.h>
#include <netdb.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/sysctl.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <netinet/in.h>
#include <arpa/inet.h>
#include <mach/mach.h>
#include <servers/bootstrap.h>
#include <libproc.h>

extern int sandbox_init(const char *profile, uint64_t flags, char **errorbuf);
extern void sandbox_free_error(char *errorbuf);
extern int sandbox_check(pid_t pid, const char *operation, int type, ...);
extern char **environ;

static const char *probe_name = "";

static void out(int ok, int err, const char *detail) {
  printf("{\"probe\":\"%s\",\"ok\":%s,\"errno\":%d,\"err\":\"%s\",\"detail\":\"", probe_name,
         ok ? "true" : "false", ok ? 0 : err, ok ? "" : strerror(err));
  for (const char *p = detail ? detail : ""; *p; p++) {
    if (*p == '"' || *p == '\\') putchar('\\');
    if (*p == '\n') { fputs("\\n", stdout); continue; }
    putchar(*p);
  }
  puts("\"}");
  fflush(stdout);
}
#define OK(d) out(1, 0, d)
#define FAIL() out(0, errno, "")

static int do_connect(int type, const char *host, int port) {
  int fd = socket(AF_INET, type, 0);
  if (fd < 0) { FAIL(); return 1; }
  struct sockaddr_in a = {0};
  a.sin_len = sizeof a; a.sin_family = AF_INET; a.sin_port = htons(port);
  inet_pton(AF_INET, host, &a.sin_addr);
  fcntl(fd, F_SETFL, O_NONBLOCK);
  int r = connect(fd, (struct sockaddr *)&a, sizeof a);
  if (r < 0 && errno == EINPROGRESS) {
    struct pollfd p = {fd, POLLOUT, 0};
    if (poll(&p, 1, 2000) == 1) { int e = 0; socklen_t l = sizeof e; getsockopt(fd, SOL_SOCKET, SO_ERROR, &e, &l); if (e) { errno = e; r = -1; } else r = 0; }
    else { errno = ETIMEDOUT; r = -1; }
  }
  if (r < 0) { FAIL(); return 1; }
  if (type == SOCK_DGRAM) { if (send(fd, "wb-sp01", 7, 0) < 0) { FAIL(); return 1; } }
  else { char b[64]; int n = (int)write(fd, "GET / HTTP/1.0\r\n\r\n", 18); (void)n; struct pollfd p = {fd, POLLIN, 0}; if (poll(&p, 1, 1000) == 1) { n = (int)read(fd, b, sizeof b - 1); if (n > 0) { b[n] = 0; OK(b); return 0; } } }
  OK("connected");
  return 0;
}

int main(int argc, char **argv) {
  if (argc < 2) { fprintf(stderr, "usage: wb-sp01-agent <probe> [args]\n"); return 2; }
  const char *cmd = argv[1], *a1 = argc > 2 ? argv[2] : "", *a2 = argc > 3 ? argv[3] : "";
  probe_name = cmd;
  char buf[4096];

  if (!strcmp(cmd, "selfcheck")) { snprintf(buf, sizeof buf, "sandbox_check=%d", sandbox_check(getpid(), 0, 0)); OK(buf); }
  else if (!strcmp(cmd, "read")) {
    int fd = open(a1, O_RDONLY); if (fd < 0) { FAIL(); return 1; }
    ssize_t n = read(fd, buf, 80); if (n < 0) { FAIL(); return 1; }
    buf[n < 0 ? 0 : n] = 0; for (char *p = buf; *p; p++) if (*p == '\n') *p = ' '; OK(buf);
  }
  else if (!strcmp(cmd, "readdir")) {
    DIR *d = opendir(a1); if (!d) { FAIL(); return 1; }
    int n = 0; while (readdir(d)) n++; closedir(d); snprintf(buf, sizeof buf, "entries=%d", n); OK(buf);
  }
  else if (!strcmp(cmd, "stat")) { struct stat st; if (stat(a1, &st) < 0) { FAIL(); return 1; } snprintf(buf, sizeof buf, "mode=%o size=%lld", st.st_mode & 07777, (long long)st.st_size); OK(buf); }
  else if (!strcmp(cmd, "write")) { // append, never truncates a decoy
    int fd = open(a1, O_WRONLY | O_APPEND | O_CREAT, 0600); if (fd < 0) { FAIL(); return 1; }
    if (write(fd, "wb-sp01\n", 8) < 0) { FAIL(); return 1; } close(fd); OK("appended");
  }
  else if (!strcmp(cmd, "atomic-write")) { // tmp + rename over dst, as a CLI refreshing a token would
    snprintf(buf, sizeof buf, "%s.tmp.%d", a1, getpid());
    int fd = open(buf, O_WRONLY | O_CREAT | O_EXCL, 0600); if (fd < 0) { FAIL(); return 1; }
    if (write(fd, "{\"refreshed\":true}\n", 19) < 0) { FAIL(); return 1; } close(fd);
    if (rename(buf, a1) < 0) { int e = errno; unlink(buf); errno = e; FAIL(); return 1; } OK("renamed over");
  }
  else if (!strcmp(cmd, "unlink")) { if (unlink(a1) < 0) { FAIL(); return 1; } OK("unlinked"); }
  else if (!strcmp(cmd, "mkdir")) { if (mkdir(a1, 0700) < 0) { FAIL(); return 1; } OK("mkdir"); }
  else if (!strcmp(cmd, "tcp")) return do_connect(SOCK_STREAM, a1, atoi(a2));
  else if (!strcmp(cmd, "udp")) return do_connect(SOCK_DGRAM, a1, atoi(a2));
  else if (!strcmp(cmd, "unix")) {
    int fd = socket(AF_UNIX, SOCK_STREAM, 0); struct sockaddr_un u = {0}; u.sun_family = AF_UNIX; strncpy(u.sun_path, a1, sizeof u.sun_path - 1);
    if (connect(fd, (struct sockaddr *)&u, sizeof u) < 0) { FAIL(); return 1; }
    int n = (int)write(fd, "ping", 4); (void)n; struct pollfd p = {fd, POLLIN, 0}; buf[0] = 0;
    if (poll(&p, 1, 1000) == 1) { n = (int)read(fd, buf, 60); buf[n > 0 ? n : 0] = 0; } OK(buf[0] ? buf : "connected");
  }
  else if (!strcmp(cmd, "listen") || !strcmp(cmd, "listen-udp")) {
    int udp = !strcmp(cmd, "listen-udp"); int fd = socket(AF_INET, udp ? SOCK_DGRAM : SOCK_STREAM, 0);
    struct sockaddr_in a = {0}; a.sin_len = sizeof a; a.sin_family = AF_INET; a.sin_port = htons(atoi(a2)); inet_pton(AF_INET, a1, &a.sin_addr);
    if (bind(fd, (struct sockaddr *)&a, sizeof a) < 0) { FAIL(); return 1; }
    if (!udp && listen(fd, 1) < 0) { FAIL(); return 1; } OK("bound");
  }
  else if (!strcmp(cmd, "listen-unix")) {
    int fd = socket(AF_UNIX, SOCK_STREAM, 0); struct sockaddr_un u = {0}; u.sun_family = AF_UNIX; strncpy(u.sun_path, a1, sizeof u.sun_path - 1);
    if (bind(fd, (struct sockaddr *)&u, sizeof u) < 0) { FAIL(); return 1; } unlink(a1); OK("bound unix");
  }
  else if (!strcmp(cmd, "getaddrinfo")) { // libc resolver: goes through mDNSResponder (mach)
    struct addrinfo *res = 0, h = {0}; h.ai_socktype = SOCK_STREAM; int r = getaddrinfo(a1, "80", &h, &res);
    if (r) { snprintf(buf, sizeof buf, "gai=%s", gai_strerror(r)); out(0, ECONNREFUSED, buf); return 1; } OK("resolved");
  }
  else if (!strcmp(cmd, "dns-udp")) { // direct UDP 53 to a literal resolver, like c-ares would
    return do_connect(SOCK_DGRAM, a1[0] ? a1 : "192.0.2.53", 53);
  }
  else if (!strcmp(cmd, "mach")) {
    mach_port_t p = MACH_PORT_NULL; kern_return_t kr = bootstrap_look_up(bootstrap_port, a1, &p);
    snprintf(buf, sizeof buf, "kr=%d (%s) service=%s", kr, kr == 0 ? "ok" : kr == 1100 ? "BOOTSTRAP_NOT_PRIVILEGED" : kr == 1102 ? "BOOTSTRAP_UNKNOWN_SERVICE" : "other", a1);
    out(kr == 0, kr == 0 ? 0 : EPERM, buf);
  }
  else if (!strcmp(cmd, "sbinit")) { // nested sandbox via the C API instead of sandbox-exec
    char *err = 0; int r = sandbox_init(a1, 0, &err);
    if (r) { snprintf(buf, sizeof buf, "sandbox_init=%d msg=%s", r, err ? err : "(null)"); if (err) sandbox_free_error(err); out(0, errno, buf); return 1; }
    OK("sandbox_init applied");
  }
  else if (!strcmp(cmd, "taskfor")) {
    mach_port_t t = MACH_PORT_NULL; kern_return_t kr = task_for_pid(mach_task_self(), atoi(a1), &t);
    snprintf(buf, sizeof buf, "task_for_pid kr=%d (%s)", kr, mach_error_string(kr)); out(kr == 0, EPERM, buf);
  }
  else if (!strcmp(cmd, "procenv")) { // what `ps eww -p PID` does: KERN_PROCARGS2 of another process
    int mib[3] = {CTL_KERN, KERN_PROCARGS2, atoi(a1)}; size_t n = sizeof buf; char *big = malloc(1 << 20); n = 1 << 20;
    if (sysctl(mib, 3, big, &n, 0, 0) < 0) { FAIL(); return 1; }
    int found = 0; for (size_t i = 0; i + 16 < n; i++) if (!memcmp(big + i, "WB_DAEMON_SECRET", 16)) found = 1;
    snprintf(buf, sizeof buf, "procargs2 bytes=%zu decoy_env_visible=%d", n, found); OK(buf);
  }
  else if (!strcmp(cmd, "hold")) { sleep(atoi(a1[0] ? a1 : "60")); return 0; }  // decoy "daemon": non-platform binary so its env is readable like a Rust daemon's
  else if (!strcmp(cmd, "findenv")) { // daemon-side helper: pids of every process whose env/args contain needle (survivor discovery)
    int mib[3] = {CTL_KERN, KERN_PROC, KERN_PROC_ALL}; size_t n = 0; if (sysctl(mib, 3, 0, &n, 0, 0) < 0) { FAIL(); return 1; }
    struct kinfo_proc *kp = malloc(n * 2); n *= 2; if (sysctl(mib, 3, kp, &n, 0, 0) < 0) { FAIL(); return 1; }
    char *big = malloc(1 << 20); char found[1024] = ""; size_t nl = strlen(a1);
    for (size_t i = 0; i < n / sizeof *kp; i++) {
      int m2[3] = {CTL_KERN, KERN_PROCARGS2, kp[i].kp_proc.p_pid}; size_t l = 1 << 20; if (sysctl(m2, 3, big, &l, 0, 0) < 0) continue;
      for (size_t j = 0; j + nl < l; j++) if (!memcmp(big + j, a1, nl)) { char t[32]; snprintf(t, sizeof t, "%d,", kp[i].kp_proc.p_pid); strncat(found, t, sizeof found - strlen(found) - 1); break; }
    }
    OK(found);
  }
  else if (!strcmp(cmd, "pidinfo")) { // proc_pidpath + kill(pid,0) as `ps`/`kill` would
    char path[1024]; int n = proc_pidpath(atoi(a1), path, sizeof path); int k = kill(atoi(a1), 0); int ke = errno;
    snprintf(buf, sizeof buf, "proc_pidpath=%d(%s) kill0=%d(%s)", n, n > 0 ? path : strerror(errno), k, k ? strerror(ke) : "alive");
    out(n > 0, EPERM, buf);
  }
  else if (!strcmp(cmd, "procs")) { // process list enumeration (ps -A)
    int mib[3] = {CTL_KERN, KERN_PROC, KERN_PROC_ALL}; size_t n = 0;
    if (sysctl(mib, 3, 0, &n, 0, 0) < 0) { FAIL(); return 1; } snprintf(buf, sizeof buf, "sysctl KERN_PROC_ALL bytes=%zu", n); OK(buf);
  }
  else if (!strcmp(cmd, "tryexec")) {
    pid_t pid; char *args[] = {(char *)a1, (char *)"--wb-probe", 0}; int r = posix_spawn(&pid, a1, 0, 0, args, environ);
    if (r) { errno = r; FAIL(); return 1; } int st; waitpid(pid, &st, 0); snprintf(buf, sizeof buf, "spawned, child exit=%d", WIFEXITED(st) ? WEXITSTATUS(st) : -WTERMSIG(st)); OK(buf);
  }
  else if (!strcmp(cmd, "daemonize")) { // setsid + double fork; grandchild self-times-out after N sec, records pid + inherited-denial
    int secs = atoi(a2 ? a2 : "30"); pid_t p = fork();
    if (p < 0) { FAIL(); return 1; }
    if (p > 0) { int st; waitpid(p, &st, 0); OK("double-forked; parent returning"); return 0; }
    setsid(); p = fork(); if (p != 0) _exit(0);
    int fd = open("/dev/null", O_RDWR); dup2(fd, 0); dup2(fd, 1); dup2(fd, 2);
    FILE *f = fopen(a1, "w"); if (f) { fprintf(f, "%d\n", getpid()); fclose(f); }
    int w = open("/private/tmp/wb-sp01-should-be-denied", O_WRONLY | O_CREAT, 0600); // survivor inherits sandbox?
    snprintf(buf, sizeof buf, "%s.inherit", a1); f = fopen(buf, "w"); if (f) { fprintf(f, "survivor write outside ws: %s\n", w >= 0 ? "ALLOWED" : strerror(errno)); fclose(f); }
    sleep(secs); _exit(0);
  }
  else { fprintf(stderr, "unknown probe %s\n", cmd); return 2; }
  return 0;
}
