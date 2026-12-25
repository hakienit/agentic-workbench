//! The calls to the container runtime (docs/specs/WB-010-tasks-d.md 1.2). The answers stay JSON, so
//! that what reads them is pure and tested on every system; only the client of `bollard` is Linux.
//!
//! No error of this module holds a text of the client or of the runtime: it can hold a path.

use std::io;
use std::time::Duration;

use serde_json::Value;

use super::{Runtime, Socket};

/// The API version of every call, as a path (1.2). The default of `bollard` is refused by Docker 28.
pub(super) const API_PATH: &str = "v1.41";

/// For each call.
pub(super) const TIME_LIMIT: Duration = Duration::from_secs(10);

/// A version that the runtime may print, at most this long.
const VERSION_BYTES_MAX: usize = 64;

pub(super) trait Engine {
    fn version(&self) -> io::Result<Value>;
    fn info(&self) -> io::Result<Value>;
    /// The ids of every image that is there. `None`: the runtime answered, and the types of the
    /// client cannot read it. Nothing is pulled.
    fn images(&self) -> io::Result<Option<Vec<String>>>;
    /// The answer has `Id` and `Warnings`. It never pulls an image.
    fn create(&self, name: &str, body: &Value) -> io::Result<Value>;
    /// `None`: the runtime answered "no such container", and nothing else gives it.
    fn inspect(&self, name: &str) -> io::Result<Option<Value>>;
    fn start(&self, id: &str) -> io::Result<()>;
    fn kill(&self, id: &str) -> io::Result<()>;
    /// Never with `force`.
    fn remove(&self, id: &str) -> io::Result<()>;
    /// Every container with this label, also those that do not run.
    fn list(&self, label: &str) -> io::Result<Vec<Value>>;
}

/// Whether `image` is one of `ids`, each with or without `sha256:`, and nothing shorter.
pub(super) fn is_listed(ids: &[String], image: &str) -> bool {
    fn hex(id: &str) -> &str {
        id.strip_prefix("sha256:").unwrap_or(id)
    }
    ids.iter().any(|id| hex(id) == hex(image))
}

/// The runtime behind the socket, as it says itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Found {
    pub runtime: Runtime,
    pub version: String,
    pub rootless: bool,
    /// `NCPU`: a create call with more is refused by Docker.
    pub cpus: u64,
    /// `/info` names the runtime's own seccomp profile. On podman it says so also without one.
    pub seccomp: bool,
}

/// Which runtime answers, and whether it is one that may run our containers. `Err`: the word for
/// `status`.
pub(super) fn identify(engine: &impl Engine, accept_rootful: bool) -> Result<Found, &'static str> {
    let silent = |_| "runtime_no_answer";
    let version = engine.version().map_err(silent)?;
    let info = engine.info().map_err(silent)?;
    let component = |wanted: &str| {
        version["Components"]
            .as_array()
            .is_some_and(|list| list.iter().any(|c| c["Name"] == wanted))
    };
    // ponytail: the names of the two engines are from their API, not from a measurement. A wrong
    // one refuses; the hosted Linux run shows it.
    let runtime = match (component("Podman Engine"), component("Engine")) {
        (true, false) => Runtime::Podman,
        (false, true) => Runtime::Docker,
        _ => return Err("unknown_runtime"),
    };
    let options: Vec<&str> = info["SecurityOptions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    // No answer to "rootless?" counts as rootful.
    let rootless = options.contains(&"name=rootless");
    match (runtime, rootless) {
        (Runtime::Docker, true) => return Err("rootless_docker"),
        (Runtime::Podman, false) => return Err("rootful_podman"),
        (Runtime::Docker, false) if !accept_rootful => return Err("rootful_not_accepted"),
        _ => {}
    }
    let profile = match runtime {
        Runtime::Podman => "name=seccomp,profile=default",
        Runtime::Docker => "name=seccomp,profile=builtin",
    };
    Ok(Found {
        runtime,
        version: version["Version"]
            .as_str()
            .filter(|v| v.len() <= VERSION_BYTES_MAX && v.bytes().all(|b| b.is_ascii_graphic()))
            .ok_or("unknown_runtime")?
            .to_owned(),
        rootless,
        cpus: info["NCPU"]
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or("unknown_runtime")?,
        seccomp: options.contains(&profile),
    })
}

#[cfg(target_os = "linux")]
pub(super) use linux::connect;

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::future::Future;
    use std::io::{self, Write as _};

    use bollard::errors::Error;
    use bollard::models::ContainerCreateBody;
    use bollard::query_parameters::{
        CreateContainerOptions, ListContainersOptions, ListImagesOptions,
    };
    use bollard::{ClientVersion, Docker};
    use serde::Serialize;
    use serde_json::Value;

    use super::{Engine, Socket, TIME_LIMIT};

    /// [`super::API_PATH`] in the type of the client.
    const API: ClientVersion = ClientVersion {
        major_version: 1,
        minor_version: 41,
    };

    pub struct Client {
        at: Socket,
        tokio: tokio::runtime::Runtime,
    }

    /// Nothing is sent yet. The calls block, so none of them may come from inside an async runtime.
    pub fn connect(at: &Socket) -> io::Result<Client> {
        Ok(Client {
            at: at.clone(),
            tokio: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?,
        })
    }

    fn failed(word: &'static str) -> io::Error {
        io::Error::other(word)
    }

    fn json(answer: impl Serialize) -> io::Result<Value> {
        serde_json::to_value(answer).map_err(|_| failed("container runtime: unreadable answer"))
    }

    impl Client {
        /// One call: the socket is checked, and a new connection is made, for each one.
        /// `DOCKER_HOST` is read by none of this.
        fn call<T, F>(&self, call: impl FnOnce(Docker) -> F) -> io::Result<T>
        where
            F: Future<Output = Result<T, Error>>,
        {
            let path = crate::config::socket(&self.at).map_err(failed)?;
            let path = path.to_str().ok_or_else(|| failed("socket_path"))?;
            let docker = Docker::connect_with_unix(path, TIME_LIMIT.as_secs(), &API)
                .map_err(|_| failed("container runtime: no connection"))?;
            let answer = self
                .tokio
                .block_on(async move { tokio::time::timeout(TIME_LIMIT, call(docker)).await });
            match answer {
                Ok(Ok(answer)) => Ok(answer),
                Ok(Err(_)) => Err(failed("container runtime: call failed")),
                Err(_) => Err(io::ErrorKind::TimedOut.into()),
            }
        }
    }

    /// For the daemon's log: the code of a refused call. Never the body, which can hold a path.
    fn say_refused<T>(call: &str, answer: &Result<T, Error>) {
        if let Err(Error::DockerResponseServerError { status_code, .. }) = answer {
            let line = format!("wb-daemon: container: {call} answered HTTP {status_code}");
            let _ = writeln!(io::stderr(), "{line}");
        }
    }

    /// The body in the types of the client. A key that they do not know would be dropped without a
    /// word, so what they would send is compared with what was built.
    fn typed(body: &Value) -> Option<ContainerCreateBody> {
        let typed: ContainerCreateBody = serde_json::from_value(body.clone()).ok()?;
        (serde_json::to_value(&typed).ok()? == *body).then_some(typed)
    }

    impl Engine for Client {
        fn version(&self) -> io::Result<Value> {
            json(self.call(|docker| async move { docker.version().await })?)
        }

        fn info(&self) -> io::Result<Value> {
            json(self.call(|docker| async move { docker.info().await })?)
        }

        fn images(&self) -> io::Result<Option<Vec<String>>> {
            // `all`: an image without a name, as one loaded by its id, is not left out.
            let options = ListImagesOptions {
                all: true,
                ..Default::default()
            };
            self.call(|docker| async move {
                match docker.list_images(Some(options)).await {
                    Ok(list) => Ok(Some(list.into_iter().map(|image| image.id).collect())),
                    Err(Error::JsonDataError { .. } | Error::JsonSerdeError { .. }) => {
                        let line = "wb-daemon: container: the image list is not readable";
                        let _ = writeln!(io::stderr(), "{line}");
                        Ok(None)
                    }
                    answer => {
                        say_refused("image list", &answer);
                        answer.map(|_| None)
                    }
                }
            })
        }

        fn create(&self, name: &str, body: &Value) -> io::Result<Value> {
            let body = typed(body).ok_or_else(|| failed("container runtime: create body"))?;
            let options = CreateContainerOptions {
                name: Some(name.to_owned()),
                ..Default::default()
            };
            json(self.call(|docker| async move {
                let made = docker.create_container(Some(options), body).await;
                say_refused("create", &made);
                made
            })?)
        }

        fn inspect(&self, name: &str) -> io::Result<Option<Value>> {
            let found = self.call(|docker| async move {
                match docker.inspect_container(name, None).await {
                    Err(Error::DockerResponseServerError {
                        status_code: 404, ..
                    }) => Ok(None),
                    answer => answer.map(Some),
                }
            })?;
            found.map(json).transpose()
        }

        fn start(&self, id: &str) -> io::Result<()> {
            self.call(|docker| async move { docker.start_container(id, None).await })?;
            Ok(())
        }

        fn kill(&self, id: &str) -> io::Result<()> {
            self.call(|docker| async move { docker.kill_container(id, None).await })
        }

        fn remove(&self, id: &str) -> io::Result<()> {
            self.call(|docker| async move { docker.remove_container(id, None).await })
        }

        fn list(&self, label: &str) -> io::Result<Vec<Value>> {
            let options = ListContainersOptions {
                all: true,
                filters: Some(HashMap::from([(
                    "label".to_owned(),
                    vec![label.to_owned()],
                )])),
                ..Default::default()
            };
            let found =
                self.call(|docker| async move { docker.list_containers(Some(options)).await })?;
            found.into_iter().map(json).collect()
        }
    }

    #[cfg(test)]
    mod tests {
        use bollard::models::ContainerInspectResponse;

        use super::super::super::Runtime;
        use super::super::super::inspect::{compare, tests::shown};
        use super::super::super::options::tests::asked;
        use super::*;

        /// The types of the client keep every key of the body, and read what the two runtimes
        /// answer without losing a field that the comparison reads.
        #[test]
        fn the_types_of_the_client_lose_nothing() {
            for runtime in [Runtime::Podman, Runtime::Docker] {
                let asked = asked(runtime);
                assert!(typed(&asked.body().unwrap()).is_some(), "{runtime:?}");
                let read: ContainerInspectResponse = serde_json::from_value(shown(&asked)).unwrap();
                assert_eq!(compare(&asked, &json(read).unwrap()), Ok(()), "{runtime:?}");
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub(super) use elsewhere::connect;

/// There is no container profile outside Linux: nothing answers, and so nothing is "gone".
#[cfg(not(target_os = "linux"))]
mod elsewhere {
    use std::io;

    use serde_json::Value;

    use super::{Engine, Socket};

    pub enum Client {}

    pub fn connect(_: &Socket) -> io::Result<Client> {
        Err(io::ErrorKind::Unsupported.into())
    }

    impl Engine for Client {
        fn version(&self) -> io::Result<Value> {
            match *self {}
        }
        fn info(&self) -> io::Result<Value> {
            match *self {}
        }
        fn images(&self) -> io::Result<Option<Vec<String>>> {
            match *self {}
        }
        fn create(&self, _: &str, _: &Value) -> io::Result<Value> {
            match *self {}
        }
        fn inspect(&self, _: &str) -> io::Result<Option<Value>> {
            match *self {}
        }
        fn start(&self, _: &str) -> io::Result<()> {
            match *self {}
        }
        fn kill(&self, _: &str) -> io::Result<()> {
            match *self {}
        }
        fn remove(&self, _: &str) -> io::Result<()> {
            match *self {}
        }
        fn list(&self, _: &str) -> io::Result<Vec<Value>> {
            match *self {}
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use serde_json::json;

    use super::*;

    /// Answers `/version` and `/info` only.
    struct Says(Value, Value);

    impl Engine for Says {
        fn version(&self) -> io::Result<Value> {
            Ok(self.0.clone())
        }
        fn info(&self) -> io::Result<Value> {
            Ok(self.1.clone())
        }
        fn images(&self) -> io::Result<Option<Vec<String>>> {
            unreachable!()
        }
        fn create(&self, _: &str, _: &Value) -> io::Result<Value> {
            unreachable!()
        }
        fn inspect(&self, _: &str) -> io::Result<Option<Value>> {
            unreachable!()
        }
        fn start(&self, _: &str) -> io::Result<()> {
            unreachable!()
        }
        fn kill(&self, _: &str) -> io::Result<()> {
            unreachable!()
        }
        fn remove(&self, _: &str) -> io::Result<()> {
            unreachable!()
        }
        fn list(&self, _: &str) -> io::Result<Vec<Value>> {
            unreachable!()
        }
    }

    fn says(name: &str, options: &[&str]) -> Says {
        Says(
            json!({"Version": "4.9.3", "Components": [{"Name": name}, {"Name": "Conmon"}]}),
            json!({"SecurityOptions": options, "NCPU": 4}),
        )
    }

    #[test]
    fn only_rootless_podman_and_accepted_rootful_docker() {
        let podman = ["name=seccomp,profile=default", "name=rootless"];
        let docker = ["name=apparmor", "name=seccomp,profile=builtin"];
        let found = identify(&says("Podman Engine", &podman), false).unwrap();
        assert_eq!(
            found,
            Found {
                runtime: Runtime::Podman,
                version: "4.9.3".to_owned(),
                rootless: true,
                cpus: 4,
                seccomp: true
            }
        );
        let found = identify(&says("Engine", &docker), true).unwrap();
        assert_eq!((found.runtime, found.rootless), (Runtime::Docker, false));
        for (name, options, accept, reason) in [
            ("Engine", &docker[..], false, "rootful_not_accepted"),
            ("Engine", &["name=rootless"], true, "rootless_docker"),
            ("Podman Engine", &docker, true, "rootful_podman"),
            // No answer to "rootless?" is rootful.
            ("Podman Engine", &[], true, "rootful_podman"),
            ("Something", &podman, true, "unknown_runtime"),
        ] {
            assert_eq!(
                identify(&says(name, options), accept),
                Err(reason),
                "{name}"
            );
        }
        // A profile that is not the runtime's own one.
        let other = ["name=rootless", "name=seccomp,profile=unconfined"];
        assert!(
            !identify(&says("Podman Engine", &other), false)
                .unwrap()
                .seccomp
        );
    }

    #[test]
    fn an_image_is_listed_only_by_its_whole_id() {
        let hex = "a".repeat(64);
        let image = format!("sha256:{hex}");
        assert!(is_listed(&["x".into(), image.clone()], &image));
        assert!(is_listed(std::slice::from_ref(&hex), &image));
        for ids in [vec![], vec!["b".repeat(64)], vec![hex[..12].to_owned()]] {
            assert!(!is_listed(&ids, &image), "{ids:?}");
        }
    }

    #[test]
    fn a_runtime_that_does_not_answer_has_its_own_word() {
        struct Silent;
        impl Engine for Silent {
            fn version(&self) -> io::Result<Value> {
                Err(io::ErrorKind::TimedOut.into())
            }
            fn info(&self) -> io::Result<Value> {
                unreachable!()
            }
            fn images(&self) -> io::Result<Option<Vec<String>>> {
                unreachable!()
            }
            fn create(&self, _: &str, _: &Value) -> io::Result<Value> {
                unreachable!()
            }
            fn inspect(&self, _: &str) -> io::Result<Option<Value>> {
                unreachable!()
            }
            fn start(&self, _: &str) -> io::Result<()> {
                unreachable!()
            }
            fn kill(&self, _: &str) -> io::Result<()> {
                unreachable!()
            }
            fn remove(&self, _: &str) -> io::Result<()> {
                unreachable!()
            }
            fn list(&self, _: &str) -> io::Result<Vec<Value>> {
                unreachable!()
            }
        }
        // The word after which the daemon asks again soon.
        assert_eq!(identify(&Silent, true), Err("runtime_no_answer"));
    }

    #[test]
    fn a_missing_answer_is_a_refusal() {
        let version = json!({"Version": "1", "Components": [{"Name": "Engine"}]});
        for info in [json!({}), json!({"NCPU": 0})] {
            assert_eq!(
                identify(&Says(version.clone(), info), true),
                Err("unknown_runtime")
            );
        }
        for version in [
            json!({"Components": [{"Name": "Engine"}]}),
            json!({"Version": "a b", "Components": [{"Name": "Engine"}]}),
            json!({"Version": "1"}),
        ] {
            assert_eq!(
                identify(&Says(version, json!({"NCPU": 1})), true),
                Err("unknown_runtime")
            );
        }
    }
}
