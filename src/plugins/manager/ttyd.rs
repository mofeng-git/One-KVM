use super::PluginManager;

#[tokio::test]
async fn migrate_once_without_enabling_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::DatabasePool::new(&dir.path().join("test.db"))
        .await
        .unwrap();
    db.init_schema().await.unwrap();
    let store = crate::config::ConfigStore::new(db.clone_pool());
    let root = dir.path().join("plugins");
    let old = r#"{"extensions":{"ttyd":{"enabled":true,"shell":"/bin/sh"}}}"#;
    sqlx::query("INSERT OR REPLACE INTO config (key,value,updated_at) VALUES ('app_config',?,datetime('now'))")
        .bind(old).execute(&db.clone_pool()).await.unwrap();
    store.load_with_plugins(&root).await.unwrap();
    let stored: (String,) = sqlx::query_as("SELECT value FROM config WHERE key='app_config'")
        .fetch_one(&db.clone_pool())
        .await
        .unwrap();
    assert!(!stored.0.contains("extensions"));
    super::migrate_terminal_shell(&root, "/bin/bash")
        .await
        .unwrap();
    let settings: super::Settings =
        serde_json::from_slice(&std::fs::read(root.join("ttyd/settings.json")).unwrap()).unwrap();
    assert_eq!(settings.config["shell"], "/bin/sh");
    assert!(!settings.autostart);
}

#[tokio::test]
async fn install_and_remove_terminal_keep_disabled_and_use_private_socket() {
    let dir = tempfile::tempdir().unwrap();
    let manager = PluginManager::new(dir.path().join("plugins"));
    let mut manifest: serde_json::Value =
        serde_json::from_str(include_str!("../../../plugins/ttyd/manifest.json")).unwrap();
    manifest["os"] = std::env::consts::OS.into();
    manifest["arch"] = std::env::consts::ARCH.into();
    let json = serde_json::to_vec(&manifest).unwrap();
    let package = dir.path().join("test.onepkg");
    std::fs::write(
        &package,
        [
            one_kvm_plugin_sdk::MAGIC,
            &(json.len() as u32).to_be_bytes(),
            &json,
            b"placeholder",
        ]
        .concat(),
    )
    .unwrap();
    manager.provision(package).await.unwrap();
    assert!(manager.terminal_socket().await.is_err());
    {
        let mut plugins = manager.plugins.lock().await;
        let plugin = plugins.get_mut("ttyd").unwrap();
        assert!(!plugin.enabled);
        assert!(plugin.worker.is_none());
        plugin.runtime.write().await.phase = "running";
    }
    assert_eq!(
        manager.terminal_socket().await.unwrap(),
        manager.root.join("ttyd/data/ttyd.sock")
    );
    manager.uninstall("ttyd").await.unwrap();
    assert!(manager.terminal_socket().await.is_err());
    assert!(!manager.root.join("ttyd").exists());
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "requires a local ttyd executable and ONE_KVM_TEST_TTYD_PACKAGE"]
async fn real_terminal_package_lifecycle() {
    use std::time::Duration;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    let package = std::path::PathBuf::from(std::env::var_os("ONE_KVM_TEST_TTYD_PACKAGE").unwrap());
    let dir = tempfile::tempdir().unwrap();
    let manager = PluginManager::new(dir.path().join("plugins"));
    let server = manager
        .capabilities
        .serve(std::sync::Weak::new())
        .await
        .unwrap();
    *manager.server.lock().await = Some(server);
    assert_eq!(manager.provision(package.clone()).await.unwrap(), "ttyd");
    assert!(manager.terminal_socket().await.is_err());

    manager
        .configure("ttyd", Some(true), None, None)
        .await
        .unwrap();
    for cycle in 0..3 {
        let stream = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Ok(path) = manager.terminal_socket().await {
                    assert!(path.starts_with(dir.path()));
                    if let Ok(stream) = tokio::net::UnixStream::connect(path).await {
                        break stream;
                    }
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("terminal did not become ready");
        let mut req = "ws://localhost/api/terminal/ws"
            .into_client_request()
            .unwrap();
        req.headers_mut()
            .insert("Sec-WebSocket-Protocol", "tty".parse().unwrap());
        let (socket, _) = tokio_tungstenite::client_async(req, stream).await.unwrap();
        let sessions = crate::auth::SessionStore::new(60);
        let session = sessions.create("terminal-test").await.unwrap();
        let id = session.id.clone();
        let task = tokio::spawn(async move {
            session
                .run_until_ended(async move {
                    let _socket = socket;
                    std::future::pending::<()>().await
                })
                .await;
        });
        sessions.delete(&id).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        if cycle == 0 {
            let mut bytes = std::fs::read(&package).unwrap();
            let len = u32::from_be_bytes(bytes[8..12].try_into().unwrap()) as usize;
            bytes.truncate(12 + len);
            bytes.extend_from_slice(b"invalid executable");
            let broken = dir.path().join("broken.onepkg");
            std::fs::write(&broken, bytes).unwrap();
            let active = manager.root.join("ttyd/active.json");
            let before = std::fs::read(&active).unwrap();
            assert!(manager.install(broken).await.is_err());
            assert_eq!(std::fs::read(&active).unwrap(), before);
        } else if cycle == 1 {
            manager.install(package.clone()).await.unwrap();
        }
    }
    manager
        .configure("ttyd", Some(false), None, None)
        .await
        .unwrap();
    assert!(manager.terminal_socket().await.is_err());
    let replaced = manager.install(package).await.unwrap();
    assert!(!replaced.enabled);
    manager.uninstall("ttyd").await.unwrap();
    assert!(!manager.root.join("ttyd").exists());
    manager.shutdown().await;
}
