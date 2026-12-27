#[cfg(unix)]
use anyhow::ensure;
use anyhow::Result;
use one_kvm_plugin_sdk::{embedded::EmbeddedProcess, runtime::run};
use serde::Deserialize;
use tokio::process::Command;

#[derive(Deserialize)]
struct Config {
    shell: String,
}

#[tokio::main]
async fn main() -> Result<()> {
    run(|client| async move {
        let config: Config = client.read_config().await?;
        #[cfg(unix)]
        let binary = "/usr/bin/ttyd";
        #[cfg(windows)]
        let binary = std::env::var_os("ONE_KVM_TTYD_PATH")
            .filter(|path| !path.is_empty())
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var_os("ONE_KVM_HOST_DIR")
                    .map(|dir| std::path::PathBuf::from(dir).join("ttyd.win32.exe"))
            })
            .unwrap_or_else(|| "ttyd.win32.exe".into());
        let mut command = Command::new(binary);
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileTypeExt;
            let socket = client.data.join("ttyd.sock");
            match std::fs::symlink_metadata(&socket) {
                Ok(metadata) => {
                    ensure!(
                        metadata.file_type().is_socket(),
                        "Unexpected ttyd socket path"
                    );
                    ensure!(
                        tokio::net::UnixStream::connect(&socket).await.is_err(),
                        "Terminal already running"
                    );
                    std::fs::remove_file(&socket)?;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            command.arg("-i").arg(socket);
        }
        #[cfg(windows)]
        {
            command.args(["-i", "127.0.0.1", "-p", "7681"]);
            if let Some(home) = std::env::var_os("USERPROFILE") {
                command.arg("-w").arg(home);
            }
        }
        let shell = if config.shell.trim().is_empty() {
            if cfg!(windows) {
                "cmd"
            } else {
                "/bin/bash"
            }
        } else {
            &config.shell
        };
        command.args(["-b", "/api/terminal", "-W", shell]);
        command.env_remove("ONE_KVM_HOST_DIR");
        EmbeddedProcess::system(command)
    })
    .await
}
