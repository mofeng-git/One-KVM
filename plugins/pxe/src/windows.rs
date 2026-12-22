//! WinPE boots entirely from the boot files in memory. Only Windows Setup
//! gets a read-only view of the remaining files on the MSD volume.
use std::{collections::BTreeMap, fs::File, io, os::unix::fs::FileExt};

use anyhow::{ensure, Context, Result};
use libmkiso::{IsoExtent, IsoReader, ReadAt, UdfEntryKind, UdfLimits, UdfReader};

use crate::iso::{self, Boot, Kind, Resource};

const WIMBOOT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/wimboot"));
mod bcd;
mod pe;
pub use pe::Layout;

const ALIAS_LOADER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/wimboot-alias"));
const STANDARD: &str = "sources/boot.wim";
const BCD: &str = "BCD";
const SDI: &str = "boot.sdi";
pub const SHELL: &str = "winpeshl.ini";
pub const START: &str = "onekvm.cmd";

struct OpticalFile<'a>(&'a File, u64);

impl ReadAt for OpticalFile<'_> {
    fn len(&self) -> u64 {
        self.1
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read_at(buf, offset)
    }
}

pub struct Node {
    pub name: String,
    pub index: u64,
    pub file: Option<Resource>,
}

#[derive(Default)]
pub struct Media {
    pub entries: BTreeMap<String, Node>,
}

impl Media {
    pub fn open(file: &File) -> Result<Self> {
        let mut media = match Self::udf(file)? {
            Some(media) => media,
            None => Self::iso(&iso::read_iso(file)?)?,
        };
        media.entries.insert(
            String::new(),
            Node {
                name: String::new(),
                index: 1,
                file: None,
            },
        );
        Ok(media)
    }

    pub fn udf(file: &File) -> Result<Option<Self>> {
        let size = file.metadata()?.len();
        let mut anchor = [0; 4];
        if size < 257 * 2048 {
            return Ok(None);
        }
        file.read_exact_at(&mut anchor, 256 * 2048)?;
        if !matches!(anchor, [2, 0, 2 | 3, 0]) {
            return Ok(None);
        }
        let disc = UdfReader::open_source_with_limits(
            OpticalFile(file, size),
            UdfLimits {
                max_entries: 12000,
                max_metadata_bytes: 24 << 20,
                max_entry_bytes: 32 << 30,
                max_nesting_depth: 24,
                ..Default::default()
            },
            libmkiso::udf::SourceLimits {
                max_read_bytes: 48 << 20,
                ..Default::default()
            },
        )?;
        let mut media = Self::default();
        for (index, item) in disc.entries().iter().enumerate() {
            let data = match item.kind {
                UdfEntryKind::Directory => None,
                UdfEntryKind::File => {
                    let mut extents = Vec::new();
                    disc.visit_extents(index, |_, offset, size| {
                        let offset = offset.ok_or_else(|| {
                            libmkiso::UdfError::Unsupported("sparse setup file".into())
                        })?;
                        if extents.len() >= 128 {
                            return Err(libmkiso::UdfError::ResourceLimit("setup file extents"));
                        }
                        extents.push(IsoExtent { offset, size });
                        Ok(())
                    })?;
                    Some(Resource {
                        size: item.size,
                        extents,
                    })
                }
                // Skip links, alternate streams and system streams.
                _ => continue,
            };
            media.insert(&item.name, data)?;
        }
        Ok(Some(media))
    }

    pub fn iso(disc: &IsoReader<&File>) -> Result<Self> {
        let mut media = Self::default();
        for (i, entry) in disc.entries().iter().enumerate() {
            if entry.link_target.is_some()
                || entry
                    .unix
                    .as_ref()
                    .is_some_and(|u| !matches!(u.mode & 0o170000, 0o100000 | 0o040000))
            {
                continue;
            }
            let data = if entry.directory {
                None
            } else {
                let extents = &disc.index().extents[i];
                ensure!(extents.len() <= 128, "Too many ISO file extents");
                Some(Resource {
                    size: entry.size,
                    extents: extents.clone(),
                })
            };
            media.insert(&entry.name, data)?;
        }
        Ok(media)
    }

    fn insert(&mut self, path: &str, file: Option<Resource>) -> Result<()> {
        // These keys are only looked up in memory. No SMB path is ever opened on the host.
        ensure!(
            path.len() <= 1024
                && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
                && !path.contains(['\\', ':', '\0']),
            "Invalid Windows media path"
        );
        let name = path.rsplit('/').next().unwrap().to_owned();
        let node = Node {
            name,
            index: self.entries.len() as u64 + 2,
            file,
        };
        ensure!(
            self.entries.insert(path.to_lowercase(), node).is_none(),
            "Ambiguous Windows media path"
        );
        Ok(())
    }

    fn file(&self, name: &str) -> Option<&Resource> {
        self.entries.get(name)?.file.as_ref().filter(|r| r.size > 0)
    }

    pub fn identify(&self, file: &File) -> Result<Boot> {
        let sources = [
            "sources/install.wim",
            "sources/install.esd",
            "sources/install.swm",
        ];
        let mut available = sources
            .iter()
            .filter_map(|path| self.file(path).map(|r| (*path, r)));
        let Some((name, install)) = available.next() else {
            return self.standalone(file);
        };
        let wim = self.file(STANDARD).context("Missing sources/boot.wim")?;
        let (build, _) = boot_metadata(file, wim)?;
        ensure!(
            available.next().is_none(),
            "Multiple Windows installation sources"
        );
        for path in ["setup.exe", "sources/setup.exe"] {
            let executable = self.file(path).with_context(|| format!("Missing {path}"))?;
            let mut magic = [0; 2];
            executable.read_at(file, 0, &mut magic)?;
            ensure!(&magic == b"MZ", "Invalid Windows installation executable");
        }
        let first = wim_header(file, install)?;
        let total = u16::from_le_bytes([first[42], first[43]]);
        ensure!(
            first[40..42] == 1u16.to_le_bytes()
                && (1..=128).contains(&total)
                && (total == 1 || name.ends_with(".swm")),
            "Invalid Windows installation parts"
        );
        for part in 2..=total {
            let path = format!("sources/install{part}.swm");
            let next = wim_header(
                file,
                self.file(&path)
                    .with_context(|| format!("Missing {path}"))?,
            )?;
            ensure!(
                first[24..40] == next[24..40]
                    && next[40..42] == part.to_le_bytes()
                    && next[42..44] == total.to_le_bytes(),
                "Mismatched Windows installation parts"
            );
        }
        let label = wim_xml(file, install, &first)
            .ok()
            .and_then(|xml| product_name(&xml))
            .unwrap_or("Windows Setup");
        let mut resources = BTreeMap::from([("boot.wim", wim.clone())]);
        for (name, path, limit) in [(BCD, "boot/bcd", 4 << 20), (SDI, "boot/boot.sdi", 32 << 20)] {
            if let Some(data) = self.file(path) {
                ensure!(data.size <= limit, "Oversized {path}");
                resources.insert(name, data.clone());
            }
        }
        Ok(Boot {
            kind: Kind::Windows,
            title: format!("{label} x64 {build} [Install]"),
            resources,
            pe: None,
        })
    }
}

fn wim_header(file: &File, resource: &Resource) -> Result<[u8; 208]> {
    let mut h = [0; 208];
    resource.read_at(file, 0, &mut h)?;
    ensure!(
        &h[..8] == b"MSWIM\0\0\0"
            && (208..=resource.size).contains(&u64::from(u32::from_le_bytes(h[8..12].try_into()?))),
        "Invalid WIM header"
    );
    Ok(h)
}

// Only read the bounded UTF-16 XML resource. Installation media can omit it
// in the first split file, so its marketing name is strictly optional.
fn wim_xml(file: &File, wim: &Resource, h: &[u8; 208]) -> Result<String> {
    let size = u64::from_le_bytes(h[72..80].try_into()?) & 0x00ff_ffff_ffff_ffff;
    let pos = u64::from_le_bytes(h[80..88].try_into()?);
    ensure!(
        pos >= 208
            && size > 0
            && size <= 512 * 1024
            && size % 2 == 0
            && pos.checked_add(size).is_some_and(|n| n <= wim.size),
        "Invalid WIM metadata"
    );
    let mut xml = vec![0; size as usize];
    wim.read_at(file, pos, &mut xml)?;
    let units: Vec<u16> = xml
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| u16::from_le_bytes(*p))
        .collect();
    Ok(String::from_utf16(&units)?
        .trim_matches(['\u{feff}', '\0'])
        .into())
}

// Never interpolate ISO-supplied text in iPXE. In particular, a multi-edition
// disc can contain localized names or installer-specific command characters.
fn product_name(xml: &str) -> Option<&'static str> {
    const PRODUCTS: &[&str] = &[
        "Windows 10",
        "Windows 11",
        "Windows Server 2016",
        "Windows Server 2019",
        "Windows Server 2022",
        "Windows Server 2025",
    ];
    let document = roxmltree::Document::parse(xml).ok()?;
    let mut images = document
        .root_element()
        .children()
        .filter(|n| n.has_tag_name("IMAGE"))
        .map(|image| {
            let name = image.children().find(|n| n.has_tag_name("NAME"))?.text()?;
            PRODUCTS.iter().copied().find(|p| {
                name.strip_prefix(p)
                    .is_some_and(|s| s.is_empty() || s.starts_with(' '))
            })
        });
    let first = images.next()??;
    images.all(|label| label == Some(first)).then_some(first)
}

fn boot_metadata(file: &File, wim: &Resource) -> Result<(u32, bool)> {
    let h = wim_header(file, wim)?;
    let index = u32::from_le_bytes(h[120..124].try_into()?);
    ensure!(
        h[40..44] == [1, 0, 1, 0]
            && (1..=u32::from_le_bytes(h[44..48].try_into()?)).contains(&index),
        "Invalid boot.wim index"
    );
    let text = wim_xml(file, wim, &h)?;
    let document = roxmltree::Document::parse(&text)?;
    let image = document
        .root_element()
        .children()
        .find(|e| {
            e.has_tag_name("IMAGE")
                && e.attribute("INDEX").and_then(|x| x.parse().ok()) == Some(index)
        })
        .context("Missing bootable WIM image")?;
    let value = |tag: &str| {
        image
            .descendants()
            .find(|e| e.has_tag_name(tag))
            .and_then(|n| n.text())
    };
    ensure!(
        value("ARCH") == Some("9"),
        "Expected Windows x86-64 boot.wim"
    );
    let build = value("BUILD")
        .context("Missing Windows build")?
        .parse::<u32>()?;
    let setup = value("NAME").is_some_and(|s| s.to_ascii_lowercase().contains("windows setup"));
    Ok((build, setup))
}

pub fn loader(boot: &Boot) -> &'static [u8] {
    if boot
        .pe
        .as_ref()
        .is_some_and(|pe| pe.alias.is_some() || pe.bios.len() < 4)
    {
        ALIAS_LOADER
    } else {
        WIMBOOT
    }
}

pub fn script(base: &str, boot: &Boot) -> String {
    let mut text = format!("#!ipxe\nkernel {base}/wimboot");
    if let Some(dir) = boot.pe.as_ref().and_then(|pe| pe.alias.as_ref()) {
        text += &format!(" alias={dir}");
    }
    text.push('\n');
    let load = |url: &str, name: &str| format!("initrd --name {name} {base}/{url} {name}\n");
    if let Some(pe) = &boot.pe {
        text += "iseq ${platform} efi && goto pe_efi ||\n";
        if boot.resources.contains_key("bootmgr") {
            text += &load("bootmgr", "bootmgr");
        }
        let bios = if boot.resources.contains_key("bios.bcd") {
            "bios.bcd"
        } else {
            BCD
        };
        text += &load(bios, &pe.bios);
        text += "goto pe_ram\n:pe_efi\n";
        if boot.resources.contains_key("bootx64.efi") {
            text += &load("bootx64.efi", "bootx64.efi");
        }
        text += &load(BCD, BCD);
        text += ":pe_ram\n";
        text += &load(SDI, &pe.sdi);
        text += &load("boot.wim", &pe.wim);
    } else {
        if boot.kind == Kind::Windows {
            text += &load(SHELL, SHELL);
            text += &load(START, START);
        }
        for name in [BCD, SDI, "boot.wim", "winpe.wim"] {
            if boot.resources.contains_key(name) {
                text += &load(name, name);
            }
        }
    }
    text + "boot\n"
}

// Only numeric IPs, server-generated hexadecimal IDs and the temporary SMB
// password enter the command file. No filename or WIM string becomes code.
pub fn startup(path: &str, ip: std::net::Ipv4Addr, id: &str, password: &str) -> String {
    if path == SHELL {
        return "[LaunchApps]\r\n\"%SYSTEMROOT%\\System32\\cmd.exe\", \"/c %SYSTEMROOT%\\System32\\onekvm.cmd\"\r\n".into();
    }
    format!(
        r#"@echo off
setlocal
echo One-KVM Windows Setup
echo Initializing Windows PE networking...
wpeinit
:mount
set drive=
for %%L in (Y W V U T S R Q P) do if not defined drive if not exist %%L:\ set drive=%%L:
if not defined drive goto failed
echo Connecting to {ip}...
net use %drive% \\{ip}\{id} {password} /user:{user} /persistent:no
if errorlevel 1 goto failed
if not exist %drive%\setup.exe goto disconnect
echo Starting Windows Setup from %drive%...
start "" /wait %drive%\setup.exe
if not errorlevel 1 exit /b 0
echo Windows Setup exited with error %errorlevel%.
:disconnect
net use %drive% /delete /y
:failed
echo Check the network adapter, IP address and One-KVM PXE service.
ipconfig
echo Press any key to retry.
pause >nul
ipconfig /renew
goto mount
"#,
        user = crate::smb::USER
    )
    .replace('\n', "\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_boot_wim(arch: u8, build: &str) -> (File, Resource) {
        let file = tempfile::tempfile().unwrap();
        let xml = format!(
            "<WIM><IMAGE INDEX=\"1\"><WINDOWS><ARCH>12</ARCH></WINDOWS></IMAGE>\
            <IMAGE INDEX=\"2\"><NAME>PE &amp; user text</NAME><WINDOWS><ARCH>{arch}</ARCH>\
            <VERSION><BUILD>{build}</BUILD></VERSION></WINDOWS></IMAGE></WIM>"
        );
        let bytes: Vec<_> = xml.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut header = [0u8; 208];
        header[..8].copy_from_slice(b"MSWIM\0\0\0");
        header[8..12].copy_from_slice(&208u32.to_le_bytes());
        header[40..48].copy_from_slice(&[1, 0, 1, 0, 2, 0, 0, 0]);
        header[72..80].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
        header[80..88].copy_from_slice(&208u64.to_le_bytes());
        header[120..124].copy_from_slice(&2u32.to_le_bytes());
        file.write_all_at(&header, 4096).unwrap();
        file.write_all_at(&bytes[..3], 4304).unwrap();
        file.write_all_at(&bytes[3..], 0).unwrap();
        let wim = Resource {
            size: 208 + bytes.len() as u64,
            extents: vec![
                IsoExtent {
                    offset: 4096,
                    size: 211,
                },
                IsoExtent {
                    offset: 0,
                    size: bytes.len() as u64 - 3,
                },
            ],
        };
        (file, wim)
    }

    #[test]
    fn boot_index_selects_architecture_and_build_across_fragments() {
        let (file, wim) = make_boot_wim(9, "26100");
        let mut media = Media::default();
        media.insert("SOURCES/Boot.Wim", Some(wim)).unwrap();
        let boot = media.identify(&file).unwrap();
        assert_eq!(boot.kind, Kind::WinPe);
        assert_eq!(boot.title, "WinPE x64 26100 [RAM]");
        let ipxe = boot.script("http://192.168.1.1/boot/1234");
        assert!(ipxe.contains("wimboot") && ipxe.contains("boot.wim"));
        assert!(!ipxe.contains(SHELL) && !ipxe.contains(START));
    }

    #[test]
    fn standalone_pe_keeps_its_wim_name_and_rejects_ambiguous_media() {
        let (file, wim) = make_boot_wim(9, "26100");
        let mut media = Media::default();
        media.insert("backup.wim", Some(wim.clone())).unwrap();
        assert!(media.identify(&file).is_err());
        media.insert("Boot/WinPE.wim", Some(wim.clone())).unwrap();
        let boot = media.identify(&file).unwrap();
        assert_eq!(boot.kind, Kind::WinPe);
        assert!(boot.script("http://host").contains("/winpe.wim winpe.wim"));
        media.insert("sources/boot.wim", Some(wim)).unwrap();
        assert!(media.identify(&file).is_err());
    }

    #[test]
    fn malformed_or_unsupported_wim_cannot_make_a_menu_entry() {
        for (arch, build) in [(12, "26100"), (9, "20348&#10;boot"), (9, "$choice")] {
            let (file, wim) = make_boot_wim(arch, build);
            assert!(boot_metadata(&file, &wim).is_err());
        }
        for (offset, bytes) in [(80, u64::MAX), (72, 524290), (72, 1), (120, 3)] {
            let (file, wim) = make_boot_wim(9, "26100");
            file.write_all_at(&bytes.to_le_bytes(), 4096 + offset)
                .unwrap();
            assert!(boot_metadata(&file, &wim).is_err());
        }
    }

    #[test]
    fn only_fixed_product_names_enter_the_boot_menu() {
        let xml = |s: &str| {
            format!(
                "<WIM><IMAGE><NAME>Windows 11 Pro</NAME></IMAGE>\
            <IMAGE><NAME>{s}</NAME></IMAGE></WIM>"
            )
        };
        assert_eq!(product_name(&xml("Windows 11 Home")), Some("Windows 11"));
        assert_eq!(
            product_name(&xml("Windows 11 &#10;boot")),
            Some("Windows 11")
        );
        assert_eq!(product_name(&xml("Windows 110")), None);
        assert_eq!(product_name(&xml("Windows 10 Pro")), None);
        assert_eq!(product_name(&xml("unknown")), None);
    }

    #[test]
    fn only_relative_unambiguous_disc_paths_are_shared() {
        let mut media = Media::default();
        for path in ["", "../a", "/a", "a/./b", "a//b", r"a\b", "a:b", "a\0b"] {
            assert!(media.insert(path, None).is_err(), "{path}");
        }
        media.insert("sources/Setup.exe", None).unwrap();
        assert!(media.insert("Sources/setup.EXE", None).is_err());
    }
}
