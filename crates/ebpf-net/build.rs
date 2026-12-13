use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn arch_include_dir() -> Option<&'static str> {
    let candidates = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86_64") => ["/usr/include/x86_64-linux-gnu", "/usr/include"],
        Ok("aarch64") => ["/usr/include/aarch64-linux-gnu", "/usr/include"],
        _ => ["/usr/include", "/usr/include/x86_64-linux-gnu"],
    };
    candidates.into_iter().find(|p| Path::new(p).is_dir())
}

fn main() {
    println!("cargo:rerun-if-changed=bpf/common.h");
    println!("cargo:rerun-if-changed=bpf/maps.h");
    println!("cargo:rerun-if-changed=bpf/eval.h");
    println!("cargo:rerun-if-changed=bpf/operator_egress.bpf.c");
    println!("cargo:rerun-if-env-changed=OPENCODER_EBPF_PREBUILT");
    println!("cargo:rerun-if-env-changed=CLANG");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR set"));
    let out_obj = out_dir.join("operator_egress.bpf.o");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        std::fs::write(&out_obj, []).expect("write empty non-linux bpf stub");
        return;
    }

    if let Ok(prebuilt) = env::var("OPENCODER_EBPF_PREBUILT") {
        std::fs::copy(&prebuilt, &out_obj).unwrap_or_else(|e| {
            panic!("failed to copy OPENCODER_EBPF_PREBUILT '{prebuilt}': {e}")
        });
        return;
    }

    let clang = env::var("CLANG").unwrap_or_else(|_| "clang".to_owned());
    let target_macro = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "-D__TARGET_ARCH_arm64",
        _ => "-D__TARGET_ARCH_x86",
    };

    let mut cmd = Command::new(&clang);
    cmd.args([
        "-target",
        "bpf",
        "-O2",
        "-g",
        "-Wall",
        "-Werror",
        target_macro,
        "-Ibpf",
    ]);
    if let Some(inc) = arch_include_dir() {
        cmd.arg(format!("-I{inc}"));
    }
    cmd.args(["-c", "bpf/operator_egress.bpf.c", "-o"])
        .arg(&out_obj);

    let output = cmd.output().unwrap_or_else(|e| {
        panic!("failed to invoke '{clang}' to compile eBPF CO-RE program: {e}")
    });
    if !output.status.success() {
        panic!(
            "clang failed compiling bpf/operator_egress.bpf.c (status {:?}):\nstdout:\n{}\nstderr:\n{}",
            output.status.code(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
