// Compile proto/ with protox (pure Rust, no protoc) into a FileDescriptorSet, then:
// - prost-build generates the message types (service code too with feature `grpc`);
// - pbjson-build generates the protobuf JSON mapping (serde impls);
// - the encoded descriptor is embedded as `FILE_DESCRIPTOR_SET` (source of the per-method allowlist).
use protox::prost::Message;
use std::{env, fs, path::PathBuf};

const PACKAGE: &str = ".workbench.node.v1";
const FILES: &[&str] = &[
    "workbench/node/v1/artifact.proto",
    "workbench/node/v1/command.proto",
    "workbench/node/v1/event.proto",
    "workbench/node/v1/gateway.proto",
    "workbench/node/v1/worker_ipc.proto",
];

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../proto");
    println!("cargo:rerun-if-changed={}", root.display());
    println!("cargo:rerun-if-changed=build.rs");

    // Imports included (the well-known types the files use); source info left out so that
    // comments do not change the descriptor bytes.
    let fds = protox::Compiler::new([&root])
        .expect("protox include path")
        .include_imports(true)
        .include_source_info(false)
        .open_files(FILES)
        .expect("protox compile")
        .file_descriptor_set();
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let bytes = fds.encode_to_vec();
    fs::write(out.join("workbench.fds.bin"), &bytes).unwrap();

    let mut config = prost_build::Config::new();
    // Well-known types come from pbjson-types, which carries their JSON mapping.
    config
        .compile_well_known_types()
        .extern_path(".google.protobuf", "::pbjson_types")
        // Hand-written redacting Debug in lib.rs: these messages hold a secret.
        .skip_debug([
            ".workbench.node.v1.EnrollRequest",
            ".workbench.node.v1.FetchSecretResponse",
        ]);

    // RPC `Connect` would collide with the generated client `connect(dst)` (E0592, SP-03).
    #[cfg(feature = "grpc")]
    {
        assert!(env::var_os("CARGO_FEATURE_GRPC").is_some());
        tonic_prost_build::configure()
            .build_client(true)
            .build_server(true)
            .build_transport(false)
            .compile_fds_with_config(fds, config)
            .expect("tonic-prost-build");
    }
    #[cfg(not(feature = "grpc"))]
    config.compile_fds(fds).expect("prost-build");

    pbjson_build::Builder::new()
        .register_descriptors(&bytes)
        .expect("pbjson descriptors")
        // D10: the two messages that hold a secret get no JSON mapping (no Serialize/Deserialize).
        .exclude([
            ".workbench.node.v1.EnrollRequest",
            ".workbench.node.v1.FetchSecretResponse",
        ])
        .build(&[PACKAGE])
        .expect("pbjson-build");
}
