//! Translate a bounded, read-only optical index into an allowlist of HTTP resources.
//! Never pass paths from ISO metadata or the HTTP client to the host filesystem.
use std::{collections::BTreeMap, fs::File, io, os::unix::fs::FileExt};

use anyhow::{bail, ensure, Context, Result};
use libmkiso::{IsoExtent, IsoLimits, IsoNamespace, IsoReadOptions, IsoReader};
use serde::Serialize;

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Ubuntu,
    Debian,
    Rescue,
    Windows,
    WinPe,
}

#[derive(Clone, Debug)]
pub struct Resource {
    pub size: u64,
    pub extents: Vec<IsoExtent>,
}

impl Resource {
    /// Positional reads for WIM metadata and SMB, including multi-extent files.
    pub fn read_at(&self, file: &File, mut offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let mut left = buf;
        for extent in &self.extents {
            if left.is_empty() {
                break;
            }
            if offset >= extent.size {
                offset -= extent.size;
                continue;
            }
            let n = (extent.size - offset).min(left.len() as u64) as usize;
            file.read_exact_at(&mut left[..n], extent.offset + offset)?;
            left = &mut left[n..];
            offset = 0;
        }
        if !left.is_empty() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct Boot {
    pub kind: Kind,
    pub title: String,
    pub pe: Option<crate::windows::Layout>,
    pub resources: BTreeMap<&'static str, Resource>,
}

const RESCUE_FS: &str = "sysresccd/x86_64/airootfs.sfs";
const RESCUE_HASH: &str = "sysresccd/x86_64/airootfs.sha512";

impl Boot {
    pub fn download(&self) -> u64 {
        if self.pe.is_some() {
            // BIOS and UEFI fetch different boot managers. Show the larger
            // transfer, since the client firmware is unknown at scan time.
            let len = |key: &str| self.resources.get(key).map_or(0, |r| r.size);
            let bios = len("bootmgr")
                + if self.resources.contains_key("bios.bcd") {
                    len("bios.bcd")
                } else {
                    len("BCD")
                };
            let efi = len("bootx64.efi") + len("BCD");
            return crate::windows::loader(self).len() as u64
                + len("boot.wim")
                + len("boot.sdi")
                + bios.max(efi);
        }
        let size = self
            .resources
            .values()
            .map(|resource| resource.size)
            .sum::<u64>();
        if matches!(self.kind, Kind::Windows | Kind::WinPe) {
            size + crate::windows::loader(self).len() as u64
        } else {
            size
        }
    }

    pub fn script(&self, base: &str) -> String {
        let args = match self.kind {
            Kind::Windows | Kind::WinPe => {
                return crate::windows::script(base, self);
            }
            Kind::Ubuntu => format!(
                "root=/dev/ram0 ip=dhcp iso-url={base}/source.iso cloud-config-url=/dev/null ---"
            ),
            Kind::Debian => {
                format!("boot=live components ip=dhcp fetch={base}/filesystem.squashfs")
            }
            Kind::Rescue => {
                format!("archisobasedir=sysresccd ip=dhcp archiso_http_srv={base}/ checksum")
            }
        };
        format!("#!ipxe\nkernel {base}/kernel initrd=initrd {args}\ninitrd --name initrd {base}/initrd\nboot\n")
    }
}

pub(crate) fn read_iso(file: &File) -> Result<IsoReader<&File>> {
    Ok(IsoReader::open_with_options(
        file,
        IsoReadOptions {
            namespace: IsoNamespace::PreferRockRidge,
            limits: IsoLimits {
                max_entries: 20000,
                max_metadata_bytes: 4 << 20,
                max_nesting_depth: 24,
            },
        },
    )?)
}

struct Disc<'a> {
    iso: IsoReader<&'a File>,
    files: BTreeMap<String, usize>,
}

impl<'a> Disc<'a> {
    fn open(file: &'a File) -> Result<Self> {
        let iso = read_iso(file)?;
        let mut files = BTreeMap::new();
        for (n, entry) in iso.entries().iter().enumerate() {
            if entry.directory
                || entry.link_target.is_some()
                || entry.size == 0
                || entry
                    .unix
                    .as_ref()
                    .is_some_and(|u| u.mode & 0o170000 != 0o100000)
            {
                continue;
            }
            let path = entry.name.to_ascii_lowercase();
            // Only names used by the adapters are of interest. Other directories
            // (such as package repositories) may contain case-sensitive siblings.
            if path.starts_with("casper/")
                || path.starts_with("live/")
                || path.starts_with("sysresccd/")
                || path == ".disk/info"
                || path.ends_with(".wim")
                || path == ".treeinfo"
            {
                ensure!(files.insert(path, n).is_none(), "Ambiguous ISO file names");
            }
        }
        Ok(Self { iso, files })
    }

    fn file(&self, path: &str) -> Result<Resource> {
        let n = *self
            .files
            .get(path)
            .with_context(|| format!("Missing {path}"))?;
        let extents = self.iso.index().extents[n].clone();
        ensure!(extents.len() <= 128, "Too many extents in {path}");
        Ok(Resource {
            size: self.iso.entries()[n].size,
            extents,
        })
    }

    fn text(&mut self, path: &str) -> Result<String> {
        let Some(&n) = self.files.get(path) else {
            return Ok(String::new());
        };
        Ok(String::from_utf8(self.iso.read_entry(n, 4096)?)?)
    }

    fn debian_pair(&self) -> Result<(&str, &str)> {
        if self.files.contains_key("live/vmlinuz") && self.files.contains_key("live/initrd.img") {
            return Ok(("live/vmlinuz", "live/initrd.img"));
        }
        let mut pairs = self.files.keys().filter_map(|name| {
            let version = name.strip_prefix("live/vmlinuz-")?;
            let (initrd, _) = self
                .files
                .get_key_value(&format!("live/initrd.img-{version}"))?;
            Some((name.as_str(), initrd.as_str()))
        });
        let pair = pairs
            .next()
            .context("Missing matching live/vmlinuz and initrd.img")?;
        ensure!(pairs.next().is_none(), "Multiple Debian kernel pairs");
        Ok(pair)
    }
}

fn version(info: &str) -> Result<&str> {
    info.split_ascii_whitespace()
        .find(|s| {
            s.len() <= 16
                && s.contains('.')
                && s.split('.')
                    .all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()))
        })
        .context("Missing distribution version")
}

pub fn inspect(file: &File) -> Result<Boot> {
    let disc = Disc::open(file);
    // Microsoft media often has only a README in the ISO 9660 namespace.
    // A Linux hybrid with a usable ISO tree keeps its existing boot path.
    if !disc.as_ref().is_ok_and(|d| {
        d.files.keys().any(|p| {
            p.starts_with("casper/") || p.starts_with("live/") || p.starts_with("sysresccd/")
        })
    }) {
        if let Some(media) = crate::windows::Media::udf(file)? {
            return media.identify(file);
        }
    }
    let mut disc = disc?;
    let windows = disc.files.keys().any(|path| path.ends_with(".wim"));
    let mut pvd = [0u8; 2048];
    file.read_exact_at(&mut pvd, 16 * 2048)?;
    let volume = String::from_utf8_lossy(&pvd[40..72]).to_ascii_lowercase();
    let info = disc.text(".disk/info")?.to_ascii_lowercase();
    let rescue_info = disc.text("sysresccd/.imageinfo")?;
    let ubuntu = info.starts_with("ubuntu-server ") || volume.starts_with("ubuntu-server ");
    let debian = info.contains("debian gnu/linux live") || volume.starts_with("d-live ");
    let rescue =
        rescue_info.lines().any(|l| l == "NAME=SystemRescue") || volume.starts_with("rescue");
    ensure!(
        u8::from(ubuntu) + u8::from(debian) + u8::from(rescue) + u8::from(windows) <= 1,
        "Conflicting distribution metadata"
    );

    let mut resources = BTreeMap::new();
    let (kind, title, kernel, initrd) = if ubuntu {
        ensure!(
            info.starts_with("ubuntu-server ")
                && info.contains("amd64")
                && volume.contains("amd64"),
            "Expected Ubuntu Server amd64"
        );
        ensure!(
            disc.files
                .keys()
                .any(|p| p.starts_with("casper/") && p.ends_with(".squashfs")),
            "Missing casper SquashFS"
        );
        let ver = version(&info)?;
        ensure!(
            ver.starts_with("24.04.") || ver == "24.04",
            "Only Ubuntu Server 24.04 LTS is supported"
        );
        let size = file.metadata()?.len();
        resources.insert(
            "source.iso",
            Resource {
                size,
                extents: vec![IsoExtent { offset: 0, size }],
            },
        );
        (
            Kind::Ubuntu,
            format!("Ubuntu Server {ver} LTS [Install]"),
            "casper/vmlinuz",
            "casper/initrd",
        )
    } else if debian {
        ensure!(
            info.contains("debian gnu/linux live") && volume.contains("amd64"),
            "Expected Debian Live amd64"
        );
        let (kernel, initrd) = disc.debian_pair()?;
        resources.insert(
            "filesystem.squashfs",
            disc.file("live/filesystem.squashfs")?,
        );
        (
            Kind::Debian,
            format!("Debian Live {} [Live]", version(&info)?),
            kernel,
            initrd,
        )
    } else if rescue {
        ensure!(
            rescue_info.lines().any(|l| l == "ARCH=x86_64")
                && rescue_info.lines().any(|l| l == "NAME=SystemRescue"),
            "Expected SystemRescue x86_64"
        );
        let release = disc.text("sysresccd/version")?;
        let ver = version(&release)?;
        ensure!(
            rescue_info
                .lines()
                .any(|l| l.strip_prefix("VERSION=") == Some(ver)),
            "Conflicting SystemRescue versions"
        );
        resources.insert(RESCUE_FS, disc.file(RESCUE_FS)?);
        resources.insert(RESCUE_HASH, disc.file(RESCUE_HASH)?);
        (
            Kind::Rescue,
            format!("SystemRescue {ver} [Rescue]"),
            "sysresccd/boot/x86_64/vmlinuz",
            "sysresccd/boot/x86_64/sysresccd.img",
        )
    } else if info.contains("debian") && info.contains("netinst") {
        bail!("Debian netinst requires a matching network installer and repository")
    } else if windows {
        return crate::windows::Media::iso(&disc.iso)?.identify(file);
    } else if disc.files.contains_key(".treeinfo") {
        bail!("DVD installation repositories are not supported yet")
    } else {
        bail!("Unsupported ISO. Expected Ubuntu Server, Debian Live, SystemRescue or Windows")
    };
    let kernel = disc.file(kernel)?;
    let first = kernel.extents.first().context("Empty kernel")?;
    ensure!(first.size >= 0x238, "Truncated Linux kernel");
    let mut header = [0u8; 0x38];
    file.read_exact_at(&mut header, first.offset + 0x200)?;
    ensure!(
        &header[2..6] == b"HdrS" && header[0x36] & 1 != 0,
        "Expected an x86-64 Linux kernel"
    );
    resources.insert("kernel", kernel);
    resources.insert("initrd", disc.file(initrd)?);
    Ok(Boot {
        kind,
        title,
        resources,
        pe: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_numeric_versions_can_appear_in_menu_labels() {
        assert_eq!(version("Ubuntu-Server 24.04.5 LTS").unwrap(), "24.04.5");
        for invalid in ["${menu}", "1..2", ".1", "1.2;boot", "1.2&&", "12.3\u{0}"] {
            assert!(version(invalid).is_err());
        }
    }

    #[test]
    fn scripts_use_only_the_expected_local_installation_source() {
        let base = "http://192.168.50.1:8090/boot/abcd";
        for (kind, param, path) in [
            (Kind::Ubuntu, "iso-url=", "/source.iso"),
            (Kind::Debian, "fetch=", "/filesystem.squashfs"),
            (Kind::Rescue, "archiso_http_srv=", "/"),
        ] {
            let boot = Boot {
                kind,
                title: String::new(),
                pe: None,
                resources: BTreeMap::new(),
            };
            let script = boot.script(base);
            assert!(script.contains(&format!("{param}{base}{path}")));
            assert!(script.contains(&format!("kernel {base}/kernel initrd=initrd")));
            assert!(script.contains(&format!("initrd --name initrd {base}/initrd")));
            assert!(!script.contains("autoinstall"));
        }
    }
}
