#![cfg(target_os = "linux")]

mod catalog;
mod http;
mod iso;
mod network;
mod smb;
mod windows;

use std::{os::fd::OwnedFd, sync::Arc, time::Duration};

use anyhow::{bail, ensure, Context, Result};
use arc_swap::ArcSwapOption;
use one_kvm_plugin_sdk::{
    runtime::{Client, Service},
    Status,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::{
    io::unix::AsyncFd,
    sync::{oneshot, Mutex, Notify},
    task::JoinHandle,
};

use catalog::{Catalog, Library};
use network::{interfaces, Network};

#[derive(Default, Deserialize)]
struct Config {
    interface: String,
    port: u16,
    mode: String,
    efi: String,
    pool_start: String,
    pool_end: String,
    lease_minutes: u32,
    gateway: String,
    dns: String,
    library: String,
    selected: Vec<String>,
}

struct Task {
    stop: oneshot::Sender<()>,
    join: JoinHandle<()>,
}

#[derive(Clone)]
struct Plugin(Arc<State>);

impl std::ops::Deref for Plugin {
    type Target = State;
    fn deref(&self) -> &State {
        &self.0
    }
}

struct State {
    client: Client,
    config: Arc<Config>,
    task: Mutex<Option<Task>>,
    url: ArcSwapOption<String>,
    catalog: Arc<ArcSwapOption<Catalog>>,
    problem: ArcSwapOption<String>,
    scan_error: ArcSwapOption<String>,
    shares: Arc<ArcSwapOption<smb::Published>>,
    rescan: Notify,
}

impl Plugin {
    async fn current_library(&self) -> Result<Library> {
        // The SDK already times out this IPC request. A second, shorter timeout
        // can tear down healthy transfers while a busy host is paging.
        let path = self.client.images_dir().await?;
        tokio::task::spawn_blocking(move || Library::read(&path))
            .await?
            .context("MSD images directory unavailable")
    }

    async fn scan(&self, refresh: bool) -> Result<Option<AsyncFd<OwnedFd>>> {
        let library = self.current_library().await?;
        let previous = self.catalog.load_full();
        if previous.as_ref().is_some_and(|c| c.library != library) {
            self.catalog.store(None);
            self.shutdown().await;
            self.problem.store(Some(Arc::new(
                "MSD library changed. Confirm the new directory before serving".into(),
            )));
        }
        let cached = if refresh { None } else { previous };
        let (watch, catalog) = tokio::task::spawn_blocking(move || {
            (library.watch(), Catalog::scan(library, cached.as_deref()))
        })
        .await?;
        self.catalog.store(Some(Arc::new(catalog?)));
        Ok(watch.and_then(|fd| AsyncFd::new(fd).ok()))
    }

    async fn stop_task(&self, interruption: Option<Arc<String>>) {
        let mut guard = self.task.lock().await;
        if let Some(task) = guard.take() {
            let interrupted = task.stop.send(()).is_ok();
            let _ = task.join.await;
            // A successful rescan can clear the current scan error. Retain the
            // cause of an unexpected stop until the operator starts PXE again.
            if let Some(reason) = interruption.filter(|_| interrupted) {
                eprintln!("PXE stopped after MSD scan failed: {reason}");
                self.problem.store(Some(reason));
            }
        }
    }

    async fn serve(&self, mut stop: oneshot::Receiver<()>) -> Result<()> {
        let catalog = self.catalog.load_full().context("Waiting for MSD scan")?;
        let library = tokio::select! {
            _ = &mut stop => return Ok(()),
            result = self.current_library() => result?,
        };
        ensure!(
            catalog.library.id == self.config.library && library == catalog.library,
            "Confirm the current MSD library"
        );
        ensure!(self.config.port >= 1024, "Invalid HTTP port");
        let windows = catalog
            .published(&self.config)
            .any(|(_, b)| b.kind == iso::Kind::Windows);
        let (network, listener) = tokio::select! {
            _ = &mut stop => return Ok(()),
            result = Network::launch(&self.config, &self.client.data, windows) => result?,
        };
        let server = Arc::new(http::Server {
            interface: network.interface.clone(),
            config: self.config.clone(),
            catalog: self.catalog.clone(),
            shares: self.shares.clone(),
        });
        let smb = smb::run(server.clone(), network.smb);
        tokio::pin!(smb);
        self.url
            .store(Some(Arc::new(network.interface.url(self.config.port))));
        let http = server.run(listener);
        tokio::pin!(http);
        let mut timer = tokio::time::interval(Duration::from_secs(1));
        loop {
            tokio::select! {
                _ = &mut stop => {
                    network.child.shutdown().await;
                    return Ok(());
                }
                result = &mut http => return result.context("HTTP listener stopped"),
                result = &mut smb => return result.context("SMB listener stopped"),
                _ = timer.tick() => {
                    ensure!(interfaces()?.contains(&network.interface), "Interface or IP address removed");
                    network.child.status().await.context("dnsmasq stopped")?;
                }
            }
        }
    }
}

impl Service for Plugin {
    async fn status(&self) -> Result<Status> {
        let catalog = self.catalog.load_full();
        let active = self
            .task
            .lock()
            .await
            .as_ref()
            .is_some_and(|t| !t.join.is_finished());
        let url = self.url.load_full();
        let shares = self.shares.load_full();
        let mut interfaces = interfaces().unwrap_or_default();
        interfaces.truncate(128);
        let fields = json!({
            "serving": active,
            "url": url.as_deref(),
            "smb": shares.as_ref().is_some_and(|s| !s.ids.is_empty()),
            "smb_bytes": shares.as_deref().map_or(0, smb::Published::bytes_read),
            "interfaces": interfaces,
            "library": catalog.as_ref().map(|c| json!({"id": c.library.id, "path": c.library.path})),
            "images": catalog.as_ref().map(|c| c.rows(url.as_ref().map(|_| self.config.as_ref()), shares.as_deref())),
            "truncated": catalog.as_ref().is_some_and(|c| c.truncated),
            "problem": self.scan_error.load_full().or_else(|| self.problem.load_full()).as_deref()
                .or_else(|| shares.as_deref().and_then(|s| s.problem.as_ref())),
        });
        Ok(Status {
            fields: fields.as_object().unwrap().clone(),
            error: None,
        })
    }

    async fn action(&self, id: &str) -> Result<Value> {
        match id {
            "rescan" => self.rescan.notify_one(),
            "start_serving" => {
                let mut task = self.task.lock().await;
                ensure!(
                    task.as_ref().is_none_or(|t| t.join.is_finished()),
                    "PXE already running"
                );
                self.problem.store(None);
                let (stop, rx) = oneshot::channel();
                let worker = self.clone();
                let join = tokio::spawn(async move {
                    if let Err(e) = worker.serve(rx).await {
                        worker.problem.store(Some(Arc::new(format!("{e:#}"))));
                    }
                    worker.url.store(None);
                    worker.shares.store(None);
                });
                *task = Some(Task { stop, join });
            }
            "stop_serving" => self.shutdown().await,
            _ => bail!("Unknown PXE action"),
        }
        Ok(Value::Null)
    }

    async fn shutdown(&self) {
        self.stop_task(None).await;
    }
}

pub async fn start(client: Client) -> Result<impl Service> {
    let plugin = Plugin(Arc::new(State {
        config: Arc::new(client.read_config().await?),
        client,
        task: Mutex::new(None),
        url: ArcSwapOption::empty(),
        catalog: Arc::new(ArcSwapOption::empty()),
        problem: ArcSwapOption::empty(),
        scan_error: ArcSwapOption::empty(),
        shares: Arc::new(ArcSwapOption::empty()),
        rescan: Notify::new(),
    }));
    let worker = plugin.clone();
    tokio::spawn(async move {
        let mut refresh = true;
        loop {
            let watch = match worker.scan(refresh).await {
                Ok(watch) => {
                    worker.scan_error.store(None);
                    watch
                }
                Err(e) => {
                    worker.catalog.store(None);
                    let reason = Arc::new(format!("MSD scan failed: {e:#}"));
                    worker.scan_error.store(Some(reason.clone()));
                    worker.stop_task(Some(reason)).await;
                    None
                }
            };
            // Coalesce writes and renames. Poll as well, for changes to the
            // host configuration and filesystems that do not provide inotify.
            let changed = async {
                if let Some(events) = watch {
                    let _ = events.readable().await;
                    tokio::time::sleep(Duration::from_millis(300)).await;
                } else {
                    std::future::pending::<()>().await;
                }
            };
            refresh = tokio::select! {
                _ = worker.rescan.notified() => true,
                _ = changed => false,
                _ = tokio::time::sleep(Duration::from_secs(3)) => false,
            };
        }
    });
    Ok(plugin)
}
