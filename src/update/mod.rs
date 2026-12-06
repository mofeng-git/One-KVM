use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::StreamExt;
use openssl::sha::Sha256;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{broadcast, RwLock, Semaphore};

use crate::error::{AppError, Result};
use crate::state::ShutdownAction;

const DEFAULT_UPDATE_BASE_URL: &str = "https://update.one-kvm.cn";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    Stable,
    Beta,
}

impl Default for UpdateChannel {
    fn default() -> Self {
        Self::Stable
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelsManifest {
    pub stable: String,
    pub beta: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleasesManifest {
    pub releases: Vec<ReleaseInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseInfo {
    pub version: String,
    pub channel: UpdateChannel,
    pub published_at: String,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub artifacts: HashMap<String, ArtifactInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtifactInfo {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReleaseNotesItem {
    pub version: String,
    pub published_at: String,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateOverviewResponse {
    pub success: bool,
    pub current_version: String,
    pub channel: UpdateChannel,
    pub latest_version: String,
    pub upgrade_available: bool,
    pub target_version: Option<String>,
    pub notes_between: Vec<ReleaseNotesItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpgradeRequest {
    pub channel: Option<UpdateChannel>,
    pub target_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum UpdatePhase {
    Idle,
    Checking,
    Downloading,
    Verifying,
    Installing,
    Restarting,
    Success,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateStatusResponse {
    pub success: bool,
    pub phase: UpdatePhase,
    pub progress: u8,
    pub current_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

pub struct UpdateService {
    client: reqwest::Client,
    base_url: String,
    status: RwLock<UpdateStatusResponse>,
    upgrade_permit: Arc<Semaphore>,
    cancellation: parking_lot::Mutex<Option<tokio_util::sync::CancellationToken>>,
}

impl UpdateService {
    pub fn new() -> Self {
        let base_url = std::env::var("ONE_KVM_UPDATE_BASE_URL")
            .ok()
            .filter(|url| !url.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_UPDATE_BASE_URL.to_string());

        Self {
            client: reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(15))
                .read_timeout(std::time::Duration::from_secs(60))
                .build().expect("update HTTP client"),
            cancellation: parking_lot::Mutex::new(None),
            base_url,
            status: RwLock::new(UpdateStatusResponse {
                success: true,
                phase: UpdatePhase::Idle,
                progress: 0,
                current_version: current_version_for_update(),
                target_version: None,
                message: None,
                last_error: None,
            }),
            upgrade_permit: Arc::new(Semaphore::new(1)),
        }
    }

    pub async fn status(&self) -> UpdateStatusResponse {
        self.status.read().await.clone()
    }

    pub async fn overview(&self, channel: UpdateChannel) -> Result<UpdateOverviewResponse> {
        let (channels, releases) = self.fetch_manifests().await?;

        let current_version = parse_version(&current_version_for_update())?;
        let latest_version = parse_version(&channel_head_version(&channels, channel))?;
        let current_parts = parse_version_parts(&current_version)?;
        let latest_parts = parse_version_parts(&latest_version)?;

        let mut notes_between = Vec::new();
        for release in &releases.releases {
            if release.channel != channel {
                continue;
            }
            let version_parts = match parse_version_parts(&release.version) {
                Ok(parts) => parts,
                Err(_) => continue,
            };
            if compare_version_parts(&version_parts, &current_parts) == std::cmp::Ordering::Greater
                && compare_version_parts(&version_parts, &latest_parts)
                    != std::cmp::Ordering::Greater
            {
                notes_between.push((
                    version_parts,
                    ReleaseNotesItem {
                        version: release.version.clone(),
                        published_at: release.published_at.clone(),
                        notes: release.notes.clone(),
                    },
                ));
            }
        }

        notes_between.sort_by(|a, b| compare_version_parts(&a.0, &b.0));
        let notes_between = notes_between.into_iter().map(|(_, item)| item).collect();

        let upgrade_available = !cfg!(target_env = "musl")
            && compare_versions(&latest_version, &current_version)? == std::cmp::Ordering::Greater;

        Ok(UpdateOverviewResponse {
            success: true,
            current_version: current_version.to_string(),
            channel,
            latest_version: latest_version.clone(),
            upgrade_available,
            target_version: if upgrade_available {
                Some(latest_version)
            } else {
                None
            },
            notes_between,
        })
    }

    pub fn start_upgrade(
        self: &Arc<Self>,
        req: UpgradeRequest,
        shutdown_tx: broadcast::Sender<ShutdownAction>,
    ) -> Result<()> {
        if cfg!(target_env = "musl") {
            return Err(AppError::BadRequest(
                "Upgrade One-KVM using the OpenWrt package manager".to_string(),
            ));
        }
        if req.channel.is_none() == req.target_version.is_none() {
            return Err(AppError::BadRequest(
                "Provide exactly one of channel or target_version".to_string(),
            ));
        }

        let permit = self
            .upgrade_permit
            .clone()
            .try_acquire_owned()
            .map_err(|_| AppError::BadRequest("Upgrade is already running".to_string()))?;

        let cancel = tokio_util::sync::CancellationToken::new();
        *self.cancellation.lock() = Some(cancel.clone());
        let service = self.clone();
        tokio::spawn(async move {
            let _permit = permit;
            if let Err(e) = service.execute_upgrade(req, shutdown_tx, cancel).await {
                service
                    .set_status(
                        UpdatePhase::Failed,
                        0,
                        None,
                        Some(e.to_string()),
                        Some(e.to_string()),
                    )
                    .await;
            }
            service.cancellation.lock().take();
        });

        Ok(())
    }

    pub fn cancel_upgrade(&self) -> Result<()> {
        let guard = self.cancellation.lock();
        let token = guard.as_ref().ok_or_else(|| AppError::BadRequest("No cancellable update is running".into()))?;
        token.cancel();
        Ok(())
    }

    async fn execute_upgrade(
        &self,
        req: UpgradeRequest,
        shutdown_tx: broadcast::Sender<ShutdownAction>,
        cancel: tokio_util::sync::CancellationToken,
    ) -> Result<()> {
        self.set_status(
            UpdatePhase::Checking,
            5,
            None,
            Some("Checking for updates".to_string()),
            None,
        )
        .await;

        let (channels, releases) = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(AppError::BadRequest("Update cancelled".into())),
            result = self.fetch_manifests() => result?,
        };

        let current_version = parse_version(&current_version_for_update())?;
        let target_version = if let Some(channel) = req.channel {
            parse_version(&channel_head_version(&channels, channel))?
        } else {
            parse_version(req.target_version.as_deref().unwrap_or_default())?
        };

        if compare_versions(&target_version, &current_version)? != std::cmp::Ordering::Greater {
            return Err(AppError::BadRequest(format!(
                "Target version {} must be greater than current version {}",
                target_version, current_version
            )));
        }

        let target_release = releases
            .releases
            .iter()
            .find(|r| r.version == target_version)
            .ok_or_else(|| AppError::NotFound(format!("Release {} not found", target_version)))?;

        let target_triple = current_target_triple()?;
        let artifact = target_release
            .artifacts
            .get(&target_triple)
            .ok_or_else(|| {
                AppError::NotFound(format!(
                    "No binary for target {} in version {}",
                    target_triple, target_version
                ))
            })?
            .clone();

        self.set_status(
            UpdatePhase::Downloading,
            10,
            Some(target_version.clone()),
            Some("Downloading binary".to_string()),
            None,
        )
        .await;

        let download_dir = tempfile::Builder::new()
            .prefix("one-kvm-update-")
            .tempdir()
            .map_err(|e| {
                AppError::Internal(format!("Failed to create update temp directory: {}", e))
            })?;
        let staging_path = download_dir.path().join("tmpfile");

        let artifact_url = self.resolve_url(&artifact.url);
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(AppError::BadRequest("Update cancelled".into())),
            result = self.download_and_verify(&artifact_url, &staging_path, &artifact) => result?,
        }
        // Once installation begins, cancellation cannot interrupt atomic replacement.
        {
            let mut guard = self.cancellation.lock();
            if cancel.is_cancelled() { return Err(AppError::BadRequest("Update cancelled".into())); }
            guard.take();
        }

        self.set_status(
            UpdatePhase::Installing,
            80,
            Some(target_version.clone()),
            Some("Replacing binary".to_string()),
            None,
        )
        .await;

        let restart_exe = self.install_binary(&staging_path).await?;
        drop(download_dir);

        self.set_status(
            UpdatePhase::Restarting,
            95,
            Some(target_version),
            Some("Restarting service".to_string()),
            None,
        )
        .await;

        shutdown_tx
            .send(ShutdownAction::Restart {
                exe_path: Some(restart_exe),
            })
            .map_err(|e| AppError::Internal(format!("Failed to request restart: {}", e)))?;
        Ok(())
    }

    async fn download_and_verify(
        &self,
        url: &str,
        output_path: &Path,
        artifact: &ArtifactInfo,
    ) -> Result<()> {
        let response = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|e| AppError::Internal(format!("Failed to download {}: {}", url, e)))?
            .error_for_status()
            .map_err(|e| AppError::Internal(format!("Download request failed: {}", e)))?;

        let mut file = tokio::fs::File::create(output_path).await?;
        let mut stream = response.bytes_stream();
        let mut downloaded: u64 = 0;

        while let Some(chunk) = stream.next().await {
            let chunk = chunk
                .map_err(|e| AppError::Internal(format!("Read download stream failed: {}", e)))?;
            file.write_all(&chunk).await?;
            downloaded += chunk.len() as u64;

            if artifact.size > 0 {
                let ratio = (downloaded as f64 / artifact.size as f64).clamp(0.0, 1.0);
                let progress = 10 + (ratio * 60.0) as u8;
                self.set_status(
                    UpdatePhase::Downloading,
                    progress,
                    None,
                    Some(format!(
                        "Downloading binary ({} / {} bytes)",
                        downloaded, artifact.size
                    )),
                    None,
                )
                .await;
            }
        }
        file.flush().await?;

        if artifact.size > 0 && downloaded != artifact.size {
            return Err(AppError::Internal(format!(
                "Downloaded size mismatch: expected {}, got {}",
                artifact.size, downloaded
            )));
        }

        self.set_status(
            UpdatePhase::Verifying,
            72,
            None,
            Some("Verifying sha256".to_string()),
            None,
        )
        .await;

        let actual_sha256 = compute_file_sha256(output_path).await?;
        let expected_sha256 = normalize_sha256(&artifact.sha256).ok_or_else(|| {
            AppError::Internal(format!(
                "Invalid sha256 format in manifest: {}",
                artifact.sha256
            ))
        })?;
        if actual_sha256 != expected_sha256 {
            return Err(AppError::Internal(format!(
                "SHA256 mismatch: expected {}, got {}",
                expected_sha256, actual_sha256
            )));
        }

        Ok(())
    }

    async fn install_binary(&self, staging_path: &Path) -> Result<PathBuf> {
        let current_exe = std::env::current_exe()
            .map_err(|e| AppError::Internal(format!("Failed to get current exe path: {}", e)))?;
        let exe_dir = current_exe.parent().ok_or_else(|| {
            AppError::Internal("Failed to determine executable directory".to_string())
        })?;

        let install_path = exe_dir.join("one-kvm.upgrade.new");

        tokio::fs::copy(staging_path, &install_path)
            .await
            .map_err(|e| {
                AppError::Internal(format!("Failed to stage binary into install path: {}", e))
            })?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = tokio::fs::metadata(&install_path).await?.permissions();
            perms.set_mode(0o755);
            tokio::fs::set_permissions(&install_path, perms).await?;
        }

        tokio::fs::rename(&install_path, &current_exe)
            .await
            .map_err(|e| AppError::Internal(format!("Failed to replace executable {}", e)))?;

        Ok(current_exe)
    }

    async fn fetch_manifests(&self) -> Result<(ChannelsManifest, ReleasesManifest)> {
        let channels = self.fetch_json("/v1/channels.json").await?;
        let releases = self.fetch_json("/v1/releases.json").await?;
        Ok((channels, releases))
    }

    async fn fetch_json<T: for<'de> Deserialize<'de>>(&self, path: &str) -> Result<T> {
        let url = format!("{}{}", self.base_url.trim_end_matches('/'), path);
        let response = self
            .client
            .get(&url)
            .timeout(std::time::Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| AppError::Internal(format!("Failed to fetch {}: {}", url, e)))?
            .error_for_status()
            .map_err(|e| AppError::Internal(format!("Request failed {}: {}", url, e)))?;

        response
            .json::<T>()
            .await
            .map_err(|e| AppError::Internal(format!("Invalid update response {}: {}", url, e)))
    }

    fn resolve_url(&self, url: &str) -> String {
        if url.starts_with("http://") || url.starts_with("https://") {
            url.to_string()
        } else {
            format!(
                "{}/{}",
                self.base_url.trim_end_matches('/'),
                url.trim_start_matches('/')
            )
        }
    }

    async fn set_status(
        &self,
        phase: UpdatePhase,
        progress: u8,
        target_version: Option<String>,
        message: Option<String>,
        last_error: Option<String>,
    ) {
        let mut status = self.status.write().await;
        status.phase = phase;
        status.progress = progress;
        if target_version.is_some() {
            status.target_version = target_version;
        }
        status.message = message;
        status.last_error = last_error;
        status.success = status.phase != UpdatePhase::Failed;
        status.current_version = current_version_for_update();
    }
}

fn current_version_for_update() -> String {
    std::env::var("ONE_KVM_UPDATE_CURRENT_VERSION")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

fn parse_version(input: &str) -> Result<String> {
    parse_version_parts(input)?;
    Ok(input.to_string())
}

fn compare_versions(a: &str, b: &str) -> Result<std::cmp::Ordering> {
    let pa = parse_version_parts(a)?;
    let pb = parse_version_parts(b)?;
    Ok(compare_version_parts(&pa, &pb))
}

fn parse_version_parts(input: &str) -> Result<[u64; 3]> {
    let parts: Vec<&str> = input.split('.').collect();
    if parts.len() != 3 {
        return Err(AppError::Internal(format!(
            "Invalid version {}, expected x.x.x",
            input
        )));
    }
    let mut out = [0u64; 3];
    for (i, p) in parts.iter().enumerate() {
        if p.is_empty() || !p.chars().all(|c| c.is_ascii_digit()) {
            return Err(AppError::Internal(format!(
                "Invalid version {}, expected numeric x.x.x",
                input
            )));
        }
        out[i] = p
            .parse::<u64>()
            .map_err(|e| AppError::Internal(format!("Invalid version component {}: {}", p, e)))?;
    }
    Ok(out)
}

fn channel_head_version(channels: &ChannelsManifest, channel: UpdateChannel) -> String {
    match channel {
        UpdateChannel::Stable => channels.stable.clone(),
        UpdateChannel::Beta => channels.beta.clone(),
    }
}

fn compare_version_parts(a: &[u64; 3], b: &[u64; 3]) -> std::cmp::Ordering {
    a[0].cmp(&b[0]).then(a[1].cmp(&b[1])).then(a[2].cmp(&b[2]))
}

async fn compute_file_sha256(path: &Path) -> Result<String> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 8192];

    loop {
        let bytes_read = file.read(&mut buffer).await?;
        if bytes_read == 0 {
            break;
        }
        hasher.update(&buffer[..bytes_read]);
    }

    let digest = hasher.finish();
    let mut checksum = String::with_capacity(digest.len() * 2);
    for byte in digest {
        write!(&mut checksum, "{byte:02x}").expect("writing to a String cannot fail");
    }
    Ok(checksum)
}

fn normalize_sha256(input: &str) -> Option<String> {
    let token = input.split_whitespace().next()?.trim().to_lowercase();
    if token.len() != 64 || !token.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(token)
}

fn current_target_triple() -> Result<String> {
    let triple = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        ("linux", "arm") => "armv7-unknown-linux-gnueabihf",
        _ => {
            return Err(AppError::BadRequest(format!(
                "Unsupported platform {}-{}",
                std::env::consts::OS,
                std::env::consts::ARCH
            )));
        }
    };
    Ok(triple.to_string())
}

#[cfg(test)]
mod tests {
    use super::compute_file_sha256;

    #[tokio::test]
    async fn file_sha256_is_lowercase_hex() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("payload");
        tokio::fs::write(&path, b"one-kvm").await.unwrap();

        assert_eq!(
            compute_file_sha256(&path).await.unwrap(),
            "f62202e0a47f1ebb56427006019524c680f15d769d70479b9dbc35f550e86e5e"
        );
    }
}
