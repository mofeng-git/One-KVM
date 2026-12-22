//! Resolve references inside the indexed optical media. Only the resulting
//! fixed HTTP resources are published, never the whole directory or ISO.
use super::{bcd, boot_metadata, Media, BCD, SDI, STANDARD};
use crate::iso::{Boot, Kind, Resource};
use anyhow::{ensure, Context, Result};
use std::{collections::BTreeMap, fs::File};

const EFI_BCD: &str = "efi/microsoft/boot/bcd";
const BOOT_BCD: &str = "boot/bcd";

#[derive(Clone, Debug)]
pub struct Layout {
    pub alias: Option<String>,
    pub wim: String,
    pub sdi: String,
    pub bios: String,
}

fn parts(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

fn config(file: &File, data: &Resource) -> Result<bcd::RamDisk> {
    ensure!((8192..=4 << 20).contains(&data.size), "Invalid BCD size");
    let mut bytes = vec![0; data.size as usize];
    data.read_at(file, 0, &mut bytes)?;
    bcd::read(&bytes)
}

fn starts_with(file: &File, data: &Resource, magic: &[u8]) -> Result<bool> {
    if data.size < magic.len() as u64 {
        return Ok(false);
    }
    let mut buf = vec![0; magic.len()];
    data.read_at(file, 0, &mut buf)?;
    Ok(buf == magic)
}

impl Media {
    // A PE with no external BCD can use the files embedded in the WIM.
    // Only conventional names are safe here, since there is no reference.
    fn embedded_pe(&self, file: &File) -> Result<Boot> {
        let mut candidates = [
            STANDARD,
            "boot.wim",
            "boot/boot.wim",
            "winpe.wim",
            "boot/winpe.wim",
            "sources/winpe.wim",
        ]
        .into_iter()
        .filter_map(|path| {
            let wim = self.file(path)?;
            let (build, setup) = boot_metadata(file, wim).ok()?;
            (!setup).then_some((path, wim, build))
        });
        let (path, wim, build) = candidates
            .next()
            .context("Missing bootable x64 WinPE WIM or BCD")?;
        ensure!(candidates.next().is_none(), "Multiple bootable WIM paths");
        let mut resources = BTreeMap::from([(parts(path).1, wim.clone())]);
        if let Some(sdi) = self.file("boot/boot.sdi") {
            ensure!(sdi.size <= 32 << 20, "Oversized boot.sdi");
            resources.insert(SDI, sdi.clone());
        }
        Ok(Boot {
            kind: Kind::WinPe,
            title: format!("WinPE x64 {build} [RAM]"),
            resources,
            pe: None,
        })
    }

    pub(super) fn standalone(&self, file: &File) -> Result<Boot> {
        ensure!(
            self.file("sources/setup.exe").is_none() && self.file("setup.exe").is_none(),
            "Missing install.wim, install.esd or install.swm"
        );
        let efi = self.file(EFI_BCD);
        let bios = self.file(BOOT_BCD);
        let Some(primary) = efi.or(bios) else {
            return self.embedded_pe(file);
        };
        let disk = config(file, primary)?;
        let wim = self.file(&disk.wim).context("Missing BCD boot WIM")?;
        let (build, setup) = boot_metadata(file, wim)?;
        ensure!(!setup, "Missing Windows installation source");
        let sdi = self.file(&disk.sdi).context("Missing BCD ramdisk SDI")?;
        ensure!(
            sdi.size <= 32 << 20 && starts_with(file, sdi, b"$SDI")?,
            "Invalid PE ramdisk SDI"
        );
        let (folder, wim_name) = parts(&disk.wim);
        let (sdi_dir, sdi_name) = parts(&disk.sdi);
        let mut alias = None;
        for dir in [folder, sdi_dir] {
            if !matches!(dir, "" | "boot" | "sources" | "efi") {
                ensure!(
                    alias.is_none() || alias == Some(dir),
                    "Multiple custom PE directories"
                );
                alias = Some(dir);
            }
        }
        let mut resources = BTreeMap::from([
            ("boot.wim", wim.clone()),
            (SDI, sdi.clone()),
            (BCD, primary.clone()),
        ]);
        let mut bios_name = BCD;
        if let Some(bios) = bios {
            if efi.is_some() {
                ensure!(
                    config(file, bios)? == disk,
                    "BIOS and UEFI reference different PE files"
                );
                resources.insert("bios.bcd", bios.clone());
            }
            // Standard WinPE can also supply boot managers inside its WIM.
            if let Some(mgr) = self.file("bootmgr") {
                ensure!(mgr.size <= 4 << 20, "Oversized bootmgr");
                resources.insert("bootmgr", mgr.clone());
            }
        } else {
            // Some boot managers look for a private BCD (e.g. B64 or B1)
            // instead of Boot/BCD. Pair it with its adjacent BIOS loader.
            let (name, bcd, mgr) = self.private_bios(file, folder, &disk)?;
            bios_name = name;
            resources.insert("bios.bcd", bcd.clone());
            resources.insert("bootmgr", mgr.clone());
        }
        if let Some(mgr) = self.file("efi/boot/bootx64.efi") {
            ensure!(
                mgr.size <= 8 << 20 && starts_with(file, mgr, b"MZ")?,
                "Invalid EFI loader"
            );
            resources.insert("bootx64.efi", mgr.clone());
        } else {
            ensure!(bios.is_some(), "Missing EFI boot manager");
        }
        let label = match folder {
            "wepe" => "WePE",
            "hotpe" => "HotPE",
            "firpe" => "FirPE",
            _ => "WinPE",
        };
        Ok(Boot {
            kind: Kind::WinPe,
            title: format!("{label} x64 {build} [RAM]"),
            resources,
            pe: Some(Layout {
                alias: alias.map(str::to_owned),
                wim: wim_name.into(),
                sdi: sdi_name.into(),
                bios: bios_name.into(),
            }),
        })
    }

    fn private_bios(
        &self,
        file: &File,
        folder: &str,
        disk: &bcd::RamDisk,
    ) -> Result<(&str, &Resource, &Resource)> {
        let mut config_file = None;
        let mut manager = None;
        let mut probes = 0;
        let mut hives = 0;
        for (path, node) in &self.entries {
            let (dir, name) = parts(path);
            let Some(data) = &node.file else { continue };
            if dir != folder
                || !bcd::valid_name(name)
                || name.contains('.')
                || name == "bootmgr"
                || !(8192..=4 << 20).contains(&data.size)
            {
                continue;
            }
            probes += 1;
            ensure!(probes <= 64, "Too many PE loader candidates");
            if starts_with(file, data, b"regf")? {
                hives += 1;
                ensure!(hives <= 4, "Too many BCD candidates");
                if config(file, data).is_ok_and(|d| d == *disk) {
                    ensure!(
                        config_file.replace((name, data)).is_none(),
                        "Multiple matching BIOS BCDs"
                    );
                }
            } else if starts_with(file, data, &[0xe9, 0xd5, 1, 0xeb, 4, 0x90])? {
                ensure!(
                    manager.replace(data).is_none(),
                    "Multiple BIOS boot managers"
                );
            }
        }
        let (name, bcd) = config_file.context("No matching BIOS BCD")?;
        Ok((name, bcd, manager.context("Missing BIOS boot manager")?))
    }
}
