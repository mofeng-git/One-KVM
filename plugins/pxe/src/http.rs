use std::{
    convert::Infallible,
    io::{self, SeekFrom},
    net::Ipv4Addr,
    sync::Arc,
    time::Duration,
};

use arc_swap::ArcSwapOption;
use axum::{
    body::Body,
    http::{header, HeaderMap, Method, Request, StatusCode},
    response::{IntoResponse, Response},
};
use hyper::{server::conn::http1, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::{
    io::{AsyncReadExt, AsyncSeekExt},
    net::TcpListener,
    task::JoinSet,
};

use crate::{
    catalog::{unchanged, Catalog},
    iso::{Kind, Resource},
    network::Interface,
    smb, windows, Config,
};

pub struct Server {
    pub interface: Interface,
    pub config: Arc<Config>,
    pub catalog: Arc<ArcSwapOption<Catalog>>,
    pub shares: Arc<ArcSwapOption<smb::Published>>,
}

impl Server {
    pub async fn run(self: Arc<Self>, listener: TcpListener) -> io::Result<()> {
        // Dropping the JoinSet on stop cancels all connections and streaming reads.
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                Some(_) = connections.join_next(), if !connections.is_empty() => {}
                result = listener.accept(), if connections.len() < 16 => {
                    let (stream, from) = result?;
                    let std::net::IpAddr::V4(ip) = from.ip() else { continue };
                    if !self.interface.contains(ip) { continue; }
                    let server = self.clone();
                    connections.spawn(async move {
                        let service = service_fn(move |req| {
                            let server = server.clone();
                            async move { Ok::<_, Infallible>(server.request(ip, req).await) }
                        });
                        let _ = http1::Builder::new().timer(TokioTimer::new())
                            .header_read_timeout(Duration::from_secs(10))
                            .max_buf_size(16384).keep_alive(false)
                            .serve_connection(TokioIo::new(stream), service).await;
                    });
                }
            }
        }
    }

    fn record(ip: Ipv4Addr, title: &str, resource: &str) {
        tracing::info!("HTTP {ip} {resource} {title}");
    }

    async fn request<T>(&self, ip: Ipv4Addr, req: Request<T>) -> Response {
        let head = req.method() == Method::HEAD;
        if !head && req.method() != Method::GET {
            return (
                StatusCode::METHOD_NOT_ALLOWED,
                [(header::ALLOW, "GET, HEAD")],
            )
                .into_response();
        }
        let Some(catalog) = self.catalog.load_full() else {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        };
        let base = self.interface.url(self.config.port);
        let path = req.uri().path();
        let shares = self.shares.load_full();
        if path == "/menu.ipxe" {
            Self::record(ip, "", "menu.ipxe");
            return script(menu(&catalog, &self.config, &base, shares.as_deref()), head);
        }
        let Some((id, path)) = path.strip_prefix("/boot/").and_then(|p| p.split_once('/')) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let Some((image, boot)) = catalog
            .published(&self.config)
            .find(|(image, _)| image.id == id)
        else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let Ok((file, meta)) = image.reopen(&catalog.library) else {
            return StatusCode::GONE.into_response();
        };
        if boot.kind == Kind::Windows {
            let Some(ready) = shares.as_ref().filter(|s| s.ids.contains(id)) else {
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            };
            if path == windows::SHELL || path == windows::START {
                Self::record(ip, &boot.title, path);
                return script(
                    windows::startup(path, self.interface.ip, id, &ready.password),
                    head,
                );
            }
        }
        if path == "wimboot" && matches!(boot.kind, Kind::Windows | Kind::WinPe) {
            let loader = windows::loader(boot);
            Self::record(ip, &boot.title, path);
            return Response::builder()
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .header(header::CONTENT_LENGTH, loader.len())
                .header(header::CACHE_CONTROL, "no-store")
                .body(if head {
                    Body::empty()
                } else {
                    Body::from(loader)
                })
                .unwrap();
        }
        if path == "boot.ipxe" {
            Self::record(ip, &boot.title, path);
            return script(boot.script(&format!("{base}/boot/{id}")), head);
        }
        let Some(resource) = boot.resources.get(path) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let size = resource.size;
        let Ok(range) = byte_range(req.headers(), size) else {
            return (
                StatusCode::RANGE_NOT_SATISFIABLE,
                [
                    (header::CONTENT_RANGE, format!("bytes */{size}")),
                    (header::ACCEPT_RANGES, "bytes".into()),
                ],
            )
                .into_response();
        };
        let (start, end) = range.unwrap_or((0, size - 1));
        let mut response = Response::builder()
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CACHE_CONTROL, "no-store")
            .header(header::CONTENT_LENGTH, end - start + 1);
        if range.is_some() {
            response = response
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"));
        }
        Self::record(ip, &boot.title, path);
        let body = if head {
            Body::empty()
        } else {
            stream(file, meta, resource.clone(), start, end - start + 1)
        };
        response.body(body).unwrap()
    }
}

fn script(content: String, head: bool) -> Response {
    Response::builder()
        .header(header::CONTENT_TYPE, "text/plain")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONTENT_LENGTH, content.len())
        .body(if head {
            Body::empty()
        } else {
            Body::from(content)
        })
        .unwrap()
}

fn menu(catalog: &Catalog, cfg: &Config, base: &str, shares: Option<&smb::Published>) -> String {
    let mut text =
        String::from("#!ipxe\nmenu One-KVM Network Boot\nitem leave Exit network boot\n");
    let mut count = 0;
    for (image, boot) in catalog.published(cfg) {
        if boot.kind == Kind::Windows && !shares.is_some_and(|s| s.ids.contains(&image.id)) {
            continue;
        }
        // Both the command and the display name come from the adapter. Never
        // interpolate filenames or raw distribution metadata into iPXE.
        text += &format!("item {} {} ({})\n", image.id, boot.title, &image.id[..6]);
        count += 1;
    }
    if count == 0 {
        text += "item --gap No compatible ISO published. Check One-KVM settings.\n";
    }
    text += &format!(
        "item refresh Refresh menu
choose --default leave --timeout 20000 choice || goto leave
iseq ${{choice}} leave && goto leave ||
iseq ${{choice}} refresh && goto refresh ||
chain {base}/boot/${{choice}}/boot.ipxe || goto failed
:failed
imgfree
echo Boot failed or ISO changed. Refreshing menu...
sleep 3
:refresh
chain --autofree --replace {base}/menu.ipxe || goto leave
:leave
exit 0
"
    );
    text
}

fn byte_range(headers: &HeaderMap, size: u64) -> Result<Option<(u64, u64)>, ()> {
    let mut ranges = headers.get_all(header::RANGE).iter();
    let Some(value) = ranges.next() else {
        return Ok(None);
    };
    if ranges.next().is_some() || size == 0 {
        return Err(());
    }
    let (start, end) = value
        .to_str()
        .map_err(|_| ())?
        .strip_prefix("bytes=")
        .ok_or(())?
        .split_once('-')
        .ok_or(())?;
    let parse = |s: &str| {
        if !s.bytes().all(|b| b.is_ascii_digit()) {
            return Err(());
        }
        s.parse::<u64>().map_err(|_| ())
    };
    let (start, end) = if start.is_empty() {
        (size.saturating_sub(parse(end)?), size - 1)
    } else {
        (
            parse(start)?,
            if end.is_empty() {
                size - 1
            } else {
                parse(end)?.min(size - 1)
            },
        )
    };
    if start > end {
        return Err(());
    }
    Ok(Some((start, end)))
}

fn stream(
    file: std::fs::File,
    before: std::fs::Metadata,
    resource: Resource,
    mut skip: u64,
    mut left: u64,
) -> Body {
    let mut file = tokio::fs::File::from_std(file);
    let data = async_stream::try_stream! {
        for extent in resource.extents {
            if left == 0 { break; }
            if skip >= extent.size {
                skip -= extent.size;
                continue;
            }
            let mut length = (extent.size - skip).min(left);
            file.seek(SeekFrom::Start(extent.offset + skip)).await?;
            skip = 0;
            while length > 0 {
                let mut bytes = vec![0u8; length.min(128 * 1024) as usize];
                file.read_exact(&mut bytes).await?;
                // Recheck after the read, before sending bytes to a client. Unlinking
                // may change ctime without changing the open file's contents.
                let now = file.metadata().await?;
                if !unchanged(&before, &now) {
                    eprintln!("ISO changed during transfer. Refresh and retry");
                    Err(io::Error::other("ISO changed during transfer"))?;
                }
                length -= bytes.len() as u64;
                left -= bytes.len() as u64;
                yield bytes;
            }
        }
        if left != 0 { Err(io::Error::from(io::ErrorKind::UnexpectedEof))?; }
    };
    fn body<S: futures::Stream<Item = io::Result<Vec<u8>>> + Send + 'static>(s: S) -> Body {
        Body::from_stream(s)
    }
    body(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        catalog::Library,
        iso::{Boot, Kind},
    };
    use axum::body::to_bytes;
    use libmkiso::IsoExtent;
    use std::{
        fs::{self, File},
        os::unix::fs::FileExt,
    };

    #[test]
    fn single_ranges_and_unsatisfiable_requests() {
        let mut headers = HeaderMap::new();
        assert_eq!(byte_range(&headers, 10), Ok(None));
        for (value, result) in [
            ("bytes=1-3", Some((1, 3))),
            ("bytes=6-", Some((6, 9))),
            ("bytes=-5", Some((5, 9))),
            ("bytes=-99", Some((0, 9))),
            ("bytes=0-99", Some((0, 9))),
            ("bytes=3-1", None),
            ("bytes=2-4,7-9", None),
            ("bytes=10-", None),
            ("bytes=-0", None),
            ("bytes=+1-3", None),
            ("bytes=18446744073709551616-", None),
        ] {
            headers.insert(header::RANGE, value.parse().unwrap());
            assert_eq!(
                byte_range(&headers, 10),
                result.map(Some).ok_or(()),
                "{value}"
            );
        }
        headers.insert(header::RANGE, "bytes=0-2".parse().unwrap());
        headers.append(header::RANGE, "bytes=4-6".parse().unwrap());
        assert!(byte_range(&headers, 10).is_err());
    }

    #[tokio::test]
    async fn streams_noncontiguous_sections_beyond_four_gib() {
        let file = tempfile::tempfile().unwrap();
        let offset = 1u64 << 32;
        file.write_all_at(b"abcd", offset).unwrap();
        file.write_all_at(b"efgh", 0).unwrap();
        let resource = Resource {
            size: 8,
            extents: vec![
                IsoExtent { offset, size: 4 },
                IsoExtent { offset: 0, size: 4 },
            ],
        };
        let meta = file.metadata().unwrap();
        let body = stream(file, meta, resource, 2, 5);
        assert_eq!(to_bytes(body, 10).await.unwrap(), &b"cdefg"[..]);
    }

    #[tokio::test]
    async fn rejects_in_place_edits_even_before_the_first_chunk() {
        let file = tempfile::tempfile().unwrap();
        file.write_all_at(b"abcdefgh", 0).unwrap();
        let meta = file.metadata().unwrap();
        let writer = file.try_clone().unwrap();
        let body = stream(
            file,
            meta,
            Resource {
                size: 4,
                extents: vec![IsoExtent { offset: 0, size: 4 }],
            },
            0,
            4,
        );
        writer.set_len(6).unwrap();
        assert!(to_bytes(body, 8).await.is_err());
    }

    #[tokio::test]
    async fn only_published_current_versions_are_reachable() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("中文 ${danger} && shell.iso");
        fs::write(&path, b"abcdef").unwrap();
        let library = Library::read(tmp.path()).unwrap();
        let mut catalog = Catalog::scan(library.clone(), None).unwrap();
        let image = Arc::get_mut(&mut catalog.images[0]).unwrap();
        image.boot = Ok(Boot {
            kind: Kind::Ubuntu,
            title: "Ubuntu Server 24.04 LTS [Install]".into(),
            pe: None,
            resources: [(
                "source.iso",
                Resource {
                    size: 6,
                    extents: vec![IsoExtent { offset: 0, size: 6 }],
                },
            )]
            .into(),
        });
        let id = image.id.clone();
        let mut cfg = Config {
            library: library.id.clone(),
            port: 8090,
            ..Default::default()
        };
        assert!(!image.published(&cfg, &library));
        cfg.selected.push(id.clone());
        assert!(image.published(&cfg, &library));
        cfg.library.clear();
        assert!(!image.published(&cfg, &library));
        cfg.library = library.id.clone();
        let menu = menu(&catalog, &cfg, "http://192.168.50.1:8090", None);
        assert!(menu.contains("--default leave --timeout 20000"));
        assert!(menu.contains(&id) && menu.is_ascii() && !menu.contains("danger"));
        let server = Server {
            catalog: Arc::new(ArcSwapOption::from(Some(Arc::new(catalog)))),
            shares: Arc::new(ArcSwapOption::empty()),
            config: Arc::new(cfg),
            interface: Interface {
                name: "eth0".into(),
                ip: Ipv4Addr::new(192, 168, 50, 1),
                mask: Ipv4Addr::new(255, 255, 255, 0),
                id: "eth0".into(),
            },
        };
        let ip = Ipv4Addr::new(192, 168, 50, 2);
        let url = format!("/boot/{id}/source.iso");
        for path in [
            "../source.iso",
            "%2e%2e/source.iso",
            "%2Fetc%2Fpasswd",
            "initrd",
            "kernel",
            "source.iso/",
        ] {
            let req = Request::get(format!("/boot/{id}/{path}")).body(()).unwrap();
            assert_eq!(server.request(ip, req).await.status(), 404);
        }
        for path in [
            "/health",
            "/v1/images",
            "/actions/start_serving",
            "/",
            "/boot/other/source.iso",
        ] {
            assert_eq!(
                server
                    .request(ip, Request::get(path).body(()).unwrap())
                    .await
                    .status(),
                404
            );
        }
        assert_eq!(
            server
                .request(ip, Request::post(&url).body(()).unwrap())
                .await
                .status(),
            405
        );
        let head = server
            .request(ip, Request::head(&url).body(()).unwrap())
            .await;
        assert_eq!(head.headers()[header::CONTENT_LENGTH], "6");
        assert!(to_bytes(head.into_body(), 1).await.unwrap().is_empty());
        let response = server
            .request(
                ip,
                Request::get(&url)
                    .header("Range", "bytes=7-")
                    .body(())
                    .unwrap(),
            )
            .await;
        assert_eq!(response.status(), 416);
        assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes */6");
        let response = server
            .request(
                ip,
                Request::get(&url)
                    .header("Range", "bytes=1-3")
                    .body(())
                    .unwrap(),
            )
            .await;
        assert_eq!(response.status(), 206);
        assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes 1-3/6");
        fs::remove_file(&path).unwrap();
        assert_eq!(
            to_bytes(response.into_body(), 3).await.unwrap(),
            &b"bcd"[..]
        );
        File::create(&path)
            .unwrap()
            .write_all_at(b"ghijkl", 0)
            .unwrap();
        assert_eq!(
            server
                .request(ip, Request::get(&url).body(()).unwrap())
                .await
                .status(),
            410
        );
    }
}
