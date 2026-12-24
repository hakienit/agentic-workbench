# Run `wb-daemon` as a service

Three units, one for each kind of node. Pick one. Nothing here is installed by the repository: you run
the steps. The steps are also run by `scripts/service-check.sh` in the hosted CI jobs `service-linux`
and `service-macos`; a check keeps the two in step (the command lines marked below must be equal).

| Node | Unit file here | Installed as |
|---|---|---|
| Personal, Linux | `wb-daemon.user.service` | `~/.config/systemd/user/wb-daemon.service` |
| Shared, Linux | `wb-daemon.system.service` | `/etc/systemd/system/wb-daemon.service`, root, 0644 |
| Personal, macOS | `wb-daemon.plist` | `~/Library/LaunchAgents/wb-daemon.plist`, 0600 |

All three run `/usr/local/bin/wb-daemon`, owned by root, mode 0755. The daemon starts `wb-worker` from the
same directory, so `/usr/local/bin/wb-worker` (root, 0755) must be installed next to it; the commands below
do it. The units set `UMask=0077` (the plist `Umask` 63, the same value) and name no secret. They set no
directive of hardening or of a sandbox: the daemon builds the sandbox of the worker itself, and the
comments in the files say which directives would break it. Three more settings belong to the daemon's work
and are the same everywhere: the stop time is 75 s (`TimeoutStopSec=75`; `ExitTimeOut` 75 in the plist),
the limit of open files is 16384 (`LimitNOFILE`; `NumberOfFiles` in the plist), and the two systemd units
have `Delegate=yes`, `KillMode=mixed`, `OOMPolicy=continue` and `TasksMax=65536`. `Delegate=yes` gives the daemon its own
control-group subtree, from which it sets the memory and process limits of each worker. After a failure the service
restarts at least 10 s later. It does not restart after exit 3 (the server disabled this node) or exit
4 (enroll again): the daemon prints the reason, and the service stays stopped until you act. On macOS
the plist uses `wb-daemon run --launchd`, which turns the exit codes 3 and 4 into 0, so that launchd
does not restart them either; the text on stderr is the same.

In the commands, `WB_DAEMON_BIN` and `WB_WORKER_BIN` are the paths of your `wb-daemon` and `wb-worker`
builds (the two must come from the same version), run from the repository root.
The token comes from the Nodes page of the web app, "Create enrollment token". Never put it in a unit file, on a command
line or in a shell history: give it by `--token-file` or on stdin. A token file has mode 0600, belongs
to the user that enrolls, and is deleted after use.

## Personal node, Linux (systemd user unit)

Install the binary, then the unit:

```
sudo install -m 0755 -o root -g root "$WB_DAEMON_BIN" /usr/local/bin/wb-daemon
sudo install -m 0755 -o root -g root "$WB_WORKER_BIN" /usr/local/bin/wb-worker
install -d -m 0755 ~/.config/systemd/user
install -m 0644 deploy/service/wb-daemon.user.service ~/.config/systemd/user/wb-daemon.service
systemctl --user daemon-reload
```

Enroll as yourself, with the token on stdin or in a file of mode 0600:

```
/usr/local/bin/wb-daemon enroll --token-file ~/wb-token
rm ~/wb-token
```

Start, and check:

```
systemctl --user enable --now wb-daemon
/usr/local/bin/wb-daemon status
```

`status` prints `process: running`. Log: `journalctl --user -u wb-daemon`.
Start again after exit 3 or 4: `systemctl --user restart wb-daemon`.
Probe and report again at once (SIGHUP): `systemctl --user reload wb-daemon`.

A user unit stops at logout, and a user manager does not start before login. To keep a personal node
running after logout and from boot, run `loginctl enable-linger "$USER"`. This is off by default; it is
your choice.

## Shared node, Linux (systemd system unit)

Install the binary, create the user, then the data directory and the unit:

```
sudo install -m 0755 -o root -g root "$WB_DAEMON_BIN" /usr/local/bin/wb-daemon
sudo install -m 0755 -o root -g root "$WB_WORKER_BIN" /usr/local/bin/wb-worker
sudo useradd --system --user-group --home-dir /var/lib/wb-daemon --no-create-home --shell /usr/sbin/nologin wb-daemon
sudo install -d -m 0700 -o wb-daemon -g wb-daemon /var/lib/wb-daemon
sudo install -m 0644 -o root -g root deploy/service/wb-daemon.system.service /etc/systemd/system/wb-daemon.service
sudo systemctl daemon-reload
```

The user has no login shell and cannot write the binary or the unit file. Enroll as that user, in that
directory (the token file has mode 0600 and belongs to `wb-daemon`):

```
sudo -u wb-daemon /usr/local/bin/wb-daemon enroll --data-dir /var/lib/wb-daemon
```

Without `--token-file`, the command reads the token from stdin. Start, and check:

```
sudo systemctl enable --now wb-daemon
sudo -u wb-daemon /usr/local/bin/wb-daemon status --data-dir /var/lib/wb-daemon
```

Log: `sudo journalctl -u wb-daemon`.
Start again after exit 3 or 4: `sudo systemctl restart wb-daemon`.
Probe and report again at once (SIGHUP): `sudo systemctl reload wb-daemon`.

## Linux, both units: the AppArmor profile for the `process` sandbox (administrator step)

On Ubuntu 24.04 (and any system with `kernel.apparmor_restrict_unprivileged_userns=1`) a program may not
create a user namespace, and the `process` sandbox of the daemon needs one. Without the profile below the
node does not offer `process`: `wb-daemon status` says so and names the step that failed, and the daemon
takes no agent work in that profile. Install the profile once, as root, after the binary is in place. It is
tied to the path `/usr/local/bin/wb-daemon`; a binary at another path is not covered.

```
sudo install -m 0644 -o root -g root deploy/service/wb-daemon.apparmor /etc/apparmor.d/wb-daemon
sudo apparmor_parser -r /etc/apparmor.d/wb-daemon
```

Start (or restart) the service afterwards, so that the daemon starts under the profile.

**Warning, for the administrator.** The profile confines nothing: it only allows `userns` to this path, and
the daemon stays unconfined. But a profile is tied to a path, not to a program. On a machine with
`kernel.apparmor_restrict_unprivileged_unconfined=0` any local program can borrow the permission with
`aa-exec -p wb-daemon` (measured on Ubuntu 24.04 on 2026-12-25), and probably also by running that path with
a preloaded library or under `ptrace` (believed, not tried). On such a machine the restriction of Ubuntu on
user namespaces no longer protects against local programs. They get no root and no access to the data of
the daemon, but they reach more of the kernel. Install the profile only if you accept that. Never change
the sysctl `kernel.apparmor_restrict_unprivileged_userns` instead: it opens the whole machine.

Remove the profile (first stop the service, so that no daemon runs under it):

```
sudo apparmor_parser -R /etc/apparmor.d/wb-daemon
sudo rm /etc/apparmor.d/wb-daemon
```

A restarted daemon then no longer offers `process`.

If `wb-daemon status` names `interfaces` as the failed item, the kernel puts fallback tunnel devices (such as `sit0` or `tunl0`) into every new network namespace, and the sandbox wants only the loopback interface. The setting `net.core.fb_tunnels_only_for_init_net=1` keeps these devices on the host only (kernel documentation, `admin-guide/sysctl/net.rst`: 1 means init net namespace only, 2 means none at all, also not on the host; believed to fix this, not tried here). Set it with a file in `/etc/sysctl.d/` and `sudo sysctl --system`; it matters for modules that are loaded afterwards, so reboot if the devices stay.

`net.ipv4.ip_nonlocal_bind=1` makes every public IPv4 target look like an address of the node itself, so the egress proxy refuses it unless the execution has `allowPrivateRanges`.

## Personal node, macOS (LaunchAgent)

Install the binary, the log directory and the agent. The log directory has mode 0700 and is not in
`/tmp`. `sed` puts your home directory into the plist, because launchd expands neither `~` nor
variables:

```
sudo install -d -m 0755 /usr/local/bin
sudo install -m 0755 -o root -g wheel "$WB_DAEMON_BIN" /usr/local/bin/wb-daemon
sudo install -m 0755 -o root -g wheel "$WB_WORKER_BIN" /usr/local/bin/wb-worker
install -d -m 0700 ~/Library/Logs/wb-daemon
install -d -m 0755 ~/Library/LaunchAgents
sed "s|@HOME@|$HOME|g" deploy/service/wb-daemon.plist > ~/Library/LaunchAgents/wb-daemon.plist
chmod 0600 ~/Library/LaunchAgents/wb-daemon.plist
```

Enroll as yourself, then delete the token file:

```
/usr/local/bin/wb-daemon enroll --token-file ~/wb-token
rm ~/wb-token
```

Then load, and check:

```
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/wb-daemon.plist
/usr/local/bin/wb-daemon status
```

Probe and report again at once (SIGHUP): `launchctl kill HUP gui/$(id -u)/wb-daemon`.
Log: `~/Library/Logs/wb-daemon/wb-daemon.log`. It holds the line that `wb-daemon` printed for exit 3 or 4.
Nothing rotates this file; remove or truncate it when it grows.
Start again after exit 3 or 4: `launchctl kickstart gui/$(id -u)/wb-daemon`.

On macOS the delay of 10 s counts from one start to the next start (`ThrottleInterval`). A daemon that
ran for a minute and is then killed may come back at once. A fast loop stays impossible.

## Rules that hold for all three

- After `wb-daemon enroll --force`, always start the service again with the command of "Start again".
  The running daemon sees the new identity and stops with exit 4.
- System unit (Linux): `/usr/local/bin` and `/etc/systemd/system`, and every folder above them, must be
  writable by root only: owned by root, with no write bit for group or others. The same holds for
  `/etc/apparmor.d` and every folder above it, where the profile of the sandbox is installed. Whoever can write
  there can replace the binary, the unit or the profile that runs as `wb-daemon`. Check with `ls -ld`; fix with
  `sudo chown root` and `sudo chmod go-w`.
- User unit and LaunchAgent: the service runs as you, so root-only directories protect little, and you do
  not need to change them. The risk is the same kind: whoever can write the directory of the binary can
  replace the program that runs as you. On a Mac where Homebrew owns `/usr/local/bin` (an Intel Mac), do
  not change the owner of that directory; install the binary into a directory that only you can write
  and use that path in the unit instead.
- Do not set a hard `LimitCORE=0` (or `ulimit -Hc 0`) for the service on Linux. The launcher of the `process`
  sandbox sets the core size limit of the worker to 1 byte, which needs a hard limit of at least 1. With a
  hard limit of 0 every sandbox fails with `core_limit`, and the node offers no `process` profile. The default
  of systemd is fine; `LimitCORE=0` is not.
- The path of your home folder can be visible to the agent in the mount table of its sandbox. If you do not
  want that, put the data directory on a file system of its own.
- The data directory keeps mode 0700. If you set `XDG_STATE_HOME` only in your shell, the service does
  not see it, and `enroll` and the service use two directories. Then give `--data-dir` in the unit too.
- A reboot or a new login starts a disabled daemon once; the server refuses it again and it stays
  stopped.

## Remove the service

First disable the node on the control plane (the Nodes page). Its identity stays valid on the disk until
you do: stopping the service does not revoke it.

Linux, user unit: `systemctl --user disable --now wb-daemon`, then delete `~/.config/systemd/user/wb-daemon.service`
and run `systemctl --user daemon-reload`.
Linux, system unit: `sudo systemctl disable --now wb-daemon`, delete `/etc/systemd/system/wb-daemon.service`,
run `sudo systemctl daemon-reload`; the user and `/var/lib/wb-daemon` stay until you remove them
(`sudo userdel wb-daemon`, and the directory by hand, after you no longer need the identity).
macOS: `launchctl bootout gui/$(id -u)/wb-daemon`, then delete `~/Library/LaunchAgents/wb-daemon.plist`.
Linux with the AppArmor profile: remove it as said in its section, after the service is stopped.
Remove `/usr/local/bin/wb-daemon` and `/usr/local/bin/wb-worker` last.
