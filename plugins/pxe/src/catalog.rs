use std::{
    fs::{self, File, Metadata, OpenOptions},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::OwnedFd,
    },
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{ensure, Context, Result};
use nix::{
    fcntl::{openat, OFlag},
    sys::inotify::{AddWatchFlags as Watch, InitFlags, Inotify},
    sys::stat::Mode,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::{
    iso::{self, Boot},
    Config,
};

// Bound both the resident index and the SDK health response (128 KiB).
const MAX_IMAGES: usize = 192;
const RULES: u8 = 1;

// A deleted file can still be read through its original descriptor. In-place
// changes must never mix parts of two media versions in an HTTP or SMB read.
pub fn unchanged(before: &Metadata, now: &Metadata) -> bool {
    now.len() == before.len()
        && (now.mtime(), now.mtime_nsec()) == (before.mtime(), before.mtime_nsec())
        && (now.nlink() == 0
            || (now.ctime(), now.ctime_nsec()) == (before.ctime(), before.ctime_nsec()))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Library {
    pub path: PathBuf,
    pub id: String,
}

fn digest(input: &[u8]) -> String {
    format!("{:x}", Sha256::digest(input))[..32].to_owned()
}

impl Library {
    pub fn read(path: &Path) -> Result<Self> {
        let meta = fs::symlink_metadata(path)?;
        ensure!(meta.is_dir(), "MSD images must be a directory");
        Ok(Self {
            path: path.to_owned(),
            id: Self::identity(path, &meta),
        })
    }

    fn identity(path: &Path, meta: &Metadata) -> String {
        let mut bytes = path.as_os_str().as_bytes().to_vec();
        bytes.extend(meta.dev().to_be_bytes());
        bytes.extend(meta.ino().to_be_bytes());
        digest(&bytes)
    }

    // Install the watch before walking the directory. One event is enough,
    // since each scan reconciles the full index and installs a new watch.
    pub fn watch(&self) -> Option<OwnedFd> {
        let events = Inotify::init(InitFlags::IN_CLOEXEC | InitFlags::IN_NONBLOCK).ok()?;
        events
            .add_watch(
                self.path.as_path(),
                Watch::IN_ONLYDIR
                    | Watch::IN_DONT_FOLLOW
                    | Watch::IN_CLOSE_WRITE
                    | Watch::IN_MOVE
                    | Watch::IN_DELETE
                    | Watch::IN_ATTRIB
                    | Watch::IN_DELETE_SELF
                    | Watch::IN_MOVE_SELF,
            )
            .ok()?;
        Some(events.into())
    }

    fn open(&self, name: &str) -> Result<File> {
        let flags = OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW;
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(flags.bits())
            .open(&self.path)?;
        ensure!(
            Self::identity(&self.path, &dir.metadata()?) == self.id,
            "MSD library changed"
        );
        let fd = openat(
            &dir,
            name,
            OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC | OFlag::O_RDONLY,
            Mode::empty(),
        )?;
        let file = File::from(fd);
        ensure!(file.metadata()?.is_file(), "Not a regular file");
        Ok(file)
    }

    fn version(&self, name: &str, meta: &Metadata) -> String {
        digest(
            format!(
                "{RULES}:{}:{name}:{}:{}:{}:{}:{}:{}:{}",
                self.id,
                meta.dev(),
                meta.ino(),
                meta.len(),
                meta.mtime(),
                meta.mtime_nsec(),
                meta.ctime(),
                meta.ctime_nsec()
            )
            .as_bytes(),
        )
    }
}

pub struct Image {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub boot: Result<Boot, String>,
}

impl Image {
    pub fn reopen(&self, library: &Library) -> Result<(File, Metadata)> {
        let file = library.open(&self.name)?;
        let meta = file.metadata()?;
        ensure!(library.version(&self.name, &meta) == self.id, "ISO changed");
        Ok((file, meta))
    }

    pub fn published(&self, config: &Config, library: &Library) -> bool {
        library.id == config.library && self.boot.is_ok() && config.selected.contains(&self.id)
    }

    fn status(&self, published: bool) -> Value {
        let mut row = json!({
            "name": self.name, "id": self.id, "size": self.size,
            "published": published,
        });
        match &self.boot {
            Ok(boot) => {
                row["kind"] = json!(boot.kind);
                row["title"] = json!(boot.title);
                row["download"] = json!(boot.download());
            }
            Err(reason) => row["reason"] = json!(reason),
        }
        row
    }
}

pub struct Catalog {
    pub library: Library,
    pub images: Vec<Arc<Image>>,
    pub truncated: bool,
}

impl Catalog {
    pub fn scan(library: Library, previous: Option<&Self>) -> Result<Self> {
        let mut images = Vec::new();
        let mut truncated = false;
        let mut status_size = 0;
        for entry in fs::read_dir(&library.path)? {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name.starts_with('.')
                || !name.to_ascii_lowercase().ends_with(".iso")
                || !entry.file_type()?.is_file()
            {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            let id = library.version(&name, &meta);
            let cached = previous.and_then(|old| old.images.iter().find(|i| i.id == id));
            let image = if let Some(image) = cached {
                image.clone()
            } else {
                let result = (|| {
                    let file = library.open(&name)?;
                    ensure!(
                        library.version(&name, &file.metadata()?) == id,
                        "ISO changed before scan"
                    );
                    let boot = iso::inspect(&file)?;
                    ensure!(
                        library.version(&name, &file.metadata()?) == id,
                        "ISO changed during scan"
                    );
                    Ok::<_, anyhow::Error>(boot)
                })();
                Arc::new(Image {
                    id,
                    name,
                    size: meta.len(),
                    boot: result.map_err(|e| e.to_string().chars().take(180).collect()),
                })
            };
            status_size += serde_json::to_vec(&image.status(false))?.len() + 1;
            if status_size > 96 * 1024 || images.len() == MAX_IMAGES {
                truncated = true;
                break;
            }
            images.push(image);
        }
        images.sort_by(|a, b| a.name.cmp(&b.name));
        ensure!(
            Library::read(&library.path).context("MSD library unavailable")? == library,
            "MSD library changed"
        );
        Ok(Self {
            library,
            images,
            truncated,
        })
    }

    pub fn rows(
        &self,
        config: Option<&Config>,
        shares: Option<&crate::smb::Published>,
    ) -> Vec<Value> {
        self.images
            .iter()
            .map(|i| {
                let ready = !i.boot.as_ref().is_ok_and(|b| b.kind == iso::Kind::Windows)
                    || shares.is_some_and(|s| s.ids.contains(&i.id));
                i.status(ready && config.is_some_and(|c| i.published(c, &self.library)))
            })
            .collect()
    }

    pub fn published<'a>(
        &'a self,
        config: &'a Config,
    ) -> impl Iterator<Item = (&'a Image, &'a Boot)> {
        self.images
            .iter()
            .filter(move |i| i.published(config, &self.library))
            .filter_map(|i| Some((i.as_ref(), i.boot.as_ref().ok()?)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn only_direct_regular_isos_and_versions_survive_a_scan() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join("sub.iso")).unwrap();
        for name in [
            "镜像.IsO",
            ".upload_test.iso",
            ".download_hidden.ISO",
            "sub.iso/file.iso",
            "disk.img",
            "new.iso.part",
        ] {
            fs::write(root.join(name), b"unknown").unwrap();
        }
        symlink(root.join("镜像.IsO"), root.join("link.iso")).unwrap();
        let library = Library::read(root).unwrap();
        let first = Catalog::scan(library.clone(), None).unwrap();
        assert_eq!(first.images.len(), 1);
        let image = &first.images[0];
        assert_eq!(image.name, "镜像.IsO");
        assert!(image.boot.is_err());
        let cached = Catalog::scan(library.clone(), Some(&first)).unwrap();
        assert!(Arc::ptr_eq(image, &cached.images[0]));
        let file = root.join(&image.name);
        fs::rename(root.join("new.iso.part"), &file).unwrap();
        assert!(image.reopen(&library).is_err());
        let updated = Catalog::scan(library.clone(), Some(&cached)).unwrap();
        assert_ne!(updated.images[0].id, image.id);
        fs::remove_file(&file).unwrap();
        symlink(root.join("disk.img"), &file).unwrap();
        assert!(updated.images[0].reopen(&library).is_err());
        assert!(Catalog::scan(library, Some(&updated))
            .unwrap()
            .images
            .is_empty());
    }

    #[test]
    fn replacing_the_msd_directory_requires_new_confirmation() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("images");
        fs::create_dir(&root).unwrap();
        let old = Library::read(&root).unwrap();
        fs::rename(&root, parent.path().join("old")).unwrap();
        fs::create_dir(&root).unwrap();
        assert_ne!(old, Library::read(&root).unwrap());
        fs::write(root.join("disk.iso"), "new").unwrap();
        assert!(old.open("disk.iso").is_err());
    }
}
