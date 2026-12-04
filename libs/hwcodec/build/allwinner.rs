use std::{
    env, fs,
    path::{Path, PathBuf},
};

pub(super) fn build(builder: &mut cc::Build, backend: &Path) -> PathBuf {
    let supported = [
        ("CARGO_CFG_TARGET_ARCH", "aarch64"),
        ("CARGO_CFG_TARGET_OS", "linux"),
        ("CARGO_CFG_TARGET_ENV", "gnu"),
        ("CARGO_CFG_TARGET_ENDIAN", "little"),
        ("CARGO_CFG_TARGET_POINTER_WIDTH", "64"),
    ];
    assert!(
        supported
            .iter()
            .all(|&(key, value)| env::var(key).as_deref() == Ok(value)),
        "The `allwinner` feature requires little-endian ARM64 Linux with glibc \
         (aarch64-unknown-linux-gnu)."
    );

    println!("cargo:rerun-if-env-changed=ONE_KVM_ALLWINNER_SOURCE_DIR");
    let source = PathBuf::from(env::var_os("ONE_KVM_ALLWINNER_SOURCE_DIR").expect(
        "Set ONE_KVM_ALLWINNER_SOURCE_DIR to the CedarC 2.0 source checkout \
         (Tina AIoT v1.5.0, see README.md).",
    ));
    assert!(
        source.join("vencoder/vencoder.c").is_file()
            && source.join("include/vencoder_platform_v2.h").is_file(),
        "ONE_KVM_ALLWINNER_SOURCE_DIR does not point to a CedarC 2.0 checkout: {}",
        source.display()
    );
    for dir in ["base", "include", "memory", "vencoder"] {
        println!("cargo:rerun-if-changed={}", source.join(dir).display());
    }

    println!("cargo:rerun-if-env-changed=ONE_KVM_ALLWINNER_LIB_DIR");
    let vendor = env::var_os("ONE_KVM_ALLWINNER_LIB_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| backend.join("lib"));
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("allwinner");
    fs::create_dir_all(&out).expect("Failed to create the Allwinner build directory");
    for name in ["libVE.so", "libvenc_codec.so"] {
        let library = vendor.join(name);
        println!("cargo:rerun-if-changed={}", library.display());
        fs::copy(&library, out.join(name))
            .unwrap_or_else(|err| panic!("Failed to copy {}: {err}", library.display()));
    }

    let mut c = cc::Build::new();
    c.pic(true)
        .std("gnu11")
        .opt_level(0) // Keep the vendor build's optimization level for the C helpers.
        .warnings(false)
        .define("_GNU_SOURCE", None)
        // Match the bundled VE2 runtime's DMA heap and cache-sync ABI.
        .define("CONF_KERNEL_VERSION_5_15", None)
        .define("CONF_KERNEL_IOMMU", None)
        .define("CONF_USE_IOMMU", None)
        .define("__LINUX__", None)
        .define("CONF_VE_ENCODER_VERSION_2", None)
        .includes(
            [
                "include",
                "base/include",
                "base/filesink/include",
                "vencoder/base/include",
            ]
            .map(|dir| source.join(dir)),
        );

    build_library(
        &c,
        &source,
        &out,
        "cdc_base",
        &[
            "base/CdcLog.c",
            "base/CdcSysinfo.c",
            "base/CdcMessageQueue.c",
            "base/CdcIonUtil.c",
            "base/CdcMalloc.c",
            "base/cdcIniparser/cdcDictionary.c",
            "base/cdcIniparser/cdcIniparserapi.c",
            "base/cdcIniparser/cdcIniparser.c",
            "base/CdcSinkInterface.c",
            "base/filesink/CdcBSSink.c",
            "base/filesink/CdcPicSink.c",
            "base/filesink/SinkMd5.c",
            "base/CdcTimeUtil.c",
        ],
        &[],
    );
    build_library(
        &c,
        &source,
        &out,
        "MemAdapter",
        &["memory/memoryAdapter.c", "memory/ionMemory/ionAlloc.c"],
        &["VE", "cdc_base"],
    );
    build_library(
        &c,
        &source,
        &out,
        "venc_base",
        &[
            "vencoder/base/FrameBufferManager.c",
            "vencoder/base/BitstreamManager.c",
            "vencoder/base/EncAdapter.c",
        ],
        &["MemAdapter", "VE", "cdc_base"],
    );
    build_library(
        &c,
        &source,
        &out,
        "vencoder",
        &["vencoder/vencoder.c"],
        &["venc_codec", "venc_base", "MemAdapter", "VE", "cdc_base"],
    );

    builder.include(source.join("include"));
    builder.file(backend.join("allwinner_venc.cpp"));
    builder.define("ONE_KVM_ALLWINNER_VENC", None);
    out
}

fn build_library(
    template: &cc::Build,
    source: &Path,
    out: &Path,
    name: &str,
    sources: &[&str],
    libraries: &[&str],
) {
    let mut build = template.clone();
    build.files(sources.iter().map(|file| source.join(file)));
    let objects = build.compile_intermediates();
    let filename = format!("lib{name}.so");
    // The vendor libraries reference these SONAMEs through DT_NEEDED.
    let status = build
        .get_compiler()
        .to_command()
        .args(["-shared", "-Wl,--no-undefined", "-Wl,-rpath,$ORIGIN"])
        .arg(format!("-Wl,-soname,{filename}"))
        .arg("-o")
        .arg(out.join(&filename))
        .args(objects)
        .arg("-L")
        .arg(out)
        .args(libraries.iter().map(|name| format!("-l{name}")))
        .args(["-lm", "-pthread", "-lrt"])
        .status()
        .unwrap_or_else(|err| panic!("Failed to run the linker for {filename}: {err}"));
    assert!(status.success(), "Failed to link {filename}: {status}");
}

pub(super) fn link(out: &Path) {
    println!("cargo:rustc-link-search=native={}", out.display());
    for name in [
        "vencoder",
        "venc_codec",
        "venc_base",
        "MemAdapter",
        "VE",
        "cdc_base",
    ] {
        println!("cargo:rustc-link-lib=dylib={name}");
    }
}
