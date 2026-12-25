//! `filesystem.deny` translated to its places (tasks section 3.3). Pure: what stands on the host
//! comes in through `look`. The daemon calls it at admission, so the translation exists once.

use std::collections::{BTreeSet, VecDeque};
use std::ffi::OsString;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};

use super::plan::{ETC, Host, overlaps};

/// What exists inside for a reason of its own, besides the files of `/etc` and the two programs.
const INSIDE: [&str; 9] = [
    "/usr", "/bin", "/sbin", "/lib", "/lib64", "/tmp", "/proc", "/dev", "/work",
];
/// The list of the places travels in one variable.
const TEXT_MAX: usize = 64 * 1024;
/// As many links as the kernel follows.
const LINKS_MAX: u32 = 40;

/// What stands at a path of the host, with its identity; a link is not followed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub dev: u64,
    pub ino: u64,
    pub kind: Host,
}

/// The `look` of a real run. `None`: nothing is there, or we may not look. A path with a place
/// inside is then refused, because the place does not stand; an entry without one passes.
pub fn look(path: &Path) -> Option<Node> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    let kind = meta.file_type();
    Some(Node {
        dev: meta.dev(),
        ino: meta.ino(),
        kind: if kind.is_dir() {
            Host::Folder
        } else if kind.is_file() {
            Host::File
        } else if kind.is_symlink() {
            Host::Link(std::fs::read_link(path).ok()?)
        } else {
            Host::Other
        },
    })
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Places {
    /// The host path of every entry (rule 1), for the set of denied files.
    pub hosts: Vec<PathBuf>,
    /// The places in the copy, relative to it. No place lies below another one.
    pub copy: BTreeSet<PathBuf>,
    /// The places below a `readOnly` entry, which are host paths.
    pub read_only: BTreeSet<PathBuf>,
}

impl Places {
    /// The places as the launcher gets them ([`super::Launch::denied`]).
    pub fn inside(&self) -> Vec<PathBuf> {
        let copy = self.copy.iter().map(|p| Path::new("/work/repo").join(p));
        copy.chain(self.read_only.iter().cloned()).collect()
    }
}

/// A path as the kernel would resolve it, as far as it exists.
struct Resolved {
    path: PathBuf,
    /// The identity of each thing that was met on the way.
    met: Vec<(u64, u64)>,
    /// The identity of the path itself, if it exists.
    end: Option<(u64, u64)>,
    links: u32,
}

/// `None`: too many links.
fn resolve(path: &Path, look: &dyn Fn(&Path) -> Option<Node>) -> Option<Resolved> {
    let parts = |p: &Path| {
        p.components()
            .filter(|c| matches!(c, Component::Normal(_) | Component::ParentDir))
            .map(|c| c.as_os_str().to_owned())
            .collect::<VecDeque<OsString>>()
    };
    let mut left = parts(path);
    let mut out = Resolved {
        path: "/".into(),
        met: Vec::new(),
        end: None,
        links: 0,
    };
    while let Some(part) = left.pop_front() {
        if part == ".." {
            out.path.pop();
            out.end = look(&out.path).map(|n| (n.dev, n.ino));
            continue;
        }
        let next = out.path.join(&part);
        match look(&next) {
            Some(Node {
                kind: Host::Link(target),
                ..
            }) => {
                out.links += 1;
                if out.links > LINKS_MAX {
                    return None;
                }
                if target.is_absolute() {
                    out.path = "/".into();
                }
                let mut with_target = parts(&target);
                with_target.append(&mut left);
                left = with_target;
            }
            Some(node) => {
                out.path = next;
                out.met.push((node.dev, node.ino));
                out.end = Some((node.dev, node.ino));
            }
            None => {
                out.path = next;
                out.path.extend(&left);
                out.end = None;
                break;
            }
        }
    }
    Some(out)
}

/// `repo`: the resolved path of the repository. `read_only`: the entries as they are mounted.
/// `programs`: `wb-worker` and the adapter program. `None`: the policy cannot be enforced.
pub fn translate(
    deny: &[String],
    repo: &Path,
    read_only: &[PathBuf],
    programs: &[&Path],
    look: &dyn Fn(&Path) -> Option<Node>,
) -> Option<Places> {
    let copy_inside = Path::new("/work/repo");
    let identity = |p: &Path| look(p).map(|n| (n.dev, n.ino));
    let mut places = Places::default();
    for entry in deny.iter().map(Path::new) {
        // Admission compares by parts, so `a//b`, `a/./b` and `a/b/` pass it; the launcher takes
        // none of them.
        let entry: PathBuf = entry.components().collect();
        let entry = entry.as_path();
        // At or above the copy.
        if !entry.is_absolute() || copy_inside.starts_with(entry) {
            return None;
        }
        // Rule 1.
        let host = entry
            .strip_prefix(copy_inside)
            .map_or_else(|_| entry.to_owned(), |rest| repo.join(rest));
        let resolved = resolve(&host, look)?;
        // Rule 3, and no entry at or above the repository or a `readOnly` entry.
        for root in std::iter::once(repo).chain(read_only.iter().map(PathBuf::as_path)) {
            let above = root.starts_with(&host)
                || root.starts_with(&resolved.path)
                || resolved
                    .end
                    .is_some_and(|end| root.ancestors().any(|a| identity(a) == Some(end)));
            let meets = resolved.path.starts_with(root)
                || identity(root).is_some_and(|id| resolved.met.contains(&id));
            if above || (meets && !host.starts_with(root)) {
                return None;
            }
        }
        // Rule 2.
        let in_copy = host.strip_prefix(repo).ok();
        let below_read_only = read_only.iter().any(|folder| host.starts_with(folder));
        if let Some(rest) = in_copy {
            places.copy.insert(rest.to_owned());
        }
        if below_read_only {
            places.read_only.insert(host.clone());
        }
        if in_copy.is_some() || below_read_only {
            // The place exists and no part of it is a link.
            if resolved.links != 0 || resolved.end.is_none() {
                return None;
            }
        } else {
            // Rule 4: without a place nothing is needed, unless the path exists inside anyway.
            let inside = INSIDE.iter().chain(&ETC).map(Path::new);
            let mut inside = inside.chain(programs.iter().copied());
            if inside.any(|there| overlaps(&host, there) || overlaps(&resolved.path, there)) {
                return None;
            }
        }
        places.hosts.push(host);
    }
    keep_upper(&mut places.copy);
    keep_upper(&mut places.read_only);
    let text: usize = places.inside().iter().map(|p| p.as_os_str().len()).sum();
    (text <= TEXT_MAX).then_some(places)
}

/// Drops every path that lies below another one: the mask of the upper one hides it.
pub fn keep_upper(paths: &mut BTreeSet<PathBuf>) {
    let mut upper: Option<PathBuf> = None;
    // Sorted by components, so what holds a path comes right before all it holds.
    paths.retain(|path| {
        let held = upper.as_ref().is_some_and(|u| path.starts_with(u));
        if !held {
            upper = Some(path.clone());
        }
        !held
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const REPO: &str = "/home/u/repo";

    /// A host with these folders, files and links (`path`, `target`). The identity of a path is its
    /// place in the list; `same` gives a second name the identity of a first one.
    fn host(
        folders: &[&str],
        files: &[&str],
        links: &[(&str, &str)],
        same: &[(&str, &str)],
    ) -> HashMap<PathBuf, Node> {
        let mut out = HashMap::new();
        let all = folders.iter().map(|p| (*p, Host::Folder));
        let all = all.chain(files.iter().map(|p| (*p, Host::File)));
        let all = all.chain(links.iter().map(|(p, t)| (*p, Host::Link(t.into()))));
        for (number, (path, kind)) in all.enumerate() {
            let node = Node {
                dev: 1,
                ino: number as u64 + 10,
                kind,
            };
            out.insert(PathBuf::from(path), node);
        }
        for (second, first) in same {
            let node = out[Path::new(first)].clone();
            out.insert(PathBuf::from(second), node);
        }
        out
    }

    fn usual() -> HashMap<PathBuf, Node> {
        host(
            &[
                "/home",
                "/home/u",
                REPO,
                "/home/u/repo/sub",
                "/home/u/ref",
                "/home/u/ref/dir",
                "/etc",
                "/srv",
                "/mnt",
                "/opt",
            ],
            &[
                "/home/u/repo/.env",
                "/home/u/repo/sub/key",
                "/home/u/ref/secret",
                "/home/u/ref/dir/key",
                "/etc/passwd",
                "/etc/shadow",
                "/srv/other",
                "/opt/cli",
            ],
            &[
                ("/alias", "/home/u"),
                ("/home/u/repo/link", "sub"),
                ("/home/u/repo/out", "/srv"),
                ("/srv/in", "/home/u/repo/sub"),
                ("/loop", "/loop"),
                ("/srv/etc", "../etc"),
            ],
            // A second mount of the repository, and of its parent: the same things under other names.
            &[
                ("/mnt/repo", REPO),
                ("/mnt/repo/.env", "/home/u/repo/.env"),
                ("/mnt/home", "/home/u"),
                ("/mnt/home/repo", REPO),
                ("/mnt/home/repo/.env", "/home/u/repo/.env"),
                ("/mnt/home/ref", "/home/u/ref"),
                ("/mnt/home/ref/secret", "/home/u/ref/secret"),
            ],
        )
    }

    fn places(deny: &[&str], read_only: &[&str]) -> Option<Places> {
        let fs = usual();
        let deny: Vec<String> = deny.iter().map(|d| (*d).to_owned()).collect();
        let read_only: Vec<PathBuf> = read_only.iter().map(PathBuf::from).collect();
        let programs = [Path::new("/opt/cli")];
        let look = |p: &Path| fs.get(p).cloned();
        translate(&deny, Path::new(REPO), &read_only, &programs, &look)
    }

    fn set(paths: &[&str]) -> BTreeSet<PathBuf> {
        paths.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn an_entry_gets_every_place_under_both_of_its_names() {
        for written in ["/work/repo/.env", "/home/u/repo/.env"] {
            let got = places(&[written], &[]).unwrap();
            assert_eq!(got.copy, set(&[".env"]), "{written}");
            assert!(got.read_only.is_empty());
            assert_eq!(got.hosts, [PathBuf::from("/home/u/repo/.env")]);
            assert_eq!(got.inside(), [PathBuf::from("/work/repo/.env")]);
            // The repository also below a `readOnly` entry: the host path is denied too.
            let got = places(&[written], &["/home/u"]).unwrap();
            assert_eq!(got.copy, set(&[".env"]), "{written}");
            assert_eq!(got.read_only, set(&["/home/u/repo/.env"]), "{written}");
        }
        let got = places(&["/home/u/ref/secret"], &["/home/u/ref"]).unwrap();
        assert_eq!(got.read_only, set(&["/home/u/ref/secret"]));
        assert!(got.copy.is_empty());
    }

    #[test]
    fn another_spelling_of_a_path_gives_the_clean_one() {
        for written in [
            "/work/repo//.env",
            "/work/repo/./.env",
            "/work/repo/.env/",
            "/home/u//repo/./.env/",
        ] {
            let got = places(&[written], &[]).expect(written);
            assert_eq!(got.hosts[0].as_os_str(), "/home/u/repo/.env", "{written}");
            assert_eq!(got.inside()[0].as_os_str(), "/work/repo/.env", "{written}");
        }
    }

    #[test]
    fn a_place_below_another_one_is_covered_by_it() {
        let got = places(
            &["/work/repo/sub/key", "/work/repo/sub", "/work/repo/.env"],
            &[],
        )
        .unwrap();
        assert_eq!(got.copy, set(&[".env", "sub"]));
        assert_eq!(got.hosts.len(), 3, "the set of denied files gets them all");
    }

    #[test]
    fn another_name_for_the_same_place_is_refused() {
        for written in [
            "/alias/repo/.env",
            "/mnt/repo/.env",
            "/mnt/home/repo/.env",
            "/srv/in/key",
            "/loop/x",
        ] {
            assert_eq!(places(&[written], &[]), None, "{written}");
        }
        for written in ["/alias/ref/secret", "/mnt/home/ref/secret"] {
            assert_eq!(places(&[written], &["/home/u/ref"]), None, "{written}");
        }
    }

    #[test]
    fn an_entry_at_or_above_the_repository_or_a_read_only_entry_is_refused() {
        for written in [
            "/",
            "/work",
            "/work/repo",
            REPO,
            "/home/u",
            "/home",
            // Above, under another name: a link and a second mount.
            "/alias",
            "/mnt/home",
            "/mnt/repo",
            "relative",
        ] {
            assert_eq!(places(&[written], &[]), None, "{written}");
        }
        let read_only = &["/home/u/ref"];
        assert_eq!(places(&["/home/u/ref"], read_only), None);
    }

    #[test]
    fn a_place_that_is_missing_or_behind_a_link_is_refused() {
        for written in [
            "/work/repo/none",
            "/work/repo/link",
            "/work/repo/link/key",
            "/work/repo/out",
        ] {
            assert_eq!(places(&[written], &[]), None, "{written}");
        }
        assert_eq!(places(&["/home/u/ref/none"], &["/home/u/ref"]), None);
    }

    #[test]
    fn a_place_behind_a_closed_folder_is_refused_and_an_entry_without_one_is_not() {
        use std::os::unix::fs::PermissionsExt;
        // Beside this test program: a real folder below nothing that exists inside the sandbox.
        let program = std::env::current_exe().unwrap().canonicalize().unwrap();
        let folder = format!("wb-closed-{}", std::process::id());
        let root = program.parent().unwrap().join(folder);
        let closed = ["repo", "ref", "other"].map(|name| root.join(name).join("closed"));
        for folder in &closed {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("key"), "").unwrap();
        }
        let set_mode = |mode| {
            for folder in &closed {
                std::fs::set_permissions(folder, PermissionsExt::from_mode(mode)).unwrap();
            }
        };
        set_mode(0o000);

        let (repo, read_only) = (root.join("repo"), [root.join("ref")]);
        let [in_repo, in_ref, other] = closed.each_ref().map(|folder| {
            let deny = [folder.join("key").display().to_string()];
            translate(&deny, &repo, &read_only, &[], &look)
        });
        let looked = look(&closed[2].join("key")).is_some();

        set_mode(0o700);
        // Root looks all the same.
        if !looked {
            assert_eq!((in_repo, in_ref), (None, None));
            let other = other.expect("an entry without a place");
            assert_eq!(other.hosts, [closed[2].join("key")]);
            assert!(other.inside().is_empty());
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_entry_without_a_place_needs_nothing_unless_the_path_is_inside_anyway() {
        for written in ["/etc/shadow", "/srv/other", "/srv/none", "/root/x"] {
            let got = places(&[written], &[]).expect(written);
            assert_eq!(got.hosts, [PathBuf::from(written)]);
            assert!(got.inside().is_empty(), "{written}");
        }
        for written in [
            "/etc",
            "/etc/passwd",
            "/usr/share",
            "/lib64",
            "/tmp/x",
            "/proc",
            "/dev/shm",
            "/work/home/x",
            "/opt",
            "/opt/cli",
            // Only as resolved.
            "/srv/etc/passwd",
        ] {
            assert_eq!(places(&[written], &[]), None, "{written}");
        }
    }

    /// WB-010 part D, 1.4: a home folder behind a link into `/var` has no place and nothing inside,
    /// so the entry passes.
    #[test]
    fn an_entry_below_a_home_that_links_into_var_is_translated() {
        let host = host(
            &[
                "/var",
                "/var/home",
                "/var/home/u",
                "/var/home/u/.ssh",
                "/srv",
                "/srv/repo",
            ],
            &[],
            &[("/home", "/var/home")],
            &[],
        );
        let look = |p: &Path| host.get(p).cloned();
        let entry = "/home/u/.ssh".to_owned();
        let places = translate(&[entry], Path::new("/srv/repo"), &[], &[], &look).unwrap();
        assert!(places.copy.is_empty());
    }
}
