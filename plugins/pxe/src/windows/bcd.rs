//! Read the active RAM disk from a BCD registry hive. Searching the raw bytes
//! also finds deleted entries and unrelated recovery / memory-test devices.
use anyhow::{ensure, Context, Result};
use uuid::Uuid;

const MANAGER: &str = "{9dea862c-5cdd-4e70-acc1-f32b344d4795}";

#[derive(Debug, PartialEq, Eq)]
pub(super) struct RamDisk {
    pub wim: String,
    pub sdi: String,
}

// These components will also be used as iPXE arguments and FAT long names.
// wimboot has 31 bytes per filename and exposes one additional root alias.
pub(super) fn valid_name(s: &str) -> bool {
    (1..=31).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && !s.ends_with('.')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn path(value: &str, ext: &str) -> Result<String> {
    let name = value
        .strip_prefix('\\')
        .context("Expected absolute BCD path")?
        .replace('\\', "/")
        .to_ascii_lowercase();
    ensure!(
        !value.contains('/')
            && name.ends_with(ext)
            && name.split('/').count() <= 2
            && name.split('/').all(valid_name),
        "Unsupported BCD path"
    );
    Ok(name)
}

fn device(bytes: &[u8]) -> Result<(Uuid, String)> {
    // File-backed RAM disk on the boot device. The first GUID refers to
    // the ramdiskoptions object, followed by the device and its UTF-16 path.
    ensure!(
        bytes.len() >= 144
            && bytes.len().is_multiple_of(2)
            && bytes[16..20] == [0; 4]
            && bytes[32..36] == [3, 0, 0, 0]
            && bytes[68..72] == [5, 0, 0, 0]
            && bytes.ends_with(&[0, 0]),
        "Unsupported BCD RAM disk device"
    );
    Ok((
        Uuid::from_slice_le(&bytes[..16])?,
        path(&utf16(&bytes[140..])?, ".wim")?,
    ))
}

fn dword(data: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        data.get(at..at + 4)
            .context("Truncated BCD field")?
            .try_into()?,
    ))
}

fn utf16(bytes: &[u8]) -> Result<String> {
    let (pairs, tail) = bytes.as_chunks::<2>();
    ensure!(tail.is_empty(), "Invalid BCD text");
    let units: Vec<_> = pairs.iter().map(|x| u16::from_le_bytes(*x)).collect();
    Ok(String::from_utf16(&units)?
        .trim_end_matches('\0')
        .to_string())
}

// Only follow the fixed Objects/<GUID>/Elements/<id>/Element hierarchy.
// Offsets are relative to the first hive bin. Never follow free cells,
// recursive indexes, arbitrary nesting or large / fragmented value data.
struct Hive<'a>(&'a [u8]);

impl<'a> Hive<'a> {
    fn cell(&self, reference: &[u8], at: usize) -> Result<&'a [u8]> {
        let pos = dword(reference, at)? as usize;
        let rest = self.0.get(pos..).context("Invalid BCD offset")?;
        let size = dword(rest, 0)? as i32;
        ensure!(
            pos.is_multiple_of(8) && size <= -8 && size % 8 == 0,
            "Invalid BCD cell"
        );
        rest.get(4..size.unsigned_abs() as usize)
            .context("Truncated BCD cell")
    }

    fn child(&self, parent: &[u8], name: &str) -> Result<Option<&'a [u8]>> {
        ensure!(parent.starts_with(b"nk"), "Invalid BCD key");
        let count = dword(parent, 20)? as usize;
        if count == 0 {
            return Ok(None);
        }
        let index = self.cell(parent, 28)?;
        let stride = match &index[..2] {
            b"lf" | b"lh" => 8,
            b"li" => 4,
            _ => anyhow::bail!("Unsupported BCD index"),
        };
        ensure!(
            count <= 256 && count == u16::from_le_bytes(index[2..4].try_into()?) as usize,
            "Invalid BCD key count"
        );
        let mut found = None;
        for n in 0..count {
            let key = self.cell(index, 4 + n * stride)?;
            ensure!(
                key.starts_with(b"nk") && key.len() >= 76,
                "Invalid BCD subkey"
            );
            let len = u16::from_le_bytes(key[72..74].try_into()?) as usize;
            let bytes = key.get(76..76 + len).context("Truncated BCD name")?;
            let matches = if key[2] & 0x20 != 0 {
                bytes.eq_ignore_ascii_case(name.as_bytes())
            } else {
                len == name.len() * 2 && utf16(bytes)?.eq_ignore_ascii_case(name)
            };
            if matches {
                ensure!(found.replace(key).is_none(), "Duplicate BCD key");
            }
        }
        Ok(found)
    }

    fn elements(&self, objects: &[u8], id: &str) -> Result<&'a [u8]> {
        let object = self.child(objects, id)?.context("Missing BCD object")?;
        self.child(object, "Elements")?
            .context("Missing BCD elements")
    }

    fn value(&self, element: &[u8], kind: u32) -> Result<&'a [u8]> {
        ensure!(dword(element, 36)? == 1, "Expected a single BCD value");
        let value = self.cell(self.cell(element, 40)?, 0)?;
        ensure!(
            value.starts_with(b"vk")
                && value[2..4] == [7, 0]
                && dword(value, 12)? == kind
                && value.get(20..27) == Some(b"Element"),
            "Invalid BCD value"
        );
        let size = dword(value, 4)? as usize;
        ensure!((5..=4096).contains(&size), "Invalid BCD value size");
        self.cell(value, 8)?
            .get(..size)
            .context("Truncated BCD value")
    }
}

fn checksum(header: &[u8]) -> u32 {
    let sum = header[..508]
        .as_chunks::<4>()
        .0
        .iter()
        .fold(0, |sum, word| sum ^ u32::from_le_bytes(*word));
    sum.clamp(1, u32::MAX - 1)
}

pub(super) fn read(bytes: &[u8]) -> Result<RamDisk> {
    ensure!(
        bytes.starts_with(b"regf")
            && bytes.len() >= 8192
            && bytes[4..8] == bytes[8..12]
            && dword(bytes, 508)? == checksum(bytes)
            && bytes[4096..].starts_with(b"hbin"),
        "Invalid BCD hive"
    );
    let size = dword(bytes, 40)? as usize;
    let hive = Hive(bytes[4096..].get(..size).context("Truncated BCD hive")?);
    let objects = hive
        .child(hive.cell(bytes, 36)?, "Objects")?
        .context("Missing BCD objects")?;
    let manager = hive.elements(objects, MANAGER)?;
    let default = if let Some(entry) = hive.child(manager, "23000003")? {
        utf16(hive.value(entry, 1)?)?
    } else {
        let order = hive
            .child(manager, "24000001")?
            .context("Missing BCD display order")?;
        // A single listed entry is unambiguous even without a default.
        utf16(hive.value(order, 7)?)?
    };
    let id = Uuid::parse_str(&default)?.braced().to_string();
    let loader = hive.elements(objects, &id)?;
    let target = |key| {
        let entry = hive.child(loader, key)?.context("Missing BCD device")?;
        device(hive.value(entry, 3)?)
    };
    let (options, wim) = target("11000001")?;
    let os = target("21000001")?;
    ensure!(os.0 == options && os.1 == wim, "Conflicting BCD devices");
    let ramdisk = hive.elements(objects, &options.braced().to_string())?;
    let entry = hive
        .child(ramdisk, "32000004")?
        .context("Missing BCD SDI")?;
    let sdi = path(&utf16(hive.value(entry, 1)?)?, ".sdi")?;
    Ok(RamDisk { wim, sdi })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_safe_virtual_names_can_enter_ipxe() {
        assert_eq!(
            path(r"\Tools-2\Main_64.WIM", ".wim").unwrap(),
            "tools-2/main_64.wim"
        );
        for value in [
            r"..\pe.wim",
            r"\..\x.wim",
            r"\a/b.wim",
            r"\a\b\c.wim",
            r"\PE\$choice.wim",
            r"\PE\a&&reboot.wim",
            r"\PE\Main.sdi",
            r"\PE\0123456789012345678901234567.wim",
            "\\x\nboot.wim",
        ] {
            assert!(path(value, ".wim").is_err(), "{value}");
        }
    }

    #[test]
    fn malformed_hive_offsets_and_free_cells_are_rejected() {
        let mut bytes = vec![0; 8192];
        bytes[..4].copy_from_slice(b"regf");
        bytes[40..44].copy_from_slice(&4096u32.to_le_bytes());
        bytes[4096..4100].copy_from_slice(b"hbin");
        for offset in [u32::MAX, 4096, 4095, 32] {
            bytes[36..40].copy_from_slice(&offset.to_le_bytes());
            let sum = checksum(&bytes);
            bytes[508..512].copy_from_slice(&sum.to_le_bytes());
            for size in [i32::MIN, -4096, -16, -4, 0, 80] {
                bytes[4128..4132].copy_from_slice(&size.to_le_bytes());
                assert!(read(&bytes).is_err());
            }
        }
    }
}
