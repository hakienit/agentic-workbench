// No protoc on the machine: compile the proto with protox (pure Rust) into a
// FileDescriptorSet, then feed tonic-prost-build. The same descriptor is embedded
// in the binary so the RPC allowlist is generated from it at runtime.
use prost::Message;
use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=proto/spike.proto");
    let fds = protox::compile(["proto/spike.proto"], ["proto"]).expect("protox");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    fs::write(out.join("spike.fds.bin"), fds.encode_to_vec()).unwrap();
    tonic_prost_build::configure()
        .build_client(true)
        .build_server(true)
        // rpc Connect would collide with the generated NodeGatewayClient::connect(dst) (E0592).
        .build_transport(false)
        .compile_fds(fds)
        .expect("compile_fds");
}
