use sha2::{Digest, Sha256};
use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

mod rar_patches;

const VERSION: &str = "libarchive-3.8.11";
const SHA256: &str = "900fe9fc7237c2b04f090f3c3648de8fe597525771f5035016537ce2d667d12b";

fn main() {
    println!("cargo:rerun-if-changed=vendor");
    println!("cargo:rerun-if-changed=rar.cmake");
    println!("cargo:rerun-if-changed=entry.c");
    println!("cargo:rerun-if-changed=rar_patches.rs");
    println!("cargo:rerun-if-env-changed=CMAKE");
    println!("cargo:rerun-if-env-changed=CMAKE_GENERATOR");
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let source = out.join(VERSION);
    let build = out.join("b");
    let release = manifest.join("vendor").join(format!("{VERSION}.tar.gz"));
    assert_eq!(
        format!("{:x}", Sha256::digest(fs::read(&release).unwrap())),
        SHA256,
        "vendored libarchive checksum mismatch"
    );

    let cmake = cmake();
    run(Command::new(&cmake)
        .current_dir(&out)
        .args(["-E", "tar", "xzf"])
        .arg(release));
    fs::write(
        source.join("libarchive/CMakeLists.txt"),
        include_bytes!("rar.cmake"),
    )
    .unwrap();
    fs::write(
        source.join("libarchive/hearth_entry.c"),
        include_bytes!("entry.c"),
    )
    .unwrap();
    rar_patches::apply(&source.join("libarchive"));

    let mut configure = Command::new(&cmake);
    configure.arg("-S").arg(&source).arg("-B").arg(&build);
    configure.arg("-DCMAKE_BUILD_TYPE=Release");
    let msvc = env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|value| value == "msvc");
    let compiler = msvc.then(|| cc::Build::new().cargo_metadata(false).get_compiler());
    if let Some(compiler) = &compiler {
        let ninja = visual_studio_tool("ninja.exe").unwrap_or_else(|| "ninja".into());
        configure.args(["-G", "Ninja"]);
        configure.arg(cmake_path("CMAKE_MAKE_PROGRAM", Path::new(&ninja)));
        configure.arg(cmake_path("CMAKE_C_COMPILER", compiler.path()));
        configure.envs(compiler.get_envs());
    }
    // The RAR readers use libarchive's own codecs, CRC32 and BLAKE2. Disable
    // optional library discovery so binaries do not depend on the build host.
    for feature in [
        "ACL",
        "XATTR",
        "TEST",
        "TAR",
        "CPIO",
        "CAT",
        "UNZIP",
        "WERROR",
        "LZ4",
        "LZO",
        "LZMA",
        "ZSTD",
        "ZLIB",
        "BZip2",
        "LIBXML2",
        "BSDXML",
        "EXPAT",
        "WIN32_XMLLITE",
        "MBEDTLS",
        "NETTLE",
        "OPENSSL",
        "MD",
        "LIBB2",
        "LIBGCC",
        "PCREPOSIX",
        "PCRE2POSIX",
        "CNG",
    ] {
        configure.arg(format!("-DENABLE_{feature}=OFF"));
    }
    configure.args([
        "-DBUILD_SHARED_LIBS=OFF",
        "-DLIBICONV_PATH=",
        "-DPOSIX_REGEX_LIB=NONE",
    ]);
    run(&mut configure);
    let jobs: usize = env::var("NUM_JOBS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(1);
    let mut compile = Command::new(&cmake);
    if let Some(compiler) = &compiler {
        compile.envs(compiler.get_envs());
    }
    run(compile
        .arg("--build")
        .arg(&build)
        .args([
            "--config",
            "Release",
            "--target",
            "archive_static",
            "--parallel",
        ])
        .arg(jobs.min(8).to_string()));
    run(Command::new(&cmake)
        .arg("--install")
        .arg(&build)
        .args(["--config", "Release", "--prefix"])
        .arg(&out));
    println!(
        "cargo:rustc-link-search=native={}",
        out.join("lib").display()
    );
    println!("cargo:rustc-link-lib=static=hearth_archive");
    if msvc {
        println!("cargo:rustc-link-lib=advapi32");
        println!("cargo:rustc-link-lib=bcrypt");
    }
}

fn run(command: &mut Command) {
    let status = command
        .status()
        .unwrap_or_else(|error| panic!("{command:?}: {error}"));
    assert!(status.success(), "{command:?} failed with {status}");
}

fn cmake() -> OsString {
    let cmake = env::var_os("CMAKE").unwrap_or_else(|| "cmake".into());
    if env::var_os("CMAKE").is_some()
        || !cfg!(windows)
        || Command::new(&cmake)
            .arg("--version")
            .output()
            .is_ok_and(|out| out.status.success())
    {
        return cmake;
    }
    // Visual Studio's CMake component can be installed without being on PATH.
    visual_studio_tool("cmake.exe").unwrap_or(cmake)
}

fn visual_studio_tool(name: &str) -> Option<OsString> {
    let vswhere = PathBuf::from(env::var_os("ProgramFiles(x86)")?)
        .join("Microsoft Visual Studio/Installer/vswhere.exe");
    let out = Command::new(vswhere)
        .args([
            "-latest",
            "-products",
            "*",
            "-requires",
            "Microsoft.VisualStudio.Component.VC.CMake.Project",
            "-utf8",
            "-find",
            &format!("**\\{name}"),
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find(|line| !line.is_empty())
        .map(Into::into)
}

fn cmake_path(name: &str, path: &Path) -> OsString {
    let mut value = OsString::from(format!("-D{name}="));
    value.push(path);
    value
}
