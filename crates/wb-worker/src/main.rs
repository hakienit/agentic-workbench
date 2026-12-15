//! `wb-worker`: `--version` only at M1 (docs/specs/WB-003-tasks.md 2.4).

const USAGE: &str = "usage: wb-worker <command>\n\n  --version                                       print the version\n";

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 1 && args[0] == "--version" {
        println!("wb-worker {}", env!("CARGO_PKG_VERSION"));
    } else {
        eprint!("{USAGE}");
        std::process::exit(2);
    }
}
