/* SP-09, tight-gap stand-in (throwaway). It is pid 1 of the container (exec'd by sp09-worker, so the kernel log names it
 * "sp09-tight"). Built static on the runner, so it runs in any image.
 *
 *   sp09-tight <cap KiB> <step KiB> <agent MiB> <seconds>
 *
 * The agent (a child, named "sp09-agent") maps SHARED anonymous memory and touches it as fast as it can, until the kernel
 * kills it at the limit. Shared anonymous memory is not freed by the OOM reaper; it is freed when the process exits, some
 * milliseconds later. The worker (pid 1) stays small: it keeps asking the kernel for NEW pages (map a chunk, touch it, unmap
 * the oldest) and never holds more than <cap KiB>. When the kernel kills the agent, the cgroup is still full, the reaper is
 * done with the agent, and the worker's next page asks the kernel to kill again. The only task left to kill is the worker.
 * If the worker is not killed within <seconds>, it prints to stderr and exits 3 (never 0).
 */
#define _GNU_SOURCE
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>
#ifdef __linux__
#include <sys/prctl.h>
#endif

static void agent(size_t mib) {
#ifdef __linux__
  prctl(PR_SET_NAME, "sp09-agent", 0, 0, 0);
#endif
  size_t len = mib << 20;
  char *p = mmap(NULL, len, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
  if (p == MAP_FAILED) {
    perror("sp09-agent: mmap");
    _exit(4);
  }
  for (size_t off = 0; off < len; off += 4096) p[off] = 1;
  fprintf(stderr, "sp09-agent: touched %zu MiB without being killed\n", mib);
  for (;;) pause();
}

int main(int argc, char **argv) {
  if (argc != 5) {
    fprintf(stderr, "usage: sp09-tight <cap KiB> <step KiB> <agent MiB> <seconds>\n");
    return 2;
  }
  size_t cap = strtoul(argv[1], NULL, 10) << 10, step = strtoul(argv[2], NULL, 10) << 10;
  size_t agent_mib = strtoul(argv[3], NULL, 10);
  long secs = strtol(argv[4], NULL, 10);
  if (step < 4096 || cap < step || agent_mib == 0 || secs <= 0) {
    fprintf(stderr, "sp09-tight: bad arguments\n");
    return 2;
  }
  pid_t a = fork();
  if (a < 0) {
    perror("sp09-tight: fork");
    return 4;
  }
  if (a == 0) {
    agent(agent_mib);
    _exit(0);
  }
  size_t n = cap / step;
  char **ring = calloc(n, sizeof *ring);
  if (!ring) return 4;
  struct timespec t0, now;
  clock_gettime(CLOCK_MONOTONIC, &t0);
  size_t i = 0;
  for (;;) {
    if (ring[i]) munmap(ring[i], step);
    ring[i] = mmap(NULL, step, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (ring[i] == MAP_FAILED) {
      perror("sp09-tight: mmap");
      return 4;
    }
    for (size_t off = 0; off < step; off += 4096) ring[i][off] = 1;
    i = (i + 1) % n;
    clock_gettime(CLOCK_MONOTONIC, &now);
    if (now.tv_sec - t0.tv_sec >= secs) break;
  }
  fprintf(stderr, "sp09-tight: not killed after %ld s\n", secs);
  return 3;
}
