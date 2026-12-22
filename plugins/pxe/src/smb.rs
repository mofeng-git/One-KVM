//! A read-only share per published Windows media version. SMB paths only
//! address entries in the selected disc, never files on the server filesystem.
use std::{
    collections::{BTreeSet, VecDeque},
    fs::{File, Metadata},
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};

use anyhow::{Context, Result};
use async_trait::async_trait;
use smb_server::{
    Access, BackendCapabilities, Bytes, DirEntry, FileInfo, FileTimes, Handle, OpenAction,
    OpenIntent, OpenOptions, Share, ShareBackend, SmbError, SmbPath, SmbResult, SmbServer,
};
use tokio::{
    net::{TcpListener, TcpStream},
    task::{spawn_blocking, JoinSet},
};

use crate::{
    catalog::unchanged,
    http::Server,
    iso::Kind,
    windows::{Media, Node},
};

pub const USER: &str = "onepxe";
const MAX_CONNECTIONS: usize = 16;
const MAX_READ: u32 = 128 * 1024;

#[derive(Default)]
pub struct Published {
    pub ids: BTreeSet<String>,
    pub password: String,
    pub problem: Option<String>,
    bytes: Arc<AtomicU64>,
}

impl Published {
    pub fn bytes_read(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed)
    }
}

fn published(server: &Server) -> BTreeSet<String> {
    let Some(catalog) = server.catalog.load_full() else {
        return BTreeSet::new();
    };
    catalog
        .published(&server.config)
        .filter(|(_, boot)| boot.kind == Kind::Windows)
        .map(|(image, _)| image.id.clone())
        .collect()
}

// The library binds by address only. Keep it on loopback and admit clients
// through a SO_BINDTODEVICE socket with the same subnet check as HTTP.
async fn relay(mut client: TcpStream, local: SocketAddr) -> io::Result<()> {
    let mut service = TcpStream::connect(local).await?;
    client.set_nodelay(true)?;
    service.set_nodelay(true)?;
    tokio::io::copy_bidirectional_with_sizes(&mut client, &mut service, 8192, 65536).await?;
    Ok(())
}

pub async fn run(server: Arc<Server>, mut bound: Option<TcpListener>) -> Result<()> {
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    loop {
        tick.tick().await;
        let ids = published(&server);
        if ids.is_empty() {
            bound.take();
            server.shares.store(None);
            continue;
        }
        let listener = match bound
            .take()
            .map_or_else(|| server.interface.listener(445), Ok)
        {
            Ok(listener) => listener,
            Err(error) => {
                // Retry the SMB port without interrupting other boot transfers.
                server.shares.store(Some(Arc::new(Published {
                    problem: Some(format!("{error:#}")),
                    ..Default::default()
                })));
                continue;
            }
        };
        serve(&server, listener, ids).await?;
        server.shares.store(None);
    }
}

async fn serve(
    server: &Arc<Server>,
    listener: TcpListener,
    mut ids: BTreeSet<String>,
) -> Result<()> {
    // A short-lived SMB-only account allows clients that require signing. Its
    // password is intentionally available to PXE clients through the boot script.
    let password = format!("{:032x}", rand::random::<u128>());
    let cache = Arc::new(Cache::default());
    let share = |id: &String| {
        let backend = DiscShare {
            server: server.clone(),
            id: id.clone(),
            cache: cache.clone(),
        };
        Share::new(id, backend)
            .user(USER, Access::Read)
            .listed(false)
            .durable_handles(false)
            .leases(false)
            .change_notify(false)
            .server_side_copy(false)
    };
    let mut builder = SmbServer::builder()
        .listen((Ipv4Addr::LOCALHOST, 0).into())
        .netbios_name("ONEKVM")
        .user(USER, &password)
        .require_signing(true)
        .share_listing(false)
        .apple_extensions(false)
        .max_connections(MAX_CONNECTIONS)
        .max_opens_per_connection(256)
        .max_read_size(MAX_READ)
        .max_write_size(65536);
    for id in &ids {
        builder = builder.share(share(id));
    }
    let smb = builder.build()?;
    let local = smb.bind().await?;
    let control = smb.config_handle();
    let service = smb.serve();
    tokio::pin!(service);
    let announce = |ids: &BTreeSet<String>| {
        server.shares.store(Some(Arc::new(Published {
            ids: ids.clone(),
            password: password.clone(),
            problem: None,
            bytes: cache.bytes.clone(),
        })));
    };
    announce(&ids);
    eprintln!(
        "Windows setup media available on {} TCP 445 (read only)",
        server.interface.name
    );
    let mut relays = JoinSet::new();
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    loop {
        tokio::select! {
            result = &mut service => return result.context("SMB service exited"),
            _ = tick.tick() => {
                let new = published(server);
                if new.is_empty() { return Ok(()); }
                if ids == new { continue; }
                for id in ids.difference(&new) { control.remove_share(id).await?; }
                for id in new.difference(&ids) { control.add_share(share(id)).await?; }
                ids = new;
                announce(&ids);
            }
            Some(_) = relays.join_next(), if !relays.is_empty() => {}
            accepted = listener.accept(), if relays.len() < MAX_CONNECTIONS => {
                let (client, addr) = accepted?;
                if let SocketAddr::V4(peer) = addr {
                    if server.interface.contains(*peer.ip()) {
                        relays.spawn(relay(client, local));
                    }
                }
            }
        }
    }
}

// Keep only the most recent setup indexes. The catalog itself retains only
// boot.wim extents. Already open handles hold the original index and file.
#[derive(Default)]
struct Cache {
    recent: Mutex<VecDeque<(String, Arc<Media>)>>,
    bytes: Arc<AtomicU64>,
}

impl Cache {
    fn get(&self, id: &str, file: &File) -> SmbResult<Arc<Media>> {
        let mut recent = self.recent.lock().map_err(|_| SmbError::NotSupported)?;
        if let Some(pos) = recent.iter().position(|(key, _)| key == id) {
            recent.swap(0, pos);
            return Ok(recent[0].1.clone());
        }
        let media = Arc::new(Media::open(file).map_err(|_| SmbError::NotSupported)?);
        recent.truncate(1);
        recent.push_front((id.to_owned(), media.clone()));
        Ok(media)
    }
}

struct DiscShare {
    server: Arc<Server>,
    id: String,
    cache: Arc<Cache>,
}

#[async_trait]
impl ShareBackend for DiscShare {
    fn capabilities(&self) -> BackendCapabilities {
        let mut caps = BackendCapabilities::default();
        caps.is_read_only = true;
        caps
    }

    async fn open(
        &self,
        path: &SmbPath,
        opts: OpenOptions,
    ) -> SmbResult<(Box<dyn Handle>, OpenAction)> {
        if opts.write
            || opts.write_attributes
            || opts.delete_on_close
            || !matches!(opts.intent, OpenIntent::Open)
        {
            return Err(SmbError::AccessDenied);
        }
        let catalog = self.server.catalog.load_full().ok_or(SmbError::NotFound)?;
        let config = self.server.config.clone();
        let id = self.id.clone();
        let cache = self.cache.clone();
        let key = path.components().join("/").to_lowercase();
        let handle = spawn_blocking(move || {
            let (image, _) = catalog
                .published(&config)
                .find(|(i, b)| i.id == id && b.kind == Kind::Windows)
                .ok_or(SmbError::NotFound)?;
            let (file, meta) = image
                .reopen(&catalog.library)
                .map_err(|_| SmbError::NotFound)?;
            let media = cache.get(&id, &file)?;
            let item = media.entries.get(&key).ok_or(SmbError::NotFound)?;
            if opts.directory && item.file.is_some() {
                return Err(SmbError::NotADirectory);
            }
            if opts.non_directory && item.file.is_none() {
                return Err(SmbError::IsDirectory);
            }
            Ok(DiscHandle {
                media,
                key,
                file: Arc::new(file),
                meta,
                bytes: cache.bytes.clone(),
            })
        })
        .await
        .map_err(|_| SmbError::NotSupported)??;
        Ok((Box::new(handle), OpenAction::Opened))
    }

    async fn unlink(&self, _: &SmbPath) -> SmbResult<()> {
        Err(SmbError::AccessDenied)
    }
    async fn rename(&self, _: &SmbPath, _: &SmbPath, _: bool) -> SmbResult<()> {
        Err(SmbError::AccessDenied)
    }
}

struct DiscHandle {
    media: Arc<Media>,
    key: String,
    file: Arc<File>,
    meta: Metadata,
    bytes: Arc<AtomicU64>,
}

impl DiscHandle {
    fn info(&self, node: &Node) -> FileInfo {
        let mut info = FileInfo::new(node.name.clone());
        let timestamp = self
            .meta
            .modified()
            .ok()
            .and_then(|t| FileTimes::all(t).last_write_time)
            .unwrap_or(0);
        info.creation_time = timestamp;
        info.last_access_time = timestamp;
        info.last_write_time = timestamp;
        info.change_time = timestamp;
        info.file_index = node.index;
        info.is_directory = node.file.is_none();
        info.read_only = true;
        if let Some(data) = &node.file {
            info.end_of_file = data.size;
            info.allocation_size = data.size.div_ceil(2048) * 2048;
        }
        info
    }
}

#[async_trait]
impl Handle for DiscHandle {
    async fn stat(&self) -> SmbResult<FileInfo> {
        Ok(self.info(&self.media.entries[&self.key]))
    }

    async fn read(&self, offset: u64, len: u32) -> SmbResult<Bytes> {
        let resource = self.media.entries[&self.key]
            .file
            .as_ref()
            .ok_or(SmbError::IsDirectory)?;
        let count = resource
            .size
            .saturating_sub(offset)
            .min(len.min(MAX_READ) as u64) as usize;
        if count == 0 {
            return Ok(Bytes::new());
        }
        let resource = resource.clone();
        let file = self.file.clone();
        let before = self.meta.clone();
        let block = spawn_blocking(move || {
            let mut bytes = vec![0; count];
            resource.read_at(&file, offset, &mut bytes)?;
            if !unchanged(&before, &file.metadata()?) {
                return Err(SmbError::NotFound);
            }
            Ok(Bytes::from(bytes))
        })
        .await
        .map_err(|_| SmbError::NotSupported)??;
        self.bytes.fetch_add(count as u64, Ordering::Relaxed);
        Ok(block)
    }

    async fn list_dir(&self, pattern: Option<&str>) -> SmbResult<Vec<DirEntry>> {
        if self.media.entries[&self.key].file.is_some() {
            return Err(SmbError::NotADirectory);
        }
        let prefix = if self.key.is_empty() {
            String::new()
        } else {
            format!("{}/", self.key)
        };
        let filter = pattern.unwrap_or("*").to_lowercase();
        let mut children = Vec::new();
        for (path, node) in self.media.entries.range(prefix.clone()..) {
            let Some(name) = path.strip_prefix(&prefix) else {
                break;
            };
            if !name.is_empty() && !name.contains('/') && matches_name(&filter, name) {
                children.push(DirEntry {
                    info: self.info(node),
                });
            }
        }
        Ok(children)
    }

    async fn write(&self, _: u64, _: &[u8]) -> SmbResult<u32> {
        Err(SmbError::AccessDenied)
    }
    async fn truncate(&self, _: u64) -> SmbResult<()> {
        Err(SmbError::AccessDenied)
    }
    async fn set_times(&self, _: FileTimes) -> SmbResult<()> {
        Err(SmbError::AccessDenied)
    }
    async fn set_attributes(&self, _: u32) -> SmbResult<()> {
        Err(SmbError::AccessDenied)
    }
    async fn flush(&self) -> SmbResult<()> {
        Ok(())
    }
    async fn close(self: Box<Self>) -> SmbResult<()> {
        Ok(())
    }
}

// MS-FSA filename expressions, including DOS_STAR, DOS_QM and DOS_DOT.
// Bound the search to a single filename and avoid recursive backtracking.
fn matches_name(pattern: &str, name: &str) -> bool {
    if matches!(pattern, "" | "*" | "*.*") {
        return true;
    }
    if !pattern.contains(['*', '?', '<', '>', '"']) {
        return pattern == name;
    }
    if pattern.chars().count() > 255 {
        return false;
    }
    let name: Vec<char> = name.chars().collect();
    let dot = name.iter().rposition(|&c| c == '.');
    let mut states = vec![false; name.len() + 1];
    states[0] = true;
    for token in pattern.chars() {
        if matches!(token, '*' | '<') {
            for i in 0..name.len() {
                if token == '*' || dot != Some(i) {
                    states[i + 1] |= states[i];
                }
            }
        } else {
            for i in (0..=name.len()).rev() {
                let skip = match token {
                    '>' => i == name.len() || name[i] == '.',
                    '"' => i == name.len(),
                    _ => false,
                };
                states[i] = (skip && states[i])
                    || (i > 0
                        && states[i - 1]
                        && match token {
                            '?' => true,
                            '>' => name[i - 1] != '.',
                            '"' => name[i - 1] == '.',
                            c => c == name[i - 1],
                        });
            }
        }
    }
    states[name.len()]
}

#[cfg(test)]
mod tests {
    use super::matches_name;

    #[test]
    fn windows_search_patterns() {
        for (pattern, name) in [
            ("*.*", "sources"),
            ("*.wim", "install.wim"),
            ("install*.swm", "install12.swm"),
            ("install>.swm", "install.swm"),
            ("install>.swm", "install2.swm"),
            ("<.dll", "foo.bar.dll"),
            ("<\"*", "sources"),
        ] {
            assert!(matches_name(pattern, name), "{pattern} {name}");
        }
        for (pattern, name) in [
            ("*.esd", "install.wim"),
            ("install?.swm", "install.swm"),
            ("install>.swm", "install12.swm"),
            ("setup.exe", "setup.exe.old"),
        ] {
            assert!(!matches_name(pattern, name), "{pattern} {name}");
        }
        assert!(!matches_name(&"*".repeat(256), "install.wim"));
    }
}
