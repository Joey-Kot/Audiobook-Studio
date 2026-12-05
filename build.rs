use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=scripts/build-media.sh");
    println!("cargo:rerun-if-changed=native/audio.c");
    println!("cargo:rerun-if-env-changed=AUDIOBOOK_STUDIO_MEDIA_CACHE");

    let target = env::var("TARGET").expect("Cargo did not set the target");
    let media =
        PathBuf::from(env::var_os("OUT_DIR").expect("Cargo did not set OUT_DIR")).join("media");
    let mut bridge = cc::Build::new();
    let compiler = bridge.get_compiler();
    let archiver = bridge.get_archiver();
    let status = Command::new("bash")
        .arg("scripts/build-media.sh")
        .arg(&target)
        .arg(&media)
        .arg(compiler.path())
        .arg(archiver.get_program())
        .status()
        .expect("Bash is required to build the embedded audio libraries");
    assert!(
        status.success(),
        "Could not build the embedded audio libraries"
    );

    bridge
        .include(media.join("include"))
        .file("native/audio.c")
        .flag_if_supported("-std=c11")
        .compile("audiobook_studio_audio");
    println!(
        "cargo:rustc-link-search=native={}",
        media.join("lib").display()
    );
    for library in ["avformat", "avcodec", "swresample", "avutil", "mp3lame"] {
        println!("cargo:rustc-link-lib=static={library}");
    }
    // The self-contained musl libc supplies the math symbols.
    if !target.ends_with("-linux-musl") {
        println!("cargo:rustc-link-lib=m");
    }
    if target.ends_with("-windows-gnullvm") {
        println!("cargo:rustc-link-lib=bcrypt");
    }
}
