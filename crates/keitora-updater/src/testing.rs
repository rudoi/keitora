//! Throwaway signing keys for tests: generated in memory, never written anywhere, and in the
//! Tauri updater's forms (base64 of the minisign texts), so tests sign updates exactly as a
//! release would; and a local mock release server to fetch them from.

use std::collections::HashMap;
use std::io::{Cursor, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use base64::Engine;

use crate::install::{InstallCommand, InstallerRunner, Pending};
use crate::manifest::Platform;
use crate::release::{Config, Installer, ReleaseUpdater};
use crate::transport::Transport;
use crate::verify::UpdateKey;
use crate::UpdateError;

pub struct TestKey(minisign::KeyPair);

impl TestKey {
    pub fn generate() -> TestKey {
        TestKey(minisign::KeyPair::generate_unencrypted_keypair().expect("a test key"))
    }

    /// The public key as a Tauri config holds it.
    pub fn public_base64(&self) -> String {
        let text = self.0.pk.to_box().expect("a public key box").to_string();
        base64::engine::general_purpose::STANDARD.encode(text)
    }

    pub fn update_key(&self) -> UpdateKey {
        UpdateKey::from_tauri_base64(&self.public_base64()).expect("the test key decodes")
    }

    /// A manifest `signature` for `data`, published as `file` at `version`.
    pub fn sign(&self, data: &[u8], file: &str, version: &str) -> String {
        self.sign_comment(
            data,
            &crate::verify::trusted_comment(file, version, 1_700_000_000),
        )
    }

    /// A manifest `signature` for `data` with this trusted comment.
    pub fn sign_comment(&self, data: &[u8], trusted: &str) -> String {
        let sig = minisign::sign(
            Some(&self.0.pk),
            &self.0.sk,
            Cursor::new(data),
            Some(trusted),
            Some("signature from a test key"),
        )
        .expect("signing");
        base64::engine::general_purpose::STANDARD.encode(sig.to_string())
    }
}

/// A canned answer from [`MockReleaseServer`].
#[derive(Clone, Debug)]
pub struct Route {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    content_length: Option<u64>,
}

impl Route {
    pub fn ok(body: Vec<u8>) -> Route {
        Route {
            status: 200,
            headers: Vec::new(),
            content_length: Some(body.len() as u64),
            body,
        }
    }

    pub fn status(code: u16) -> Route {
        Route {
            status: code,
            ..Route::ok(Vec::new())
        }
    }

    /// A 302 to `to` (absolute or relative).
    pub fn redirect(to: &str) -> Route {
        Route {
            headers: vec![("Location".into(), to.into())],
            ..Route::status(302)
        }
    }

    /// Announce `n` bytes whatever the body holds.
    pub fn with_length(self, n: u64) -> Route {
        Route {
            content_length: Some(n),
            ..self
        }
    }
}

/// A local release server on `127.0.0.1` for the updater's end-to-end tests: canned routes,
/// one connection per request, and a log of the paths asked for. Stops when dropped.
pub struct MockReleaseServer {
    addr: SocketAddr,
    routes: Arc<Mutex<HashMap<String, Route>>>,
    hits: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
}

impl MockReleaseServer {
    pub fn start() -> MockReleaseServer {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        let addr = listener.local_addr().expect("its address");
        let routes: Arc<Mutex<HashMap<String, Route>>> = Arc::default();
        let hits: Arc<Mutex<Vec<String>>> = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (r, h, s) = (routes.clone(), hits.clone(), stop.clone());
        thread::spawn(move || {
            for conn in listener.incoming() {
                if s.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(conn) = conn else { continue };
                let (r, h) = (r.clone(), h.clone());
                thread::spawn(move || serve(conn, &r, &h));
            }
        });
        MockReleaseServer {
            addr,
            routes,
            hits,
            stop,
        }
    }

    /// `http://127.0.0.1:<port><path>`.
    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    pub fn route(&self, path: &str, route: Route) {
        self.routes.lock().unwrap().insert(path.into(), route);
    }

    /// The paths asked for, in order.
    pub fn hits(&self) -> Vec<String> {
        self.hits.lock().unwrap().clone()
    }

    /// Publish a signed release `v<version>` for Windows, as GitHub answers it:
    /// [`LATEST_PATH`] naming `Keitora_<v>_x64-setup.exe` and its `.sig`, both served here (the
    /// installer holding `data`). Returns the latest release's URL.
    pub fn publish(&self, key: &TestKey, version: &str, data: &[u8]) -> String {
        let v = crate::manifest::parse_version(version).expect("a version");
        let file = Platform::WindowsX64.asset_name(&v);
        let path = format!("/download/v{v}/{file}");
        let release = serde_json::json!({
            "tag_name": format!("v{v}"),
            "body": format!("Keitora {v}."),
            "published_at": "2026-12-01T10:00:00Z",
            "html_url": format!("https://github.com/rudoi/keitora/releases/tag/v{v}"),
            "assets": [
                { "name": file, "browser_download_url": self.url(&path) },
                { "name": format!("{file}.sig"),
                  "browser_download_url": self.url(&format!("{path}.sig")) },
            ],
        });
        self.route(&path, Route::ok(data.to_vec()));
        self.route(
            &format!("{path}.sig"),
            Route::ok(key.sign(data, &file, &v.to_string()).into_bytes()),
        );
        self.route(
            LATEST_PATH,
            Route::ok(serde_json::to_vec(&release).expect("json")),
        );
        self.url(LATEST_PATH)
    }
}

/// Where the mock server answers "latest release".
pub const LATEST_PATH: &str = "/releases/latest";

impl Drop for MockReleaseServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the accept loop so it sees the stop.
        let _ = TcpStream::connect(self.addr);
    }
}

fn serve(mut conn: TcpStream, routes: &Mutex<HashMap<String, Route>>, hits: &Mutex<Vec<String>>) {
    let _ = conn.set_read_timeout(Some(Duration::from_secs(5)));
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") && head.len() < 16 * 1024 {
        match conn.read(&mut byte) {
            Ok(1) => head.push(byte[0]),
            _ => return,
        }
    }
    let head = String::from_utf8_lossy(&head);
    let Some(path) = head.split_whitespace().nth(1) else {
        return;
    };
    hits.lock().unwrap().push(path.to_string());
    let route = routes
        .lock()
        .unwrap()
        .get(path)
        .cloned()
        .unwrap_or_else(|| Route::status(404));
    let mut out = format!("HTTP/1.1 {} X\r\nConnection: close\r\n", route.status);
    for (k, v) in &route.headers {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(n) = route.content_length {
        out.push_str(&format!("Content-Length: {n}\r\n"));
    }
    out.push_str("\r\n");
    let _ = conn.write_all(out.as_bytes());
    let _ = conn.write_all(&route.body);
    let _ = conn.flush();
}

/// Records the commands it is asked to run and runs none (or fails each, when made `failing`).
#[derive(Default)]
pub struct RecordingRunner {
    runs: Mutex<Vec<InstallCommand>>,
    fail: bool,
}

impl RecordingRunner {
    pub fn failing() -> RecordingRunner {
        RecordingRunner {
            fail: true,
            ..RecordingRunner::default()
        }
    }

    pub fn runs(&self) -> Vec<InstallCommand> {
        self.runs.lock().unwrap().clone()
    }
}

impl InstallerRunner for RecordingRunner {
    fn run(&self, command: &InstallCommand) -> Result<(), UpdateError> {
        self.runs.lock().unwrap().push(command.clone());
        if self.fail {
            Err(UpdateError::Io("the test runner fails".into()))
        } else {
            Ok(())
        }
    }
}

/// A [`ReleaseUpdater`] over a fresh [`MockReleaseServer`], signed by a fresh [`TestKey`],
/// downloading into a temp folder, at version 0.1.0 with the server reached as an override.
pub struct ReleaseRig {
    pub server: MockReleaseServer,
    pub key: TestKey,
    pub updater: ReleaseUpdater,
    /// Where an apply stages its command.
    pub pending: Pending,
    /// Holds `updates/`, the download folder.
    pub dir: tempfile::TempDir,
}

impl ReleaseRig {
    pub fn new(installer: Arc<dyn Installer>, platform: Option<Platform>) -> ReleaseRig {
        let (server, key) = (MockReleaseServer::start(), TestKey::generate());
        let dir = tempfile::tempdir().expect("a temp folder");
        let pending = Pending::default();
        let updater = ReleaseUpdater::new(Config {
            latest_url: server.url(LATEST_PATH),
            transport: Transport::with_override(),
            current_version: semver::Version::new(0, 1, 0),
            platform,
            key: key.update_key(),
            updates_dir: dir.path().join("updates"),
            installer,
            pending: pending.clone(),
        });
        ReleaseRig {
            server,
            key,
            updater,
            pending,
            dir,
        }
    }
}
