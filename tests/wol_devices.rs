use one_kvm::{db::open_database_pool, runtime::RuntimeBuilder};
use reqwest::{header, Client, Method, StatusCode};
use serde_json::{json, Value};

const DEVICES: &str = "/api/atx/wol/devices";
const FIRST: &str = "02:00:00:00:00:01";
const FIRST_PATH: &str = "/api/atx/wol/devices/02%3A00%3A00%3A00%3A00%3A01";

#[tokio::test]
async fn saved_devices_are_durable_and_independent_of_history() {
    let data = tempfile::tempdir().unwrap();
    let db = open_database_pool(data.path()).await.unwrap();
    assert!(db.wol_devices().upsert(FIRST, "服务").await.unwrap());
    assert!(db.wol_history().list(50).await.unwrap().is_empty());
    db.wol_history().record(FIRST).await.unwrap();
    let history = db.wol_history().list(50).await.unwrap();
    assert!(db.wol_devices().upsert(FIRST, "Renamed").await.unwrap());
    assert_eq!(db.wol_history().list(50).await.unwrap(), history);

    sqlx::query("UPDATE wol_history SET updated_at = 0")
        .execute(db.pool())
        .await
        .unwrap();
    for index in 1..=51 {
        db.wol_history()
            .record(&format!("02:00:00:00:01:{index:02X}"))
            .await
            .unwrap();
    }
    let history = db.wol_history().list(60).await.unwrap();
    assert_eq!(history.len(), 50);
    assert!(!history.iter().any(|(mac, _)| mac == FIRST));
    db.pool().close().await;
    let db = open_database_pool(data.path()).await.unwrap();
    let devices = db.wol_devices();
    assert_eq!(
        devices.list().await.unwrap(),
        vec![(FIRST.into(), "Renamed".into())]
    );
    db.wol_history().record(FIRST).await.unwrap();
    assert_eq!(devices.list().await.unwrap()[0].1, "Renamed");
    let history = db.wol_history().list(50).await.unwrap();
    devices.remove(FIRST).await.unwrap();
    devices.remove(FIRST).await.unwrap();
    assert!(devices.list().await.unwrap().is_empty());
    assert_eq!(db.wol_history().list(50).await.unwrap(), history);
}

#[tokio::test]
async fn wol_device_capacity_is_atomic_and_allows_edits() {
    let data = tempfile::tempdir().unwrap();
    let db = open_database_pool(data.path()).await.unwrap();
    let devices = db.wol_devices();
    for index in 0..49 {
        assert!(devices
            .upsert(&format!("02:00:00:00:01:{index:02X}"), "Same")
            .await
            .unwrap());
    }
    let other = "02:00:00:00:02:01";
    let (a, b) = tokio::join!(devices.upsert(FIRST, "A"), devices.upsert(other, "B"));
    let (saved, rejected) = match (a.unwrap(), b.unwrap()) {
        (true, false) => (FIRST, other),
        (false, true) => (other, FIRST),
        result => panic!("expected one available slot, got {result:?}"),
    };
    let (a, b) = tokio::join!(devices.upsert(saved, "New"), devices.upsert(saved, "new"));
    assert!(a.unwrap() && b.unwrap());
    let rows = devices.list().await.unwrap();
    assert_eq!(rows.len(), 50);
    assert_eq!(rows[0].0, saved);
    assert!(rows[0].1.eq_ignore_ascii_case("new"));
    devices.remove(saved).await.unwrap();
    assert!(devices.upsert(rejected, "Replacement").await.unwrap());
    assert_eq!(devices.list().await.unwrap().len(), 50);
}

struct Api {
    base: String,
    cookie: String,
    client: Client,
}

impl Api {
    async fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        auth: bool,
    ) -> reqwest::Response {
        let mut request = self.client.request(method, format!("{}{path}", self.base));
        if let Some(body) = body {
            request = request.json(&body);
        }
        if auth {
            request = request.header(header::COOKIE, &self.cookie);
        }
        request.send().await.unwrap()
    }

    async fn save(&self, mac: &str, alias: &str) -> reqwest::Response {
        self.request(
            Method::POST,
            DEVICES,
            Some(json!({"mac_address": mac, "alias": alias})),
            true,
        )
        .await
    }

    async fn list(&self) -> Value {
        let result = self.request(Method::GET, DEVICES, None, true).await;
        assert_eq!(result.status(), StatusCode::OK);
        result.json().await.unwrap()
    }
}

#[tokio::test]
async fn wol_device_routes_enforce_auth_and_validate_without_sending() {
    let data = tempfile::tempdir().unwrap();
    let mut runtime = RuntimeBuilder::new(data.path().to_path_buf())
        .build()
        .await
        .unwrap();
    assert!(runtime.state().atx.read().await.is_none());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut api = Api {
        base: format!("http://{}", listener.local_addr().unwrap()),
        client: Client::builder().no_proxy().build().unwrap(),
        cookie: String::new(),
    };
    let router = runtime.router();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let credentials = json!({"username":"wol-test", "password":"temporary-test-password", "hid_backend":"none", "ttyd_enabled":false, "msd_enabled":false});
    let setup = api
        .request(
            Method::POST,
            "/api/setup/init",
            Some(credentials.clone()),
            false,
        )
        .await;
    assert_eq!(setup.status(), StatusCode::OK);
    let login = api
        .request(Method::POST, "/api/auth/login", Some(credentials), false)
        .await;
    assert_eq!(login.status(), StatusCode::OK);
    api.cookie = login.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    for (method, path) in [
        (Method::GET, DEVICES),
        (Method::POST, DEVICES),
        (Method::DELETE, FIRST_PATH),
    ] {
        let body =
            (method == Method::POST).then(|| json!({"mac_address": FIRST, "alias": "Anonymous"}));
        assert_eq!(
            api.request(method, path, body, false).await.status(),
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(api.list().await, json!({"devices":[]}));

    for mac in ["  02-00-00-00-00-01 ", "020000000001", FIRST] {
        let response = api.save(mac, "  <b>服务 🐧 '  ").await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.json::<Value>().await.unwrap(),
            json!({"mac_address":FIRST, "alias":"<b>服务 🐧 '"})
        );
    }
    let valid_alias = "🐧".repeat(64);
    assert_eq!(
        api.save("02:00:00:00:00:ab", &valid_alias).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        api.save("02:00:00:00:00:AC", &valid_alias).await.status(),
        StatusCode::OK
    );
    let before = api.list().await;
    assert_eq!(before["devices"].as_array().unwrap().len(), 3);
    assert_eq!(before["devices"][1]["mac_address"], "02:00:00:00:00:AB");

    for (mac, alias) in [
        ("invalid", "Desk".into()),
        (FIRST, " ".into()),
        (FIRST, "🐧".repeat(65)),
        (FIRST, "\tDesk".into()),
        (FIRST, "Desk\nName".into()),
        (FIRST, "Desk\u{0085}".into()),
    ] {
        assert_eq!(
            api.save(mac, &alias).await.status(),
            StatusCode::BAD_REQUEST
        );
    }
    for invalid in [
        json!({"mac_address":FIRST}),
        json!({"mac_address":FIRST,"alias":7}),
    ] {
        assert_eq!(
            api.request(Method::POST, DEVICES, Some(invalid), true)
                .await
                .status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
    assert_eq!(
        api.client
            .post(format!("{}{DEVICES}", api.base))
            .header(header::COOKIE, &api.cookie)
            .header(header::CONTENT_TYPE, "application/json")
            .body("{")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(api.list().await, before);

    let history_path = "/api/atx/wol/history?limit=5";
    let history = api.request(Method::GET, history_path, None, true).await;
    assert_eq!(
        history.json::<Value>().await.unwrap(),
        json!({"history":[]})
    );
    runtime
        .state()
        .db
        .wol_history()
        .record(FIRST)
        .await
        .unwrap();
    let history = api
        .request(Method::GET, history_path, None, true)
        .await
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(history["history"][0]["mac_address"], FIRST);
    assert!(history["history"][0]["updated_at"].is_i64());
    assert_eq!(history["history"][0].as_object().unwrap().len(), 2);

    for _ in 0..2 {
        let removed = api.request(Method::DELETE, FIRST_PATH, None, true).await;
        assert_eq!(removed.status(), StatusCode::OK);
        assert_eq!(
            removed.json::<Value>().await.unwrap(),
            json!({"success":true})
        );
    }
    assert_eq!(
        api.request(Method::GET, history_path, None, true)
            .await
            .json::<Value>()
            .await
            .unwrap(),
        history
    );
    for index in 0..48 {
        assert!(runtime
            .state()
            .db
            .wol_devices()
            .upsert(&format!("02:00:00:01:00:{index:02X}"), "Fixture")
            .await
            .unwrap());
    }
    assert_eq!(
        api.save(FIRST, "At capacity").await.status(),
        StatusCode::CONFLICT
    );
    sqlx::query("DROP TABLE wol_devices")
        .execute(runtime.state().db.pool())
        .await
        .unwrap();
    assert_eq!(
        api.request(Method::GET, DEVICES, None, true).await.status(),
        StatusCode::INTERNAL_SERVER_ERROR
    );
    server.abort();
    runtime.shutdown().await;
}
