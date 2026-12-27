use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-env-changed=ONE_KVM_PXE_ASSETS");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=dnsmasq-parent.patch");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let Some(assets) = env::var_os("ONE_KVM_PXE_ASSETS") else {
        // Like the other embedded plugins, allow offline workspace checks and tests.
        for name in [
            "dnsmasq",
            "undionly.kpxe",
            "snponly.efi",
            "ipxe.efi",
            "wimboot",
            "wimboot-alias",
            "COPYING",
        ] {
            fs::write(out.join(name), []).unwrap();
        }
        return;
    };
    let assets = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("../..")
        .join(assets);
    for name in ["wimboot", "wimboot-alias"] {
        let path = assets.join(name);
        println!("cargo:rerun-if-changed={}", path.display());
        fs::copy(path, out.join(name)).unwrap();
    }
    for archive in ["dnsmasq-2.93.tar.xz", "ipxeboot.tar.gz"] {
        let archive = assets.join(archive);
        println!("cargo:rerun-if-changed={}", archive.display());
        assert!(Command::new("tar")
            .arg("-xf")
            .arg(archive)
            .arg("-C")
            .arg(&out)
            .status()
            .unwrap()
            .success());
    }
    let source = out.join("dnsmasq-2.93");
    let patch = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("dnsmasq-parent.patch");
    assert!(Command::new("patch")
        .current_dir(&source)
        .args(["-p1", "-i"])
        .arg(patch)
        .status()
        .unwrap()
        .success());
    let compiler = cc::Build::new().get_compiler();
    assert!(
        Command::new("make")
            .current_dir(&source)
            .env("CC", compiler.path())
            .args([
                "-j4",
                "COPTS=-DNO_DHCP6 -DNO_SCRIPT -DNO_IPSET -DNO_AUTH -DNO_DUMPFILE -DNO_LOOP",
                "LDFLAGS=-s"
            ])
            .status()
            .unwrap()
            .success(),
        "Failed to build dnsmasq"
    );
    fs::copy(source.join("src/dnsmasq"), out.join("dnsmasq")).unwrap();
    fs::copy(source.join("COPYING"), out.join("COPYING")).unwrap();
    for (arch, name) in [
        ("i386", "undionly.kpxe"),
        ("x86_64", "snponly.efi"),
        ("x86_64", "ipxe.efi"),
    ] {
        fs::copy(out.join("ipxeboot").join(arch).join(name), out.join(name)).unwrap();
    }
}
