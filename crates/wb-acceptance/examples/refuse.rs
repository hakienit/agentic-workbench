//! The wrapper of 10C-01 and 10C-16 (docs/specs/WB-010-tasks-c.md section 9): installs a seccomp
//! filter and runs a program under it. A test program; Linux only.
//!
//! `refuse [--uid n --gid n] [--env k=v]... [--refuse name:errno]... [--our-filter errno] -- program args...`
//!
//! `--refuse` needs root (through `sudo`), because the filter is loaded without `no_new_privs`,
//! which could keep the AppArmor profile of the program away; then `--uid` leaves root again.
//! `--our-filter` installs the filter of the product (`wb_domain::seccomp`) with that error code.
//! With one `--env` the environment of the program is exactly those variables.

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("refuse: Linux only");
    std::process::exit(2);
}

#[cfg(target_os = "linux")]
fn main() {
    linux::main();
}

#[cfg(target_os = "linux")]
mod linux {
    use std::os::unix::process::CommandExt as _;
    use std::process::{Command, exit};

    fn fail(why: &str) -> ! {
        eprintln!("refuse: {why}");
        exit(2);
    }

    /// The calls of 10C-01, and one that nothing uses, as the control.
    fn number(name: &str) -> libc::c_long {
        match name {
            "landlock_create_ruleset" => libc::SYS_landlock_create_ruleset,
            "seccomp" => libc::SYS_seccomp,
            "vhangup" => libc::SYS_vhangup,
            _ => fail("unknown call name"),
        }
    }

    pub fn main() {
        let mut args = std::env::args().skip(1);
        let (mut uid, mut gid, mut ours) = (None, None, None);
        let (mut env, mut refused) = (Vec::new(), Vec::new());
        while let Some(arg) = args.next() {
            let mut value = || args.next().unwrap_or_else(|| fail("a value is missing"));
            let code = |v: String| v.parse::<u16>().unwrap_or_else(|_| fail("not a number"));
            match arg.as_str() {
                "--uid" => uid = Some(u32::from(code(value()))),
                "--gid" => gid = Some(u32::from(code(value()))),
                "--env" => env.push(value()),
                "--our-filter" => ours = Some(code(value())),
                "--refuse" => {
                    let value = value();
                    let (name, errno) = value.split_once(':').unwrap_or_else(|| fail("name:errno"));
                    refused.push((number(name), code(errno.to_owned())));
                }
                "--" => break,
                _ => fail("unknown argument"),
            }
        }
        let program = args.next().unwrap_or_else(|| fail("no program"));
        let mut command = Command::new(program);
        command.args(args);
        if !env.is_empty() {
            command.env_clear();
            command.envs(env.iter().map(|v| v.split_once('=').unwrap_or((v, ""))));
        }
        if let Some(gid) = gid {
            command.gid(gid);
        }
        if let Some(uid) = uid {
            command.uid(uid);
        }
        if !refused.is_empty() {
            install(&refused);
        }
        if let Some(errno) = ours {
            let filter = wb_domain::seccomp::filter(errno).unwrap_or_else(|_| fail("no filter"));
            for program in &filter.programs {
                seccompiler::apply_filter(program).unwrap_or_else(|_| fail("cannot filter"));
            }
        }
        let error = command.exec();
        fail(&format!("cannot run the program: {error}"));
    }

    /// Load the call number; answer each listed one with its error, allow the rest. The number of
    /// the architecture is not looked at: the program under test is of this one.
    #[allow(unsafe_code)]
    fn install(refused: &[(libc::c_long, u16)]) {
        let op = |code: u32, jt: u8, jf: u8, k: u32| libc::sock_filter {
            code: code as u16,
            jt,
            jf,
            k,
        };
        let mut program = vec![op(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, 0, 0, 0)];
        for &(number, errno) in refused {
            let number = u32::try_from(number).unwrap_or_else(|_| fail("a call number"));
            program.push(op(
                libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K,
                0,
                1,
                number,
            ));
            let answer = libc::SECCOMP_RET_ERRNO | u32::from(errno);
            program.push(op(libc::BPF_RET | libc::BPF_K, 0, 0, answer));
        }
        program.push(op(
            libc::BPF_RET | libc::BPF_K,
            0,
            0,
            libc::SECCOMP_RET_ALLOW,
        ));
        let filter = libc::sock_fprog {
            len: program.len() as u16,
            filter: program.as_mut_ptr(),
        };
        // SAFETY: `filter` points at `program`, which lives through the call; the kernel copies it
        // and writes nothing. No other thread exists.
        let done = unsafe {
            libc::syscall(
                libc::SYS_seccomp,
                libc::SECCOMP_SET_MODE_FILTER,
                0,
                &raw const filter,
            )
        };
        if done != 0 {
            fail("cannot load the filter; it needs root");
        }
    }
}
