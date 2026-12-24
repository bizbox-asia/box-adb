use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=BOX_ADB_AGENT_DIR");
    println!("cargo:rustc-check-cfg=cfg(box_embedded_agent)");
    println!("cargo:rustc-check-cfg=cfg(box_embedded_agent_x86_64)");
    let Some(input) = env::var_os("BOX_ADB_AGENT_DIR").map(PathBuf::from) else {
        return;
    };
    let output = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    for name in ["classes.dex", "libbox_agent.so", "agent-id"] {
        let source = input.join(name);
        println!("cargo:rerun-if-changed={}", source.display());
        fs::copy(&source, output.join(name))
            .unwrap_or_else(|error| panic!("copy {}: {error}", source.display()));
    }
    // Optional x86_64 build of the agent for emulator system images.
    let x86_64 = input.join("libbox_agent_x86_64.so");
    if x86_64.is_file() {
        println!("cargo:rerun-if-changed={}", x86_64.display());
        fs::copy(&x86_64, output.join("libbox_agent_x86_64.so"))
            .unwrap_or_else(|error| panic!("copy {}: {error}", x86_64.display()));
        println!("cargo:rustc-cfg=box_embedded_agent_x86_64");
    }
    let id = fs::read_to_string(output.join("agent-id")).expect("read agent-id");
    let id = id.trim();
    assert!(
        id.len() == 24
            && id
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        "agent-id must contain 24 lowercase hexadecimal digits"
    );
    println!("cargo:rustc-env=BOX_ADB_EMBEDDED_ID={id}");
    println!("cargo:rustc-cfg=box_embedded_agent");
}
