#!/usr/bin/env bash
# SP-09: how can the daemon learn that the kernel OOM-killed a container on podman, when the worker (pid 1) dies too?
# Throwaway. Read README.md first. NEVER MERGE THIS SPIKE (OR ITS WORKFLOW) TO main.
#
#   run.sh smoke | c1-idle | c1-load | c2-load | docker | controls   one phase, on the hosted runner only
#   run.sh verdict                                                  the final rule, from TALLY_* variables
#   run.sh selftest                                                 offline check of the parsing and the verdict (any machine)
#
# A phase changes the machine (sudo: lingering, a delegation drop-in, restart of the user manager, dmesg). It refuses to
# run anywhere but the hosted GitHub runner. It removes only what it named sp09* and prints OOM lines of the kernel log
# only in the smoke phase. No secret is read or printed.
# shellcheck disable=SC2086,SC2015  # $DOCKER is "docker" or "sudo docker"; $BG_PIDS is a list; A && B || C is meant
set -u

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
IMAGE=docker.io/library/debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0

# What the verdict needs (fixed: a smaller run, set by SP09_REPEATS, can only be VOID).
NEED_C=300
NEED_CTL=50
# Repeats of a phase (SP09_REPEATS overrides all: a quick trial). A phase stops at that many VALID repeats or at 1.5 times as many attempts.

say() { printf '%s\n' "$*"; }
# kv <line> <key>: the value of key=value in a line of space-separated pairs (the first one; nothing if absent). No external program:
# the verdict calls it thousands of times.
kv() {
  local l=" ${1//$'\n'/ } " v
  case "$l" in
    *" $2="*)
      v=${l#*" $2="}
      printf '%s\n' "${v%% *}"
      ;;
  esac
}
num() { case "${1:-}" in '' | *[!0-9]*) echo 0 ;; *) echo "$1" ;; esac; }
REP=$(num "${SP09_REPEATS:-}")
[ "$REP" != 0 ] || REP=

# ---------------------------------------------------------------- the kernel log (functions of text, tested by selftest)
# OOM holds the OOM lines of the kernel log and nothing else.
OOM=
read_oom() { OOM=$(sudo dmesg 2>/dev/null | grep -E 'Killed process|oom-kill:' || true); }
# killed_pid1 <host pid>: the kernel killed this pid for the memory of a cgroup (this line is never rate-limited)
killed_pid1() { printf '%s\n' "$OOM" | grep -qE "Memory cgroup out of memory: Killed process $1 \("; }
# oom_lines_of <container id>: how many "oom-kill:" header lines name this container
oom_lines_of() { printf '%s\n' "$OOM" | grep 'oom-kill:' | grep -cF "$1"; }
# victims <container id> <host pid of pid 1>: names of the tasks killed in this container's scope, pid 1 marked [1]
victims() {
  local out
  out=$(printf '%s\n' "$OOM" | grep 'oom-kill:' | grep -F "$1" | sed -n 's/.*,task=\([^,]*\),pid=\([0-9]*\),.*/\1 \2/p' |
    while read -r nm pd; do if [ "$pd" = "$2" ]; then printf '%s[1],' "$nm"; else printf '%s,' "$nm"; fi; done)
  if [ -n "$out" ]; then printf '%s' "${out%,}"; else printf '?'; fi
}
# gap_us_in <host pid of pid 1> <container id>: MICROSECONDS from the previous kill IN THIS CONTAINER (a pid named in an
# "oom-kill:" header line with this id) to the kill of pid 1, on the kernel's own clock ([seconds.microseconds]). Never rounded to ms.
# "-": not measurable (no such kill before).
gap_us_in() {
  local set
  set=$(printf '%s\n' "$OOM" | grep 'oom-kill:' | grep -F "$2" | sed -n 's/.*,pid=\([0-9]*\),.*/\1/p' | tr '\n' ' ')
  printf '%s\n' "$OOM" | sed -n 's/^\[ *\([0-9]*\.[0-9]*\)\].*Killed process \([0-9]*\) (.*/\1 \2/p' |
    awk -v p="$1" -v set=" $set " '$2 == p { if (prev != "") printf "%d", (($1 - prev) * 1000000) + 0.5; else printf "-"; found = 1 } $2 != p && index(set, " " $2 " ") { prev = $1 } END { if (!found) printf "-" }'
}
# agent_rss <container id>: shmem-rss in kB of the sp09-agent kill (the memory the agent held that the OOM reaper cannot free)
agent_rss() { printf '%s\n' "$OOM" | sed -n 's/.*Killed process [0-9]* (sp09-agent).*shmem-rss:\([0-9]*\)kB.*/\1/p' | head -n 1; }
# p1_rss <host pid>: anon-rss in kB of that pid when the kernel killed it (to see the sizes the kernel compared)
p1_rss() { printf '%s\n' "$OOM" | sed -n "s/.*Killed process $1 (.*anon-rss:\([0-9]*\)kB.*/\1/p" | head -n 1; }

# ---------------------------------------------------------------- the verdict (text in, text out)
# tally line: key=value pairs.
# bk <tally> <bucket 1..4> <m1|m2>: "hits/misses" of a gap bucket (valid repeats minus misses, misses)
bk() {
  local v m
  v=$(num "$(kv "$1" "gb${2}_v")")
  m=$(num "$(kv "$1" "gb${2}_$3")")
  printf '%s/%s' "$((v - m))" "$m"
}
is_gap() { case "${1:-}" in '' | none) return 1 ;; *) return 0 ;; esac; } # <missing= value>: true when a shard is missing
# verdict_core <label> <valid repeats needed per phase> <candidate 1 idle> <candidate 1 load> <candidate 2 load> <controls> [<docker>]
verdict_core() {
  local lab=$1 need=$2 T_I=$3 T_L=$4 T_2=$5 T_CT=$6 T_D=${7:-} floor=${8:-0}
  local iv lv i_miss l_miss c2v c2m c2u c1_miss f1=0 f2=0 ctl_ok=1 k n dv dm dok shard_gap=0 mi mlo m2 lo1v lo1m lo2v lo2m floor1=1 floor2=1 rng1 rng2
  iv=$(num "$(kv "$T_I" valid)")
  lv=$(num "$(kv "$T_L" valid)")
  i_miss=$(num "$(kv "$T_I" miss1)")
  l_miss=$(num "$(kv "$T_L" miss1)")
  c2v=$(num "$(kv "$T_2" valid)")
  c2m=$(num "$(kv "$T_2" miss2)")
  c2u=$(num "$(kv "$T_2" unstable)")
  # repeats under 2.5 ms (buckets 1 and 2) under load, and their misses
  lo1v=$(($(num "$(kv "$T_L" gb1_v)") + $(num "$(kv "$T_L" gb2_v)")))
  lo1m=$(($(num "$(kv "$T_L" gb1_m1)") + $(num "$(kv "$T_L" gb2_m1)")))
  lo2v=$(($(num "$(kv "$T_2" gb1_v)") + $(num "$(kv "$T_2" gb2_v)")))
  lo2m=$(($(num "$(kv "$T_2" gb1_m2)") + $(num "$(kv "$T_2" gb2_m2)")))
  if [ "$floor" -gt 0 ]; then
    { [ "$lo1v" -ge "$floor" ] && [ "$lo1m" = 0 ]; } || floor1=0
    { [ "$lo2v" -ge "$floor" ] && [ "$lo2m" = 0 ]; } || floor2=0
  fi
  rng1="$(kv "$T_L" gap_min_us) to $(kv "$T_L" gap_max_us) microseconds"
  rng2="$(kv "$T_2" gap_min_us) to $(kv "$T_2" gap_max_us) microseconds"
  # A shard tally that is missing or empty makes its phase VOID (sum_shards puts the shard numbers in "missing=", "none" if all are there).
  mi=$(kv "$T_I" missing); mlo=$(kv "$T_L" missing); m2=$(kv "$T_2" missing)
  for k in "$mi" "$mlo" "$m2"; do if is_gap "$k"; then shard_gap=1; fi; done
  if [ "$shard_gap" = 1 ]; then
    say "SUMMARY MISSING shard tallies (never counted as zero misses): idle=${mi:-none} load=${mlo:-none} candidate-2-load=${m2:-none}"
  fi
  c1_miss=$((i_miss + l_miss))
  for k in ctl1 ctl2 ctl3; do
    n=$(num "$(kv "$T_CT" "${k}_valid")")
    [ "$n" -ge "$NEED_CTL" ] || ctl_ok=0
    f1=$((f1 + $(num "$(kv "$T_CT" "${k}_f1")")))
    f2=$((f2 + $(num "$(kv "$T_CT" "${k}_f2")")))
  done
  dv=$(num "$(kv "$T_D" valid)")
  dm=$(num "$(kv "$T_D" miss)")
  say "SUMMARY candidate 1: valid idle=$iv load=$lv (need $need each), misses=$c1_miss, false hits in controls=$f1, void idle=$(num "$(kv "$T_I" void)") load=$(num "$(kv "$T_L" void)")"
  say "SUMMARY candidate 1 reads: exit-read misses idle=$(num "$(kv "$T_I" exit_miss)") load=$(num "$(kv "$T_L" exit_miss)"); min gap (microseconds) between the two kills idle=$(kv "$T_I" gap_min_us) load=$(kv "$T_L" gap_min_us); max idle=$(kv "$T_I" gap_max_us) load=$(kv "$T_L" gap_max_us); min gone_ms idle=$(kv "$T_I" gone_min) load=$(kv "$T_L" gone_min)"
  say "SUMMARY note: a pass that rests on the watch read holds only for gaps at or above that minimum; the exit read does not depend on the gap"
  case "$T_I$T_L$T_2" in
    *gap_lt10=*)
      local p
      for p in "idle:$T_I" "load:$T_L" "candidate-2-load:$T_2"; do
        say "SUMMARY gaps, all repeats where pid 1 was killed, ${p%%:*}: under 10 ms=$(num "$(kv "${p#*:}" gap_lt10)"), 10 to 99 ms=$(num "$(kv "${p#*:}" gap_lt100)"), 100 ms or more=$(num "$(kv "${p#*:}" gap_ge100)"), not measurable=$(num "$(kv "${p#*:}" gap_none)")"
      done
      ;;
  esac
  case "$T_I$T_L$T_2" in
    *gb1_v=*)
      local ph fld
      for ph in "idle:$T_I:m1" "load:$T_L:m1" "candidate-2-load:$T_2:m2"; do
        fld=${ph##*:}
        ph=${ph%:*}
        say "SUMMARY gap buckets, valid repeats ${ph%%:*} (hits/misses of its candidate): under 1.5 ms=$(bk "${ph#*:}" 1 "$fld"), 1.5 to under 2.5 ms=$(bk "${ph#*:}" 2 "$fld"), 2.5 to under 5 ms=$(bk "${ph#*:}" 3 "$fld"), 5 to under 10 ms=$(bk "${ph#*:}" 4 "$fld")"
      done
      ;;
  esac
  if [ "$floor" -gt 0 ]; then
    say "SUMMARY floor under load (at least $floor valid repeats under 2.5 ms, 0 misses): candidate 1 has $lo1v with $lo1m misses ($([ "$floor1" = 1 ] && echo reached || echo NOT-REACHED)); candidate 2 has $lo2v with $lo2m misses ($([ "$floor2" = 1 ] && echo reached || echo NOT-REACHED))"
  fi
  say "SUMMARY candidate 2 stability: unstable repeats (the parent counter at 10 s differs from 0 s)=$c2u"
  say "SUMMARY candidate 2: valid load=$c2v (need $need), misses=$c2m, false hits in controls=$f2, void=$(num "$(kv "$T_2" void)")"
  say "SUMMARY controls: valid per control must be at least $NEED_CTL: $([ "$ctl_ok" = 1 ] && echo enough || echo NOT-ENOUGH)"
  if [ "$dv" -gt 0 ]; then
    dok=$([ "$dm" = 0 ] && echo "OOMKilled was true in every valid repeat" || echo "OOMKilled was NOT true in $dm repeats")
  else
    dok="no valid repeat"
  fi
  [ -z "$T_D" ] || say "SUMMARY docker (confirmation only): valid=$dv, misses=$dm: $dok"
  local c1 c2
  if [ "$iv" -lt "$need" ] || [ "$lv" -lt "$need" ] || [ "$ctl_ok" = 0 ] || is_gap "$mi" || is_gap "$mlo"; then
    c1=VOID
  elif [ "$c1_miss" = 0 ] && [ "$f1" = 0 ]; then
    c1=PASS
  else
    c1=FAIL
  fi
  if [ "$c2v" -lt "$need" ] || [ "$ctl_ok" = 0 ] || is_gap "$m2"; then
    c2=VOID
  elif [ "$c2m" = 0 ] && [ "$f2" = 0 ] && [ "$c2u" = 0 ]; then
    c2=PASS
  else
    c2=FAIL
  fi
  say "SUMMARY candidate 1 = $c1, candidate 2 = $c2"
  if [ "$c1" = PASS ] && [ "$floor1" = 0 ]; then
    say "VERDICT$lab candidate 1 passes only for gaps of $rng1; the production gap is not covered under load ($lo1v valid repeats under 2.5 ms, $floor needed)"
  elif [ "$c1" = PASS ]; then
    say "VERDICT$lab candidate 1 passes (0 misses in $((iv + lv)) valid repeats, 0 false hits)"
  elif [ "$c1" = VOID ]; then
    say "VERDICT$lab VOID (too few valid repeats for candidate 1 or its controls; never a pass)"
  elif [ "$c2" = PASS ] && [ "$floor2" = 0 ]; then
    say "VERDICT$lab candidate 1 fails; candidate 2 passes only for gaps of $rng2; the production gap is not covered under load ($lo2v valid repeats under 2.5 ms, $floor needed)"
  elif [ "$c2" = PASS ]; then
    say "VERDICT$lab candidate 1 fails; candidate 2 passes (0 misses in $c2v valid repeats, 0 false hits)"
  elif [ "$c2" = VOID ]; then
    say "VERDICT$lab VOID (candidate 1 fails; candidate 2 has too few valid repeats; never a pass)"
  else
    say "VERDICT$lab both candidates fail: no code, wording to the PM"
  fi
}
verdict_text() { verdict_core '' "$NEED_C" "${TALLY_C1_IDLE:-}" "${TALLY_C1_LOAD:-}" "${TALLY_C2_LOAD:-}" "${TALLY_CONTROLS:-}" "${TALLY_DOCKER:-}"; }
# The tight-gap trial: only repeats whose two kills are under 10 ms apart are valid; at least 100 per phase.
NEED_T=100
# The floor under load (candidate 1 and candidate 2): at least this many valid repeats with a gap under 2.5 ms (buckets 1 and 2), 0 misses.
# The red production run had a gap of about 1.2 ms.
NEED_LOW=20
# sum_shards <variable prefix> <number of shards>: adds up the tallies in <prefix>_1 .. <prefix>_<n>. A shard whose variable is unset or does
# not look like a tally (no "valid=") is MISSING: its number goes to "missing=" and the phase becomes VOID. Never counted as zero.
sum_shards() {
  local pre=$1 n=$2 i var t key tot miss='' v present=0 gmin=- smin=- gmax=-
  local line=
  for key in planned attempts valid void miss1 miss2 miss unstable exit_miss gap_lt10 gap_lt100 gap_ge100 gap_none gb1_v gb1_m1 gb1_m2 gb2_v gb2_m1 gb2_m2 gb3_v gb3_m1 gb3_m2 gb4_v gb4_m1 gb4_m2; do
    tot=0
    for ((i = 1; i <= n; i++)); do
      var=${pre}_$i
      t=${!var:-}
      case "$t" in *valid=*) tot=$((tot + $(num "$(kv "$t" "$key")"))) ;; esac
    done
    line="$line $key=$tot"
  done
  for ((i = 1; i <= n; i++)); do
    var=${pre}_$i
    t=${!var:-}
    case "$t" in
      *valid=*)
        present=$((present + 1))
        for key in gap_min_us gap_max_us gone_min; do
          v=$(kv "$t" "$key")
          case "$v" in '' | - | *[!0-9]*) ;; *)
            if [ "$key" = gap_min_us ]; then
              { [ "$gmin" = - ] || [ "$v" -lt "$gmin" ]; } && gmin=$v
            elif [ "$key" = gap_max_us ]; then
              { [ "$gmax" = - ] || [ "$v" -gt "$gmax" ]; } && gmax=$v
            else
              { [ "$smin" = - ] || [ "$v" -lt "$smin" ]; } && smin=$v
            fi ;;
          esac
        done
        ;;
      *) miss="$miss${miss:+,}$i" ;;
    esac
  done
  say "shards=$n present=$present missing=${miss:-none}$line gap_min_us=$gmin gap_max_us=$gmax gone_min=$smin"
}
verdict_tight_text() {
  verdict_core ' (tight gap)' "$NEED_T" "$(sum_shards TALLY_T1_IDLE 2)" "$(sum_shards TALLY_T1_LOAD 8)" "$(sum_shards TALLY_T2_LOAD 8)" "${TALLY_TCONTROLS:-}" "" "$NEED_LOW"
}

# ---------------------------------------------------------------- offline self-check
expect() { # <name> <text> <needle>
  case "$2" in *"$3"*) ;; *) say "SELFTEST FAIL $1: wanted '$3' in: $2"; selftest_fails=$((selftest_fails + 1)) ;; esac
}
selftest() {
  # shellcheck disable=SC2034  # TALLY_* are read by verdict_text through the plain names
  selftest_fails=0
  local ok="valid=300 miss1=0 miss2=0 void=3" bad="valid=300 miss1=2 miss2=1 void=0" ctl
  ctl="ctl1_valid=50 ctl1_f1=0 ctl1_f2=0 ctl2_valid=50 ctl2_f1=0 ctl2_f2=0 ctl3_valid=50 ctl3_f1=0 ctl3_f2=0"
  TALLY_C1_IDLE=$ok TALLY_C1_LOAD=$ok TALLY_C2_LOAD=$ok TALLY_DOCKER="valid=50 miss=0" TALLY_CONTROLS=$ctl
  expect c1pass "$(verdict_text)" "VERDICT candidate 1 passes"
  TALLY_C1_LOAD=$bad
  expect c2pass "$(verdict_text)" "candidate 1 fails; candidate 2 passes"
  TALLY_C2_LOAD=$bad
  expect both "$(verdict_text)" "no code, wording to the PM"
  TALLY_C2_LOAD=$ok TALLY_C1_LOAD="valid=299 miss1=0 void=1"
  expect void1 "$(verdict_text)" "VERDICT VOID"
  TALLY_C1_LOAD=$ok TALLY_CONTROLS="${ctl/ctl2_f1=0/ctl2_f1=1}"
  expect falsehit "$(verdict_text)" "candidate 2 passes"
  TALLY_CONTROLS="ctl1_valid=50"
  expect ctlvoid "$(verdict_text)" "VERDICT VOID"
  OOM='[   10.000100] oom-kill:constraint=CONSTRAINT_MEMCG,nodemask=(null),cpuset=libpod-abc123.scope,mems_allowed=0,oom_memcg=/u/libpod-abc123.scope,task_memcg=/u/libpod-abc123.scope/container,task=tail,pid=4001,uid=1001
[   10.000200] Memory cgroup out of memory: Killed process 4001 (tail) total-vm:3900000kB, anon-rss:400000kB, file-rss:0kB
[   10.300100] oom-kill:constraint=CONSTRAINT_MEMCG,cpuset=libpod-yyy999.scope,oom_memcg=/u/libpod-yyy999.scope,task_memcg=/u/libpod-yyy999.scope/container,task=x,pid=1234,uid=1001
[   10.300200] Memory cgroup out of memory: Killed process 1234 (x) total-vm:1kB, anon-rss:1kB, file-rss:0kB
[   10.350300] oom-kill:constraint=CONSTRAINT_MEMCG,nodemask=(null),cpuset=libpod-abc123.scope,mems_allowed=0,oom_memcg=/u/libpod-abc123.scope,task_memcg=/u/libpod-abc123.scope/container,task=sp09-worker,pid=3999,uid=1001
[   10.350400] Memory cgroup out of memory: Killed process 3999 (sp09-worker) total-vm:130000kB, anon-rss:101000kB, file-rss:0kB
[   11.000000] oom-kill:constraint=CONSTRAINT_MEMCG,cpuset=libpod-zzz.scope,oom_memcg=/u/libpod-zzz.scope,task_memcg=/u/libpod-zzz.scope/container,task=other,pid=5000,uid=1001'
  killed_pid1 3999 && expect kp1 yes yes || expect kp1 no yes
  killed_pid1 399 && expect kp1b no yes
  expect victims "$(victims abc123 3999)" "tail,sp09-worker[1]"
  expect victims2 "$(victims nothere 1)" "?"
  expect count "$(oom_lines_of abc123)" 2
  expect rss "$(p1_rss 3999)" 101000
  OOM="$OOM
[   12.000000] Memory cgroup out of memory: Killed process 777 (sp09-agent) total-vm:2048000kB, anon-rss:0kB, file-rss:0kB, shmem-rss:480000kB, UID:1001"
  expect agentrss "$(agent_rss)" 480000
  expect gap "$(gap_us_in 3999 abc123)" 350200
  expect gapfirst "$(gap_us_in 4001 abc123)" "-"
  expect gapother "$(gap_us_in 1234 yyy999)" "-"
  # the production pair of main run 52224548743 (agent at 448.869370, worker killed at 448.870544): 1174 microseconds, not rounded to 1 ms
  OOM="$OOM
[  448.869250] oom-kill:constraint=CONSTRAINT_MEMCG,cpuset=libpod-prod1.scope,oom_memcg=/u/libpod-prod1.scope,task_memcg=/u/libpod-prod1.scope/container,task=claude-code,pid=6001,uid=1001
[  448.869370] Memory cgroup out of memory: Killed process 6001 (claude-code) total-vm:1kB, anon-rss:522000kB, file-rss:0kB
[  448.870400] oom-kill:constraint=CONSTRAINT_MEMCG,cpuset=libpod-prod1.scope,oom_memcg=/u/libpod-prod1.scope,task_memcg=/u/libpod-prod1.scope/container,task=wb-worker,pid=6000,uid=1001
[  448.870544] Memory cgroup out of memory: Killed process 6000 (wb-worker) total-vm:1kB, anon-rss:720kB, file-rss:0kB"
  expect gapprod "$(gap_us_in 6000 prod1)" 1174
  # The tight-gap verdict over shards (idle 2, load 4, candidate 2 load 4), and its exit code.
  local sh_i="valid=60 void=240 miss1=0 miss2=0 unstable=0 exit_miss=1 gap_lt10=60 gap_lt100=10 gap_ge100=100 gap_none=0 gap_min_us=1900 gap_max_us=9500 gone_min=4 gb1_v=3 gb1_m1=0 gb2_v=10 gb2_m1=0 gb3_v=20 gb3_m1=0 gb4_v=27 gb4_m1=0"
  local sh_l="valid=15 void=285 miss1=0 miss2=0 unstable=0 exit_miss=4 gap_lt10=15 gap_lt100=5 gap_ge100=50 gap_none=0 gap_min_us=2100 gap_max_us=9800 gone_min=1 gb1_v=1 gb1_m1=0 gb2_v=2 gb2_m1=0 gb3_v=5 gb3_m1=0 gb4_v=7 gb4_m1=0"
  local sh_2="valid=15 void=285 miss1=0 miss2=0 unstable=0 gap_lt10=15 gap_min_us=1800 gap_max_us=9000 gb1_v=1 gb1_m2=0 gb2_v=2 gb2_m2=0 gb3_v=5 gb3_m2=0 gb4_v=7 gb4_m2=0"
  tight_env() { # <idle shard> <load shard> <candidate 2 shard>: every shard of a phase gets the same tally
    local i
    for i in 1 2; do export "TALLY_T1_IDLE_$i=$1"; done
    for i in 1 2 3 4 5 6 7 8; do export "TALLY_T1_LOAD_$i=$2" "TALLY_T2_LOAD_$i=$3"; done
    export TALLY_TCONTROLS="$ctl"
  }
  local vt
  exit_tight() { (bash "$here/run.sh" verdict-tight >/dev/null 2>&1; echo $?); }
  tight_env "$sh_i" "$sh_l" "$sh_2"
  vt=$(verdict_tight_text)
  expect tpass "$vt" "VERDICT (tight gap) candidate 1 passes (0 misses in 240 valid"
  expect tgaps "$vt" "under 10 ms=120, 10 to 99 ms=20, 100 ms or more=200"
  expect tsum "$vt" "valid idle=120 load=120"
  expect tmin "$vt" "min gap (microseconds) between the two kills idle=1900 load=2100; max idle=9500 load=9800"
  expect tbuckets "$vt" "valid repeats load (hits/misses of its candidate): under 1.5 ms=8/0, 1.5 to under 2.5 ms=16/0, 2.5 to under 5 ms=40/0, 5 to under 10 ms=56/0"
  expect tfloor "$vt" "candidate 1 has 24 with 0 misses (reached)"
  expect exit_pass "$(exit_tight)" 0
  # the floor under load NOT reached (8 valid repeats under 2.5 ms, 20 needed): the total rule passes, the verdict must not be a plain pass
  tight_env "$sh_i" "${sh_l/gb1_v=1/gb1_v=0}" "$sh_2"
  vt=$(verdict_tight_text)
  expect tnofloor "$vt" "VERDICT (tight gap) candidate 1 passes only for gaps of 2100 to 9800 microseconds; the production gap is not covered under load (16 valid repeats under 2.5 ms, 20 needed)"
  expect tnofloor2 "$vt" "NOT-REACHED"
  case "$vt" in *"VERDICT (tight gap) candidate 1 passes ("*) say "SELFTEST FAIL tnoplain: a plain pass was printed"; selftest_fails=$((selftest_fails + 1)) ;; esac
  expect exit_limited "$(exit_tight)" 0
  # the floor reached exactly (20): plain pass
  tight_env "$sh_i" "${sh_l/gb1_v=1/gb1_v=0}" "$sh_2"
  export TALLY_T1_LOAD_1="${sh_l/gb1_v=1/gb1_v=5}" TALLY_T1_LOAD_2="${sh_l/gb2_v=2/gb2_v=3}"
  vt=$(verdict_tight_text)
  expect tfloor20 "$vt" "VERDICT (tight gap) candidate 1 passes (0 misses"
  # a miss among the low gaps is a miss: candidate 1 fails
  tight_env "$sh_i" "${sh_l/gb2_m1=0/gb2_m1=1}" "$sh_2"
  export TALLY_T1_LOAD_1="${sh_l/miss1=0/miss1=1}"
  vt=$(verdict_tight_text)
  expect tlowmiss "$vt" "candidate 1 fails; candidate 2 passes"
  # candidate 2: floor not reached, so no plain pass either
  tight_env "$sh_i" "$sh_l" "${sh_2/gb2_v=2/gb2_v=0}"
  export TALLY_T1_LOAD_1="${sh_l/miss1=0/miss1=1}"
  vt=$(verdict_tight_text)
  expect tc2floor "$vt" "candidate 1 fails; candidate 2 passes only for gaps of 1800 to 9000 microseconds; the production gap is not covered under load"
  expect exit_c2limited "$(exit_tight)" 0
  # a miss in one load shard: candidate 1 fails, candidate 2 passes; still a result (exit 0)
  tight_env "$sh_i" "$sh_l" "$sh_2"
  export TALLY_T1_LOAD_3="${sh_l/miss1=0/miss1=1}"
  vt=$(verdict_tight_text)
  expect tc2 "$vt" "(tight gap) candidate 1 fails; candidate 2 passes"
  expect exit_fail_c2 "$(exit_tight)" 0
  # both fail: a finding, exit 0
  export TALLY_T2_LOAD_2="${sh_2/miss2=0/miss2=1}"
  vt=$(verdict_tight_text)
  expect tboth "$vt" "(tight gap) both candidates fail"
  expect exit_fail "$(exit_tight)" 0
  # candidate 2 with an unstable repeat does not pass (the parent counter at 10 s differs from 0 s)
  tight_env "$sh_i" "$sh_l" "$sh_2"
  export TALLY_T1_LOAD_1="${sh_l/miss1=0/miss1=1}" TALLY_T2_LOAD_4="${sh_2/unstable=0/unstable=1}"
  vt=$(verdict_tight_text)
  expect tunstable "$vt" "both candidates fail"
  expect tunstable2 "$vt" "unstable repeats (the parent counter at 10 s differs from 0 s)=1"
  # too few valid in a phase: VOID, exit 1
  tight_env "$sh_i" "${sh_l/valid=15/valid=10}" "$sh_2"
  vt=$(verdict_tight_text)
  expect tvoid "$vt" "VERDICT (tight gap) VOID"
  expect exit_void "$(exit_tight)" 1
  # a missing shard, and an empty one, make the phase VOID although the other shards are clean
  tight_env "$sh_i" "$sh_l" "$sh_2"
  unset TALLY_T1_IDLE_2
  vt=$(verdict_tight_text)
  expect tmiss "$vt" "MISSING shard tallies (never counted as zero misses): idle=2"
  expect tmissvoid "$vt" "VERDICT (tight gap) VOID"
  expect exit_missing "$(exit_tight)" 1
  tight_env "$sh_i" "$sh_l" "$sh_2"
  export TALLY_T2_LOAD_3=""
  export TALLY_T1_LOAD_1="${sh_l/miss1=0/miss1=1}"
  vt=$(verdict_tight_text)
  expect tmiss2 "$vt" "candidate-2-load=3"
  expect tmiss2void "$vt" "VERDICT (tight gap) VOID"
  expect exit_missing2 "$(exit_tight)" 1
  # the first (untight) verdict: exit codes
  expect exit_full_pass "$(TALLY_C1_IDLE=$ok TALLY_C1_LOAD=$ok TALLY_C2_LOAD=$ok TALLY_CONTROLS=$ctl bash "$here/run.sh" verdict >/dev/null 2>&1; echo $?)" 0
  expect exit_full_void "$(TALLY_C1_IDLE=$ok bash "$here/run.sh" verdict >/dev/null 2>&1; echo $?)" 1
  # candidate 2 in the untight verdict: an unstable repeat blocks the pass too
  TALLY_C1_IDLE=$ok TALLY_C1_LOAD=$bad TALLY_C2_LOAD="valid=300 miss2=0 unstable=2" TALLY_CONTROLS=$ctl
  expect c2unstable "$(verdict_text)" "both candidates fail"
  # The hit rule: oom > 0 AND oom_kill > 0 in ONE read, at the scope only (parent_hit for the per-attempt parent, watch.py for the scope).
  eval "$(awk '/^parent_hit\(\) \{/ { f = 1 } f { print } f && /^}/ { exit }' "$here/run.sh")"
  expect ph1 "$(parent_hit "oom=2,kill=2")" 1
  expect ph2 "$(parent_hit "oom=0,kill=2")" 0
  expect ph3 "$(parent_hit "oom=1,kill=0")" 0
  expect ph4 "$(parent_hit "gone")" 0
  expect ph5 "$(parent_hit "nofile")" 0
  expect ph6 "$(parent_hit "wrongshape")" 0
  expect ph7 "$(parent_hit "oom=,kill=")" 0
  local pyout
  pyout=$(python3 -I -c '
import sys
sys.path.insert(0, sys.argv[1])
import watch
cid = "abc123"
ok = "/sys/fs/cgroup/u/libpod-%s.scope" % cid
res = []
def case(name, cond):
    res.append("%s=%s" % (name, "ok" if cond else "FAIL"))
# oom 0 with oom_kill 2 at the scope: no hit
t = watch.Tracker(True); t.note("scope", {"oom": 0, "oom_kill": 2}, "watch"); case("oom0", not t.hit)
# counters only at the child: no hit
t = watch.Tracker(True); t.note("ctr", {"oom": 2, "oom_kill": 2}, "watch"); t.note("scope", {"oom": 0, "oom_kill": 0}, "watch"); case("childonly", not t.hit and t.fmt("ctr") == "2/2")
# both above 0 at the scope: a hit, from the read that saw it
t = watch.Tracker(True); t.note("scope", {"oom": 0, "oom_kill": 0}, "arm"); t.note("scope", {"oom": 1, "oom_kill": 2}, "watch"); case("both", t.hit and t.first == "watch")
# a later error or a later zero read does not erase the first good read
t.note("scope", None, "exit"); t.note("scope", {"oom": 0, "oom_kill": 0}, "exit"); case("sticky", t.hit and t.first == "watch")
# the child is printed but never counted, even when the scope is unreadable
t = watch.Tracker(True); t.note("scope", None, "exit"); t.note("ctr", {"oom": 3, "oom_kill": 3}, "exit"); case("scopeunreadable", not t.hit)
# a scope path of another shape is no evidence even with both counters
t = watch.Tracker(watch.scope_shape_ok("/sys/fs/cgroup/u/libpod-other.scope", cid)); t.note("scope", {"oom": 1, "oom_kill": 1}, "watch"); case("wrongid", not t.hit)
case("shape_ok", watch.scope_shape_ok(ok, cid))
case("shape_child", not watch.scope_shape_ok(ok + "/container", cid))
case("shape_prefix", not watch.scope_shape_ok("/sys/fs/cgroup/u/xlibpod-%s.scope" % cid, cid))
case("shape_nocid", not watch.scope_shape_ok(ok, ""))
case("hit_of_none", not watch.hit_of(None))
print(" ".join(res))
' "$here" 2>&1)
  case "$pyout" in *FAIL* | *Error* | *rror:* | '') say "SELFTEST FAIL watch.py rules: $pyout"; selftest_fails=$((selftest_fails + 1)) ;; esac
  expect pyrules "$pyout" "oom0=ok childonly=ok both=ok sticky=ok scopeunreadable=ok wrongid=ok shape_ok=ok shape_child=ok shape_prefix=ok shape_nocid=ok hit_of_none=ok"
  # tally_of is defined further down the file than this function runs, so take its text from the file.
  eval "$(awk '/^tally_of\(\) \{/ { f = 1 } f { print } f && /^}/ { exit }' "$here/run.sh")"
  local W PH
  W=$(mktemp -d)
  PH=t
  echo "valid=1 p1k=1 hit1=1 hit2=1 gap=1174" >"$W/rec.t.1"
  echo "valid=1 p1k=1 hit1=0 hit2=1 gap=1499" >"$W/rec.t.2"
  echo "valid=1 p1k=1 hit1=1 hit2=0 gap=1500" >"$W/rec.t.3"
  echo "valid=1 p1k=1 hit1=1 hit2=1 gap=2499" >"$W/rec.t.4"
  echo "valid=1 p1k=1 hit1=1 hit2=1 gap=2500" >"$W/rec.t.5"
  echo "valid=1 p1k=1 hit1=1 hit2=1 gap=4999" >"$W/rec.t.6"
  echo "valid=1 p1k=1 hit1=0 hit2=1 gap=5000" >"$W/rec.t.7"
  echo "valid=1 p1k=1 hit1=1 hit2=1 gap=9999" >"$W/rec.t.8"
  echo "valid=0 p1k=1 hit1=1 gap=40000" >"$W/rec.t.9"
  echo "valid=0 p1k=1 hit1=1 gap=3000000" >"$W/rec.t.10"
  echo "valid=0 p1k=1 hit1=1 gap=-" >"$W/rec.t.11"
  echo "valid=0 p1k=0 hit1=0 gap=-" >"$W/rec.t.12"
  expect tally "$(tally_of)" "valid=8 miss1=2 miss2=1"
  expect buckets "$(tally_of)" "gap_lt10=8 gap_lt100=1 gap_ge100=1 gap_none=1"
  expect gbuckets "$(tally_of)" "gb1_v=2 gb1_m1=1 gb1_m2=0 gb2_v=2 gb2_m1=0 gb2_m2=1 gb3_v=2 gb3_m1=0 gb3_m2=0 gb4_v=2 gb4_m1=1 gb4_m2=0"
  expect gminmax "$(tally_of)" "gap_min_us=1174 gap_max_us=9999"
  # unstable: the parent's hit at 10 s must equal the hit at 0 s (rec 1 has hit2=1; rec 2 has hit2=1; rec 3 has hit2=0)
  echo "valid=1 hit1=1 hit2=1 p10=1" >"$W/rec.t.1.late"
  expect stable "$(tally_of)" "unstable=0"
  echo "valid=1 hit1=1 hit2=1 p10=0" >"$W/rec.t.2.late"
  expect unstable1 "$(tally_of)" "unstable=1"
  echo "valid=1 hit1=1 hit2=1 p10=1" >"$W/rec.t.3.late"
  expect unstable2 "$(tally_of)" "unstable=2"
  rm -rf "$W"
  # Every function this file calls must be defined in it (a call to a missing one only fails when that phase runs).
  local self="$here/run.sh" defined w missing=
  defined=$(grep -oE '^[[:space:]]*[a-z][a-z0-9_]*\(\) \{' "$self" | sed -E 's/^[[:space:]]*//; s/\(\) \{//' | sort -u)
  for w in $(grep -vE '^[[:space:]]*#' "$self" | grep -oE '(^|;|&&|\|\||\$\(|then|do|else|!) *[a-z]+_[a-z0-9_]+([ ;)]|$)' |
    sed -E 's/^(then|do|else|!|;|&&|\|\||\$\() *//; s/[ ;)]*$//' | sort -u) say kv num versions arm victims cleanup expect selftest; do
    printf '%s\n' "$defined" | grep -qx "$w" || missing="$missing $w"
  done
  # The two the phases are built from, by name, so that a deleted definition cannot pass as "not a call".
  for w in parent_hit bk gap_us_in is_gap sum_shards agent_rss build_tight pick_best show_logs tight_phase verdict_core verdict_text verdict_tight_text podman_phase ctl_phase run_phase finish_phase tally_of start_ctr hold_parent drop_parent read_parent repeat_oom_podman repeat_control repeat_docker; do
    printf '%s\n' "$defined" | grep -qx "$w" || missing="$missing $w"
  done
  local tf
  eval "$(awk '/^pick_best\(\) \{/ { f = 1 } f { print } f && /^}/ { exit }' "$here/run.sh")"
  tf=$(mktemp)
  printf 'phase=smokeA planned=5 valid=1 void=4\nphase=smokeB planned=5 valid=4 void=1\nphase=smokeC planned=5 valid=4 void=1\n' >"$tf"
  expect best "$(pick_best "$tf" smokeA=tight:1:1 smokeB=tight:2:2 smokeC=tight:3:3)" "4 tight:2:2"
  expect bestnone "$(pick_best "$tf" smokeZ=tight:9:9)" "0 "
  rm -f "$tf"
  if command -v cc >/dev/null 2>&1; then
    [ -z "$(cc -fsyntax-only -Wall -Wextra "$here/sp09-tight.c" 2>&1)" ] || { say "SELFTEST FAIL: sp09-tight.c does not compile cleanly"; selftest_fails=$((selftest_fails + 1)); }
  else
    say "SELFTEST note: no C compiler here, sp09-tight.c syntax NOT RUN"
  fi
  if [ -n "$missing" ]; then say "SELFTEST FAIL: called but not defined:$missing"; selftest_fails=$((selftest_fails + 1)); fi
  if [ "$selftest_fails" = 0 ]; then say "SELFTEST ok"; else exit 1; fi
}

case "${1:-}" in
  selftest) selftest; exit $? ;;
  verdict | verdict-tight)
    if [ "${1:-}" = verdict ]; then vout=$(verdict_text); else vout=$(verdict_tight_text); fi
    printf '%s\n' "$vout"
    # Exit 1 when the verdict line says VOID (the tight verdict reads "VERDICT (tight gap) VOID", so match the word, not the whole phrase).
    # A pass and a fail (a finding, "no code, wording to the PM") exit 0: the run reported its result.
    if printf '%s\n' "$vout" | grep -qE '^VERDICT.* VOID'; then exit 1; fi
    exit 0
    ;;
  smoke | c1-idle | c1-load | c2-load | docker | controls | smoke-tight | t1-idle | t1-load | t2-load) phase_arg=$1 ;;
  *) say "usage: run.sh smoke|c1-idle|c1-load|c2-load|docker|controls|smoke-tight|t1-idle|t1-load|t2-load|verdict|verdict-tight|selftest" >&2; exit 2 ;;
esac

# ---------------------------------------------------------------- guard: the hosted runner only
if [ "${GITHUB_ACTIONS:-}" != true ] || [ "${RUNNER_ENVIRONMENT:-}" != github-hosted ] || [ "$(id -un)" != runner ] || [ "$(uname -s)" != Linux ]; then
  say "sp-09: refusing to run: it changes the machine (sudo, user manager, containers). Hosted GitHub runner only." >&2
  exit 1
fi
sudo -n true 2>/dev/null || { say "sp-09: sudo needs a password" >&2; exit 1; }

uid=$(id -u)
gid=$(id -g)
W=$(mktemp -d "${RUNNER_TEMP:-/tmp}/sp09.XXXXXX")
OUT=${RUNNER_TEMP:-/tmp}/sp09-out
mkdir -p "$OUT"
LOAD_PIDS=
DELEGATE=/etc/systemd/system/user@.service.d/sp09-delegate.conf
DOCKER=docker
export XDG_RUNTIME_DIR="/run/user/$uid" DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$uid/bus"

stop_load() {
  local p
  for p in $LOAD_PIDS; do kill "$p" 2>/dev/null; done
  LOAD_PIDS=
}
cleanup() {
  stop_load
  # only what this spike named sp09*
  local n
  for n in $(podman ps -a --format '{{.Names}}' 2>/dev/null | grep '^sp09-'); do podman rm -f "$n" >/dev/null 2>&1; done
  for n in $($DOCKER ps -a --format '{{.Names}}' 2>/dev/null | grep '^sp09-'); do $DOCKER rm -f "$n" >/dev/null 2>&1; done
  for n in $(systemctl --user list-units --plain --no-legend --all 'sp09*' 2>/dev/null | awk '{print $1}'); do systemctl --user stop "$n" >/dev/null 2>&1; done
  if [ -f "$DELEGATE" ]; then sudo rm -f "$DELEGATE"; sudo systemctl daemon-reload >/dev/null 2>&1; fi
  rm -rf "$W"
}
trap cleanup EXIT

# ---------------------------------------------------------------- setup
# Copied from scripts/container-check.sh (setup_podman): lingering, delegation of the controllers, restart of the user manager.
setup_podman() {
  command -v podman >/dev/null 2>&1 || { say "sp-09: podman not installed"; return 1; }
  local waited=0
  sudo loginctl enable-linger "$(id -un)" >/dev/null 2>&1
  while [ ! -S "/run/user/$uid/bus" ] && [ "$waited" -lt 30 ]; do sleep 1; waited=$((waited + 1)); done
  sudo mkdir -p /etc/systemd/system/user@.service.d
  printf '[Service]\nDelegate=cpu cpuset io memory pids\n' | sudo tee "$DELEGATE" >/dev/null
  sudo systemctl daemon-reload >/dev/null 2>&1
  sudo systemctl restart "user@$uid.service" >/dev/null 2>&1
  waited=0
  while [ ! -S "/run/user/$uid/bus" ] && [ "$waited" -lt 30 ]; do sleep 1; waited=$((waited + 1)); done
  [ -S "/run/user/$uid/bus" ] || { say "sp-09: no user bus"; return 1; }
  echo "controllers delegated to the user manager: $(cat "/sys/fs/cgroup/user.slice/user-$uid.slice/user@$uid.service/cgroup.controllers" 2>/dev/null || echo 'cannot read')"
  podman pull -q "$IMAGE" >/dev/null || { say "sp-09: podman pull failed"; return 1; }
}
setup_docker() {
  docker info >/dev/null 2>&1 || DOCKER="sudo docker"
  $DOCKER pull -q "$IMAGE" >/dev/null || { say "sp-09: docker pull failed"; return 1; }
}
versions() {
  say "VERSIONS $(uname -srm)"
  say "VERSIONS $(sed -n 's/^PRETTY_NAME=//p' /etc/os-release)"
  say "VERSIONS $(podman --version 2>&1 | head -n 1) | $(podman info --format 'cgroup manager {{.Host.CgroupManager}}, cgroups {{.Host.CgroupsVersion}}, rootless {{.Host.Security.Rootless}}, OCI runtime {{.Host.OCIRuntime.Name}} {{.Host.OCIRuntime.Version}}' 2>&1 | head -n 1)"
  say "VERSIONS $($DOCKER --version 2>&1 | head -n 1)"
  say "VERSIONS $(python3 --version 2>&1) | $(systemctl --version 2>&1 | head -n 1) | $(dmesg --version 2>&1 | head -n 1) | cores $(nproc)"
  say "VERSIONS cgroup fs: $(stat -fc %T /sys/fs/cgroup 2>/dev/null)"
}
start_load() {
  local i n
  n=$(nproc)
  for ((i = 0; i < n; i++)); do
    sh -c 'while :; do :; done' &
    LOAD_PIDS="$LOAD_PIDS $!"
  done
  say "LOAD $n busy loops started"
}

# ---------------------------------------------------------------- one container (podman)
# start_ctr <name> <mode> <parent slice or empty>   sets C_NAME C_GATE C_PID C_ID C_SCOPE C_SHAPE; returns 1 on a failure
read_parent() { # <dir>: what the parent says
  local f=$1/memory.events
  if [ -r "$f" ]; then
    printf 'oom=%s,kill=%s' "$(sed -n 's/^oom //p' "$f")" "$(sed -n 's/^oom_kill //p' "$f")"
  elif [ -d "$1" ]; then
    printf 'nofile'
  else
    printf 'gone'
  fi
}
# parent_hit <read_parent text>: 1 when oom > 0 AND oom_kill > 0 in that ONE read, else 0 (a parent that is gone, has no file or has the
# wrong shape is no evidence: 0). The same rule as the hit of watch.py, at the per-attempt parent only.
parent_hit() {
  local o k
  case "$1" in
    oom=*,kill=*)
      o=${1#oom=}
      o=$(num "${o%%,*}")
      k=$(num "${1##*kill=}")
      if [ "$o" -gt 0 ] && [ "$k" -gt 0 ]; then echo 1; else echo 0; fi
      ;;
    *) echo 0 ;;
  esac
}
start_ctr() {
  C_NAME=$1
  local mode=$2 parent=$3 cg
  C_GATE=$W/g.$C_NAME
  rm -rf "$C_GATE"
  mkdir -p "$C_GATE"
  cp "$here/sp09-worker" "$here/sp09-holder" "$C_GATE/"
  [ ! -f "$W/sp09-tight" ] || cp "$W/sp09-tight" "$C_GATE/"
  chmod -R 755 "$C_GATE"
  # The options of crates/wb-daemon/src/container/options.rs as command line flags: 512 MiB, no extra swap, pids, 1 cpu,
  # no network, no capability, no-new-privileges, read-only root, keep-id user. No oom-kill-disable, no oom_score_adj.
  podman create --name "$C_NAME" --memory 512m --memory-swap 512m --pids-limit 256 --cpus 1 --network none \
    --cap-drop all --security-opt no-new-privileges --read-only --userns keep-id --user "$uid:$gid" \
    --mount "type=bind,src=$C_GATE,dst=/sp09,ro" ${parent:+--cgroup-parent=$parent} \
    --entrypoint /sp09/sp09-worker "$IMAGE" "$mode" >/dev/null 2>"$W/err.$C_NAME" || { say "create failed: $(head -c 300 "$W/err.$C_NAME")"; return 1; }
  podman start "$C_NAME" >/dev/null 2>"$W/err.$C_NAME" || { say "start failed: $(head -c 300 "$W/err.$C_NAME")"; return 1; }
  C_PID=$(podman inspect -f '{{.State.Pid}}' "$C_NAME" 2>/dev/null)
  C_ID=$(podman inspect -f '{{.Id}}' "$C_NAME" 2>/dev/null)
  case "$C_PID" in '' | *[!0-9]* | 0) say "no pid (container already gone?)"; return 1 ;; esac
  cg=$(sed -n 's/^0:://p' "/proc/$C_PID/cgroup" 2>/dev/null)
  C_SHAPE=$cg
  # A cgroup path of another shape, or none, is no evidence for a hit but does not void the repeat (watch.py checks the last
  # component against libpod-<id>.scope itself): the observer then finds nothing and the repeat is a miss.
  C_SCOPE=/sys/fs/cgroup${cg%/container}
  [ -n "$cg" ] || C_SCOPE=/nonexistent/sp09
  return 0
}
wait_gate() { # <gate dir>: until the observer has armed and opened the gate (at most 5 s)
  local i
  for ((i = 0; i < 500; i++)); do
    [ -e "$1/go" ] && return 0
    sleep 0.01
  done
  return 1
}
# show_logs <name> <command that prints the logs>: the last 5 lines the container itself printed (the stand-in prints no secret)
show_logs() {
  local name=$1 out
  shift
  out=$("$@" 2>&1 | tail -n 5 | cut -c1-300)
  if [ -n "$out" ]; then printf '%s\n' "$out" | sed "s/^/LOG[$name] /"; else say "LOG[$name] (the container printed nothing)"; fi
}
# arm <gate dir> <scope> <pid> <result file>: the observer of candidate 1 (arms, then opens the gate itself)
arm() { timeout 100 python3 -I "$here/watch.py" "$2" "$3" "$1/go" "$4" "$5" & HP=$!; } # <gate dir> <scope> <pid> <result file> <container id>

PARENT_KIND=
hold_parent() { # <n>: a slice that outlives the container (candidate 2); first an EMPTY started slice, else one held by a process
  if systemctl --user start "sp09n$1.slice" >/dev/null 2>&1; then
    PARENT_KIND=empty-slice
    return 0
  fi
  PARENT_KIND=slice-held-by-a-process
  systemd-run --user --quiet --collect --unit="sp09hold$1" --slice="sp09n$1.slice" sleep 900 >/dev/null 2>&1
}
drop_parent() { systemctl --user stop "sp09hold$1.service" "sp09n$1.slice" >/dev/null 2>&1; }

# ---------------------------------------------------------------- one repeat
# Sets REC (the record), LINE (the line printed). Phase variables: PH (phase name), SHOWOOM (print the OOM lines).
SHAPE_SHOWN=0
repeat_oom_podman() { # <n> <c1|c2>
  local n=$1 shape=$2 name parent='' p1k=1 gap hres oomk ec valid=1 why='' pdir p0='' gone vic rss hit1 hit2 line watch exitr scope ctr
  name=sp09-$PH-$n
  REC=
  LINE=
  if [ "$shape" = c2 ]; then
    parent=sp09n$n.slice
    hold_parent "$n" || { LINE="R$n void: cannot create the parent slice"; REC="valid=0"; podman rm -f "$name" >/dev/null 2>&1; return; }
  fi
  if ! start_ctr "$name" "$OOM_MODE" "$parent"; then
    LINE="R$n void: $C_NAME did not start as expected"
    REC="valid=0"
    show_logs "$name" podman logs --tail 5 "$name"
    podman rm -f "$name" >/dev/null 2>&1
    [ "$shape" = c2 ] && drop_parent "$n"
    return
  fi
  if [ "$SHAPE_SHOWN" = 0 ]; then say "SHAPE cgroup of pid 1: $C_SHAPE ${parent:+(parent slice kind: $PARENT_KIND)}"; SHAPE_SHOWN=1; fi
  hres=$W/h.$name
  arm "$C_GATE" "$C_SCOPE" "$C_PID" "$hres" "$C_ID"
  wait "$HP"
  [ -e "$C_GATE/go" ] || : >"$C_GATE/go"
  ec=$(timeout 100 podman wait "$name" 2>/dev/null)
  oomk=$(podman inspect -f '{{.State.OOMKilled}}' "$name" 2>/dev/null)
  [ -r "$hres" ] || { valid=0; why="observer wrote nothing"; : >"$hres"; }
  line=$(cat "$hres")
  watch=$(kv "$line" watch); exitr=$(kv "$line" exit); scope=$(kv "$line" scope); ctr=$(kv "$line" ctr); gone=$(kv "$line" gone_ms)
  hit1=$(kv "$line" hit)
  # Only "no observer at all" (pid 1 could not be followed) voids a repeat. A scope file that was not watched is a miss, not a void.
  case "$(kv "$line" arm)" in ok | scope_file_not_watched) ;; *) valid=0; why="not armed: $(kv "$line" arm)" ;; esac
  p0=-
  if [ "$shape" = c2 ]; then
    pdir=$(dirname "$C_SCOPE")
    case "$pdir" in */"$parent") p0=$(read_parent "$pdir") ;; *) p0=wrongshape ;; esac
  fi
  read_oom
  killed_pid1 "$C_PID" || { valid=0; p1k=0; why="${why:-no kernel log line for pid 1}"; }
  vic=$(victims "$C_ID" "$C_PID")
  rss=$(p1_rss "$C_PID")
  gap=$(gap_us_in "$C_PID" "$C_ID")
  if [ "$TIGHT" = 1 ] && [ "$p1k" = 1 ]; then
    # the tight-gap trial: the second kill must follow the first within 10 ms, else this repeat does not count
    case "$gap" in '' | - | *[!0-9]*) valid=0; why="${why:-gap not measurable}" ;; *) [ "$gap" -lt 10000 ] || { valid=0; why="${why:-gap ${gap} us is not under 10000 us}"; } ;; esac
    # and the first kill of the container must be the agent (the worker alone being killed is not the shape we want)
    case "$vic" in *sp09-agent*) ;; *) valid=0; why="${why:-the agent was not killed first (victims $vic)}" ;; esac
  fi
  hit2=$(parent_hit "$p0")
  LINE="R$n valid=$valid${why:+($why)} victims=$vic gap_us=$gap p1rss_kB=${rss:--} agent_shmem_kB=$(agent_rss) scope_oom/kill=$scope ctr_oom/kill=$ctr watch=$watch exit=$exitr gone_ms=$gone p0=$p0 OOMKilled=$oomk exit_code=$ec"
  [ "$SHOWOOM" = 1 ] && printf '%s\n' "$OOM" | grep -F "$C_ID" | sed 's/^/OOMLINE /'
  REC="valid=$valid p1k=$p1k hit1=${hit1:-0} hit2=$hit2 exit=$exitr gap=$gap gone=$gone"
  [ "$valid" = 1 ] || show_logs "$name" podman logs --tail 5 "$name"
  podman rm -f "$name" >/dev/null 2>&1
  if [ "$shape" = c2 ]; then
    # 10 s later, in the background: the parent again, then the line is printed (one line per repeat).
    (
      sleep 10
      if [ "$p0" = wrongshape ]; then p10=wrongshape; else p10=$(read_parent "$pdir"); fi
      echo "$REC p10=$(parent_hit "$p10")" >"$W/rec.$PH.$n.late"
      printf '%s p10=%s\n' "$LINE" "$p10"
      drop_parent "$n"
    ) &
    BG_PIDS="$BG_PIDS $!"
    LINE=
  else
    LINE="$LINE p10=-"
  fi
}

# Controls. Each must give NO memory verdict for container A: not by the observer of candidate 1, not by its parent counters.
repeat_control() { # <n> <1|2|3>
  local n=$1 kind=$2 nameA nameB parent mode valid=1 why='' ec oomk line hres hit1 p0 hit2 pdir scopeB idA pidA gateA scp cur i vic late
  nameA=sp09-$PH-${kind}a$n
  nameB=sp09-$PH-${kind}b$n
  parent=sp09n${kind}a$n.slice
  mode=idle
  [ "$kind" = 1 ] && mode=below
  REC=
  LINE=
  hold_parent "${kind}a$n" || { LINE="C$kind.$n void: no parent slice"; REC="valid=0"; return; }
  if ! start_ctr "$nameA" "$mode" "$parent"; then
    LINE="C$kind.$n void: A did not start"; REC="valid=0"; podman rm -f "$nameA" >/dev/null 2>&1; drop_parent "${kind}a$n"; return
  fi
  idA=$C_ID; pidA=$C_PID; gateA=$C_GATE; scp=$C_SCOPE
  hres=$W/h.$nameA
  arm "$C_GATE" "$C_SCOPE" "$C_PID" "$hres" "$C_ID"
  local hpA=$HP
  case "$kind" in
    2)
      wait_gate "$gateA"
      sleep 0.3
      kill -9 "$pidA"
      ;;
    3)
      if start_ctr "$nameB" oom ""; then
        scopeB=$C_SCOPE
        local pidB=$C_PID idB=$C_ID
        wait_gate "$gateA"
        : >"$C_GATE/go"
        # kill A while B is close to its limit
        for ((i = 0; i < 400000; i++)); do
          cur=
          read -r cur <"$scopeB/memory.current" 2>/dev/null || break
          [ "${cur:-0}" -ge 450000000 ] && break
        done
        kill -9 "$pidA"
        timeout 100 podman wait "$nameB" >/dev/null 2>&1
        read_oom
        killed_pid1 "$pidB" || { valid=0; why="B was not OOM-killed"; }
        vic=$(victims "$idB" "$pidB")
        podman rm -f "$nameB" >/dev/null 2>&1
      else
        valid=0; why="B did not start"; podman rm -f "$nameB" >/dev/null 2>&1; kill -9 "$pidA"
      fi
      ;;
  esac
  wait "$hpA"
  [ -e "$gateA/go" ] || : >"$gateA/go"
  ec=$(timeout 100 podman wait "$nameA" 2>/dev/null)
  oomk=$(podman inspect -f '{{.State.OOMKilled}}' "$nameA" 2>/dev/null)
  line=$(cat "$hres" 2>/dev/null)
  hit1=$(kv "$line" hit)
  case "$(kv "$line" arm)" in ok | scope_file_not_watched) ;; *) valid=0; why="${why:-not armed}" ;; esac
  pdir=$(dirname "$scp")
  case "$pdir" in */"$parent") p0=$(read_parent "$pdir") ;; *) p0=wrongshape ;; esac
  hit2=$(parent_hit "$p0")
  read_oom
  # A must show no OOM at all in the kernel log, and must have ended the way the control says.
  killed_pid1 "$pidA" && { valid=0; why="A is in the OOM log"; }
  [ "$(oom_lines_of "$idA")" = 0 ] || { valid=0; why="A is named in an oom-kill line"; }
  case "$kind" in
    1) [ "$ec" = 0 ] || { valid=0; why="exit code $ec, wanted 0"; } ;;
    *) [ "$ec" = 137 ] || { valid=0; why="exit code $ec, wanted 137 (SIGKILL)"; } ;;
  esac
  LINE="C$kind.$n valid=$valid${why:+($why)} victims(A)=none watch=$(kv "$line" watch) exit=$(kv "$line" exit) hit1=${hit1:-?} scope_oom/kill=$(kv "$line" scope) ctr_oom/kill=$(kv "$line" ctr) gone_ms=$(kv "$line" gone_ms) p0=$p0 OOMKilled=$oomk exit_code=$ec${vic:+ B_victims=$vic}"
  REC="valid=$valid hit1=${hit1:-0} hit2=$hit2"
  [ "$valid" = 1 ] || show_logs "$nameA" podman logs --tail 5 "$nameA"
  podman rm -f "$nameA" >/dev/null 2>&1
  (
    sleep 10
    if [ "$p0" = wrongshape ]; then late=0; else late=$(parent_hit "$(read_parent "$pdir")"); fi
    echo "$REC p10=$late" >"$W/rec.$PH.$kind.$n.late"
    drop_parent "${kind}a$n"
  ) &
  BG_PIDS="$BG_PIDS $!"
}

repeat_docker() { # <n>
  local n=$1 name valid=1 why='' pid id ec oomk vic rss
  name=sp09-$PH-$n
  REC=
  LINE=
  local gate=$W/g.$name
  mkdir -p "$gate"
  cp "$here/sp09-worker" "$here/sp09-holder" "$gate/"
  chmod 755 "$gate" "$gate/sp09-worker" "$gate/sp09-holder"
  $DOCKER create --name "$name" --memory 512m --memory-swap 512m --pids-limit 256 --cpus 1 --network none \
    --cap-drop ALL --security-opt no-new-privileges --read-only --user "$uid:$gid" --cgroupns private --ipc none \
    --mount "type=bind,src=$gate,dst=/sp09,readonly" --entrypoint /sp09/sp09-worker "$IMAGE" oom >/dev/null 2>"$W/err.$name" ||
    { LINE="R$n void: create failed: $(head -c 300 "$W/err.$name")"; REC="valid=0"; return; }
  $DOCKER start "$name" >/dev/null 2>&1
  pid=$($DOCKER inspect -f '{{.State.Pid}}' "$name" 2>/dev/null)
  id=$($DOCKER inspect -f '{{.Id}}' "$name" 2>/dev/null)
  case "$pid" in '' | *[!0-9]* | 0) LINE="R$n void: no pid"; REC="valid=0"; show_logs "$name" $DOCKER logs --tail 5 "$name"; $DOCKER rm -f "$name" >/dev/null 2>&1; return ;; esac
  : >"$gate/go"
  ec=$(timeout 100 $DOCKER wait "$name" 2>/dev/null)
  oomk=$($DOCKER inspect -f '{{.State.OOMKilled}}' "$name" 2>/dev/null)
  read_oom
  killed_pid1 "$pid" || { valid=0; why="no kernel log line for pid 1"; }
  vic=$(victims "$id" "$pid")
  rss=$(p1_rss "$pid")
  LINE="R$n valid=$valid${why:+($why)} victims=$vic p1rss_kB=${rss:--} OOMKilled=$oomk exit_code=$ec"
  REC="valid=$valid hit1=0 hit2=0 dockermark=$oomk"
  [ "$valid" = 1 ] || show_logs "$name" $DOCKER logs --tail 5 "$name"
  $DOCKER rm -f "$name" >/dev/null 2>&1
}

# ---------------------------------------------------------------- phases
# phase <name> <kind: c1|c2|docker|ctl> <planned> [<control number>]
BG_PIDS=
SHOWOOM=0
# The shape of the worker, and how many attempts a phase may use; the tight-gap trial changes them (tight_phase).
OOM_MODE=oom
TIGHT=0
CAP_X10=15
ABORT_AFTER=0
TIGHT_MODE=${SP09_TIGHT_MODE:-}
printf '%s\n' "$TIGHT_MODE" | grep -qE '^tight:[0-9]+:[0-9]+$' || TIGHT_MODE=tight:4096:4
PH=
run_phase() {
  local kind=$1 planned=$2 cap n=0 valid=0 f
  cap=$((planned * CAP_X10 / 10))
  [ "$cap" -ge 3 ] || cap=3
  while [ "$valid" -lt "$planned" ] && [ "$n" -lt "$cap" ]; do
    n=$((n + 1))
    case "$kind" in
      c1 | c2) repeat_oom_podman "$n" "$kind" ;;
      docker) repeat_docker "$n" ;;
      ctl1 | ctl2 | ctl3) repeat_control "$n" "${kind#ctl}" ;;
    esac
    [ -n "$LINE" ] && say "$LINE"
    case "$REC" in *valid=1*) valid=$((valid + 1)) ;; esac
    f=$W/rec.$PH.$n
    [ "${kind#ctl}" != "$kind" ] && f=$W/rec.$PH.${kind#ctl}.$n
    echo "$REC" >"$f"
    if [ "$ABORT_AFTER" -gt 0 ] && [ "$n" -ge "$ABORT_AFTER" ] && [ "$valid" = 0 ]; then
      say "PHASE $PH stopped after $n attempts without one valid repeat: the shape cannot be forced (VOID)"
      break
    fi
  done
  if [ -n "$BG_PIDS" ]; then wait $BG_PIDS 2>/dev/null; fi
  BG_PIDS=
  PH_VALID=$valid
  PH_ATTEMPTS=$n
}
# tally <prefix or empty>: counts the records of this phase (all files rec.<PH>.*)
tally_of() {
  local f valid=0 miss1=0 miss2=0 unstable=0 dmiss=0 xmiss=0 gmin=- smin=- r p10 h2 g s g10=0 g100=0 gbig=0 gnone=0 gmax=- b1v=0 b1m1=0 b1m2=0 b2v=0 b2m1=0 b2m2=0 b3v=0 b3m1=0 b3m2=0 b4v=0 b4m1=0 b4m2=0 bk h1 h2b
  for f in "$W/rec.$PH."*; do
    case "$f" in *.late) continue ;; esac
    [ -r "$f" ] || continue
    r=$(cat "$f")
    case "$r" in
      *p1k=1*)
        g=$(kv "$r" gap)
        case "$g" in
          '' | - | *[!0-9]*) gnone=$((gnone + 1)) ;;
          *) if [ "$g" -lt 10000 ]; then g10=$((g10 + 1)); elif [ "$g" -lt 100000 ]; then g100=$((g100 + 1)); else gbig=$((gbig + 1)); fi ;;
        esac
        ;;
    esac
    case "$r" in *valid=1*) ;; *) continue ;; esac
    valid=$((valid + 1))
    # gap buckets of the VALID repeats, with the misses of each candidate (hits = valid - misses): under 1.5 ms, 1.5 to under 2.5,
    # 2.5 to under 5, 5 to under 10 (microseconds)
    g=$(kv "$r" gap)
    case "$g" in
      '' | - | *[!0-9]*) ;;
      *)
        if [ "$g" -lt 1500 ]; then bk=1; elif [ "$g" -lt 2500 ]; then bk=2; elif [ "$g" -lt 5000 ]; then bk=3; elif [ "$g" -lt 10000 ]; then bk=4; else bk=0; fi
        h1=0; h2b=0
        case "$r" in *hit1=0*) h1=1 ;; esac
        case "$r" in *hit2=0*) h2b=1 ;; esac
        case "$bk" in
          1) b1v=$((b1v + 1)); b1m1=$((b1m1 + h1)); b1m2=$((b1m2 + h2b)) ;;
          2) b2v=$((b2v + 1)); b2m1=$((b2m1 + h1)); b2m2=$((b2m2 + h2b)) ;;
          3) b3v=$((b3v + 1)); b3m1=$((b3m1 + h1)); b3m2=$((b3m2 + h2b)) ;;
          4) b4v=$((b4v + 1)); b4m1=$((b4m1 + h1)); b4m2=$((b4m2 + h2b)) ;;
        esac
        { [ "$gmax" = - ] || [ "$g" -gt "$gmax" ]; } && gmax=$g
        ;;
    esac
    case "$r" in *hit1=0*) miss1=$((miss1 + 1)) ;; esac
    case "$r" in *hit2=0*) miss2=$((miss2 + 1)) ;; esac
    case "$r" in *dockermark=false*) dmiss=$((dmiss + 1)) ;; esac
    case "$r" in *" exit="*) [ "$(kv "$r" exit)" = HIT ] || xmiss=$((xmiss + 1)) ;; esac
    g=$(kv "$r" gap)
    case "$g" in '' | - | *[!0-9]*) ;; *) { [ "$gmin" = - ] || [ "$g" -lt "$gmin" ]; } && gmin=$g ;; esac
    s=$(kv "$r" gone)
    case "$s" in '' | - | -1 | *[!0-9]*) ;; *) { [ "$smin" = - ] || [ "$s" -lt "$smin" ]; } && smin=$s ;; esac
    if [ -r "$f.late" ]; then
      p10=$(kv "$(cat "$f.late")" p10)
      h2=$(kv "$r" hit2)
      # the parent at 10 s must give the same hit (oom > 0 and oom_kill > 0 in one read) as at 0 s; a counter that went back or a parent that is gone is "unstable"
      case "$p10" in 0 | 1) [ "$p10" = "$h2" ] || unstable=$((unstable + 1)) ;; esac
    fi
  done
  say "valid=$valid miss1=$miss1 miss2=$miss2 miss=$dmiss unstable=$unstable exit_miss=$xmiss gap_min_us=$gmin gap_max_us=$gmax gone_min=$smin gap_lt10=$g10 gap_lt100=$g100 gap_ge100=$gbig gap_none=$gnone gb1_v=$b1v gb1_m1=$b1m1 gb1_m2=$b1m2 gb2_v=$b2v gb2_m1=$b2m1 gb2_m2=$b2m2 gb3_v=$b3v gb3_m1=$b3m1 gb3_m2=$b3m2 gb4_v=$b4v gb4_m1=$b4m1 gb4_m2=$b4m2"
}
finish_phase() { # <name> <planned> <attempts>
  local t void=$(($3 - PH_VALID))
  t=$(tally_of)
  say "PHASE $1 planned=$2 attempts=$3 void=$void $t"
  echo "phase=$1 planned=$2 attempts=$3 void=$void $t" >>"$OUT/tally.txt"
}

podman_phase() { # <name> <c1|c2> <repeats> <load yes|no>
  PH=$1
  SHAPE_SHOWN=0
  if [ "$4" = yes ]; then start_load; fi
  run_phase "$2" "$3"
  stop_load
  finish_phase "$1" "$3" "$PH_ATTEMPTS"
}

# ctl_phase <repeats>: the three controls, in turn; one tally line for the verdict
ctl_phase() {
  local planned=$1 k v f1 f2 f r line=
  for k in 1 2 3; do
    PH=ctl$k
    run_phase "ctl$k" "$planned"
    v=0 f1=0 f2=0
    for f in "$W/rec.$PH."*; do
      case "$f" in *.late) continue ;; esac
      [ -r "$f" ] || continue
      r=$(cat "$f")
      case "$r" in *valid=1*) ;; *) continue ;; esac
      v=$((v + 1))
      case "$r" in *hit1=1*) f1=$((f1 + 1)) ;; esac
      case "$r" in *hit2=1*) f2=$((f2 + 1)) ;; esac
    done
    say "PHASE control $k planned=$planned attempts=$PH_ATTEMPTS valid=$v void=$((PH_ATTEMPTS - v)) false_hits_candidate1=$f1 false_hits_candidate2=$f2"
    line="$line ctl${k}_valid=$v ctl${k}_f1=$f1 ctl${k}_f2=$f2"
  done
  echo "phase=controls$line" >>"$OUT/tally.txt"
}

# build_tight: the static stand-in for the tight-gap trial, built on the runner (gcc is part of the hosted image)
build_tight() {
  command -v gcc >/dev/null 2>&1 || { say "sp-09: gcc not found, so the tight-gap stand-in cannot be built"; return 1; }
  gcc -O2 -Wall -static -o "$W/sp09-tight" "$here/sp09-tight.c" 2>"$W/gcc.err" || { say "sp-09: build failed: $(head -c 400 "$W/gcc.err")"; return 1; }
  say "BUILD sp09-tight: $(gcc --version | head -n 1), static"
}
# pick_best <tally file> <phase=mode>...: prints "<valid repeats> <mode>" of the phase with the most valid repeats (first wins a tie)
pick_best() {
  local f=$1 pair name mode v best='' bv=0
  shift
  for pair in "$@"; do
    name=${pair%%=*}
    mode=${pair#*=}
    v=$(num "$(kv "$(grep "^phase=$name " "$f" | head -n 1)" valid)")
    if [ "$v" -gt "$bv" ]; then bv=$v; best=$mode; fi
  done
  printf '%s %s' "$bv" "$best"
}
# tight_phase <name> <c1|c2> <attempts> <load yes|no>: the tight-gap trial. The worker keeps asking for new pages; a repeat
# counts only if pid 1 was killed within 10 ms of the agent. A FIXED number of attempts (the shards of a phase add up, the yield is
# about 28 %); it stops early only after 60 attempts without one valid repeat.
tight_phase() {
  OOM_MODE=$TIGHT_MODE TIGHT=1 CAP_X10=10 ABORT_AFTER=60
  podman_phase "$1" "$2" "$3" "$4"
  OOM_MODE=oom TIGHT=0 CAP_X10=15 ABORT_AFTER=0
}

: >"$OUT/tally.txt"
case "$phase_arg" in
  smoke)
    SHOWOOM=1
    setup_podman || exit 1
    setup_docker || exit 1
    versions
    podman_phase smokec1 c1 3 no
    podman_phase smokec2 c2 3 no
    SHOWOOM=0
    PH=smokedk
    run_phase docker 2
    finish_phase smokedk 2 "$PH_ATTEMPTS"
    ctl_phase 1
    # The gate of the other phases: the three kinds of repeat all produced at least one valid repeat.
    for p in smokec1 smokec2 smokedk; do
      grep -q "^phase=$p .* valid=[1-9]" "$OUT/tally.txt" || { say "SMOKE VOID: no valid repeat in $p; the full phases would measure nothing"; exit 1; }
    done
    say "SMOKE ok: every kind of repeat produced a valid repeat (the controls are only printed)"
    ;;
  c1-idle) setup_podman || exit 1; versions; SHOWOOM=0; podman_phase c1idle c1 "${REP:-300}" no ;;
  c1-load) setup_podman || exit 1; versions; podman_phase c1load c1 "${REP:-300}" yes ;;
  c2-load) setup_podman || exit 1; versions; podman_phase c2load c2 "${REP:-300}" yes ;;
  docker)
    setup_docker || exit 1
    say "VERSIONS $($DOCKER --version 2>&1 | head -n 1) | $(uname -srm)"
    PH=docker
    run_phase docker "${REP:-50}"
    finish_phase docker "${REP:-50}" "$PH_ATTEMPTS"
    ;;
  controls) setup_podman || exit 1; versions; ctl_phase "${REP:-50}" ;;
  smoke-tight)
    # Which worker setting forces the gap? Three settings, 5 valid repeats wanted from each (at most 25 attempts, 10 without one valid
    # stops it), then candidate 2 with the best. The best setting is printed and written to best.txt for the later jobs.
    setup_podman || exit 1
    build_tight || exit 1
    versions
    SHOWOOM=1
    settings="smokeA=tight:4096:4 smokeB=tight:16384:4 smokeC=tight:16384:64"
    for pair in $settings; do
      TIGHT_MODE=${pair#*=}
      OOM_MODE=$TIGHT_MODE TIGHT=1 CAP_X10=50 ABORT_AFTER=10
      say "SETTING ${pair%%=*}: $TIGHT_MODE (cap KiB, step KiB)"
      podman_phase "${pair%%=*}" c1 5 no
    done
    OOM_MODE=oom TIGHT=0 CAP_X10=15 ABORT_AFTER=0
    SHOWOOM=0
    for pair in $settings; do
      say "YIELD ${pair%%=*} (${pair#*=}): $(grep "^phase=${pair%%=*} " "$OUT/tally.txt" | tr ' ' '\n' | grep -E '^(attempts|valid|void|gap_lt10|gap_lt100|gap_ge100|gap_none)=' | tr '\n' ' ')"
    done
    # shellcheck disable=SC2086
    best=$(pick_best "$OUT/tally.txt" $settings)
    say "BEST valid=${best%% *} setting=${best#* }"
    if [ "${best%% *}" = 0 ]; then say "SMOKE-TIGHT VOID: no setting gave a valid tight-gap repeat; the full phases would measure nothing"; exit 1; fi
    TIGHT_MODE=${best#* }
    printf '%s\n' "$TIGHT_MODE" >"$OUT/best.txt"
    tight_phase smokeC2 c2 3 no
    say "YIELD smokeC2 (candidate 2, $TIGHT_MODE): $(grep '^phase=smokeC2 ' "$OUT/tally.txt" | tr ' ' '\n' | grep -E '^(attempts|valid|void|gap_lt10|gap_lt100|gap_ge100|gap_none)=' | tr '\n' ' ')"
    say "SMOKE-TIGHT ok: the full phases use $TIGHT_MODE"
    ;;
  t1-idle) setup_podman || exit 1; build_tight || exit 1; versions; tight_phase t1idle c1 "${REP:-300}" no ;;
  t1-load) setup_podman || exit 1; build_tight || exit 1; versions; tight_phase t1load c1 "${REP:-300}" yes ;;
  t2-load) setup_podman || exit 1; build_tight || exit 1; versions; tight_phase t2load c2 "${REP:-300}" yes ;;
esac
say "TALLY $(tr '\n' ';' <"$OUT/tally.txt")"
