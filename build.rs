// SPDX-License-Identifier: GPL-3.0-or-later
//! Compiles the C++ bridge against Ladybird's headers, and links it with the engine's shared libraries.
//!
//! scripts/setup-engine.sh prepares what this needs: third_party/ladybird, build/gen and engine.
use std::{env, path::PathBuf, process::Command, thread};

const LIBRARIES: [&str; 11] =
    ["webview", "webcommon", "ipc", "core", "gfx", "url", "http", "compositing", "unicode", "ak", "gamepad"];

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let dir = |name: &str, default: &str| {
        println!("cargo:rerun-if-env-changed={name}");
        env::var(name).map(PathBuf::from).unwrap_or_else(|_| root.join(default))
    };
    let ladybird = dir("GLOBE_LADYBIRD", "third_party/ladybird");
    let generated = dir("GLOBE_GENERATED", "build/gen");
    let engine = dir("GLOBE_ENGINE_LIB", "engine/lib");
    println!("cargo:rerun-if-changed=bridge");
    // Another release of the engine has other classes and messages.
    println!("cargo:rerun-if-changed={}", generated.join("HubClientDefaults.h").display());

    // These have to match how the engine was built, as they change the layout of its classes.
    let mut flags: Vec<String> = "-std=c++23 -O2 -fno-exceptions -fno-omit-frame-pointer -ffp-contract=off \
        -fstrict-flex-arrays=2 -fstack-protector-strong -fsigned-char -ftrivial-auto-var-init=zero \
        -fvisibility-inlines-hidden -fconstexpr-steps=16777216 -fPIC -w -D_FILE_OFFSET_BITS=64 \
        -DLADYBIRD_HAS_UPDATE_CHECK -DUSE_VULKAN=1 -DUSE_VULKAN_DMABUF_IMAGES=1"
        .split_whitespace().map(String::from).collect();
    flags.extend(match env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
        "x86_64" => vec!["-march=x86-64-v2"],
        "aarch64" => vec!["-march=armv8-a", "-moutline-atomics"],
        other => panic!("Ladybird has no engine for {other}"),
    }.into_iter().map(String::from));
    for base in [&ladybird, &generated] {
        for sub in ["", "Libraries", "Services"] {
            flags.push(format!("-I{}", base.join(sub).display()));
        }
    }
    for path in pkg_config::Config::new().cargo_metadata(false).probe("gtk4").unwrap().include_paths {
        flags.push(format!("-I{}", path.display()));
    }

    // GTK keeps these parts of Wayland to itself.
    let mut protocols = Vec::new();
    let folder = pkg_config::get_variable("wayland-protocols", "pkgdatadir").expect("wayland-protocols is needed");
    for name in ["pointer-constraints", "relative-pointer"] {
        let protocol = format!("{folder}/unstable/{name}/{name}-unstable-v1.xml");
        for (what, ending) in [("client-header", "h"), ("private-code", "c")] {
            let made = out.join(name).with_extension(ending);
            assert!(Command::new("wayland-scanner").arg(what).arg(&protocol).arg(&made).status().expect("wayland-scanner is needed").success());
        }
        protocols.push(out.join(name).with_extension("c"));
    }
    flags.push(format!("-I{}", out.display()));

    let sources = [
        root.join("bridge/pointer_lock.cpp"),
        root.join("bridge/bridge.cpp"),
        root.join("bridge/event_loop.cpp"),
        generated.join("Services/Hub/HubClientEndpoint.cpp"),
        generated.join("Services/Hub/HubServerEndpoint.cpp"),
    ];
    let compiler = env::var("CXX").unwrap_or_else(|_| "clang++".into());
    let jobs: Vec<_> = sources.into_iter().map(|source| {
        let object = out.join(source.file_stem().unwrap()).with_extension("o");
        let mut command = Command::new(&compiler);
        command.args(&flags).arg("-c").arg(&source).arg("-o").arg(&object);
        (object, thread::spawn(move || command.status().expect("clang++ is needed").success()))
    }).collect();
    let c_compiler = env::var("CC").unwrap_or_else(|_| "clang".into());
    let protocols: Vec<_> = protocols.into_iter().map(|source| {
        let object = source.with_extension("o");
        assert!(Command::new(&c_compiler).args(["-O2", "-fPIC", "-c"]).arg(&source).arg("-o").arg(&object).status().expect("clang is needed").success());
        object
    }).collect();
    let mut archive = Command::new("ar");
    archive.arg("crs").arg(out.join("libglobe_bridge.a"));
    for (object, job) in jobs {
        assert!(job.join().unwrap(), "compiling the bridge failed");
        archive.arg(object);
    }
    archive.args(protocols);
    assert!(archive.status().unwrap().success());

    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=globe_bridge");
    println!("cargo:rustc-link-search=native={}", engine.display());
    for library in LIBRARIES {
        println!("cargo:rustc-link-lib=dylib=lagom-{library}");
    }
    println!("cargo:rustc-link-lib=dylib=curl");
    println!("cargo:rustc-link-lib=dylib=wayland-client");
    println!("cargo:rustc-link-lib=dylib=stdc++");
    println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN/../lib,-rpath,$ORIGIN/../../engine/lib,--allow-shlib-undefined");
}
