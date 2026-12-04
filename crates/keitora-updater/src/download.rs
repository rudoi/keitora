//! Fetching the update.
//!
//! The update is written to `<updates>/<name>.part`, named by the channel from the parsed
//! version and platform (never from the URL), and verified while it streams: only a download
//! whose signature verifies and names the announced file and version is renamed to
//! `<updates>/<name>`. Anything else (a failure, a cancel, a bad signature) deletes the `.part`.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::manifest::Candidate;
use crate::transport::Transport;
use crate::verify::{verify_with, Expected, UpdateKey};
use crate::UpdateError;

/// The largest update downloaded.
pub const DOWNLOAD_CAP: u64 = 1 << 30;
/// The overall limit on a download (the Tauri updater's).
pub const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// Download `candidate` into `dir`, verifying it against `key` as it streams. `progress` gets
/// (bytes so far, total when known) after every chunk; setting `cancel` stops the download at
/// the next chunk. Returns the verified file's path.
pub fn download(
    transport: &Transport,
    key: &UpdateKey,
    candidate: &Candidate,
    dir: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<PathBuf, UpdateError> {
    let name = candidate.name.clone();
    let target = dir.join(&name);
    let part = dir.join(format!("{name}.part"));
    let expected = Expected {
        file: name,
        version: candidate.version.to_string(),
    };
    fs::create_dir_all(dir).map_err(io)?;
    let result = verify_with(key, &candidate.signature, &expected, |sink| {
        let resp = transport.get(&candidate.url, DOWNLOAD_TIMEOUT)?;
        let total = resp.content_length;
        if total.is_some_and(|n| n > DOWNLOAD_CAP) {
            return Err(UpdateError::Unreadable(format!(
                "larger than {DOWNLOAD_CAP} bytes"
            )));
        }
        let mut file = File::create(&part).map_err(io)?;
        let mut body = resp.body;
        let mut buf = vec![0u8; 64 * 1024];
        let mut got: u64 = 0;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(UpdateError::Cancelled);
            }
            let n = body.read(&mut buf).map_err(|_| UpdateError::Offline)?;
            if n == 0 {
                break;
            }
            got += n as u64;
            if got > total.unwrap_or(DOWNLOAD_CAP).min(DOWNLOAD_CAP) {
                return Err(UpdateError::Unreadable("larger than announced".into()));
            }
            file.write_all(&buf[..n]).map_err(io)?;
            sink(&buf[..n]);
            progress(got, total);
        }
        if total.is_some_and(|n| got < n) {
            return Err(UpdateError::Unreadable("the download ended early".into()));
        }
        file.sync_all().map_err(io)
    });
    match result.and_then(|()| fs::rename(&part, &target).map_err(io)) {
        Ok(()) => Ok(target),
        Err(e) => {
            let _ = fs::remove_file(&part);
            Err(e)
        }
    }
}

fn io(e: std::io::Error) -> UpdateError {
    UpdateError::Io(e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Platform;
    use crate::testing::{MockReleaseServer, Route, TestKey};
    use semver::Version;

    const NAME: &str = "Keitora_0.2.0_x64-setup.exe";

    fn candidate(server: &MockReleaseServer, signature: String) -> Candidate {
        Candidate {
            version: Version::new(0, 2, 0),
            notes: String::new(),
            pub_date: None,
            platform: Platform::WindowsX64,
            url: server.url("/download/setup.exe"),
            signature,
            name: NAME.to_string(),
            release_url: crate::latest::RELEASES_PAGE.to_string(),
        }
    }

    fn payload() -> Vec<u8> {
        (0..300 * 1024).map(|i| (i % 251) as u8).collect()
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(dir)
            .map(|d| {
                d.map(|e| e.unwrap().file_name().into_string().unwrap())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }

    #[test]
    fn a_verified_download_lands_under_its_own_name_with_progress() {
        let (server, key, tmp) = (
            MockReleaseServer::start(),
            TestKey::generate(),
            tempfile::tempdir().unwrap(),
        );
        let data = payload();
        server.route("/download/setup.exe", Route::ok(data.clone()));
        let c = candidate(&server, key.sign(&data, NAME, "0.2.0"));
        let mut seen = Vec::new();
        let dir = tmp.path().join("updates");
        let path = download(
            &Transport::with_override(),
            &key.update_key(),
            &c,
            &dir,
            &AtomicBool::new(false),
            &mut |got, total| seen.push((got, total)),
        )
        .unwrap();
        assert_eq!(path, dir.join(NAME));
        assert_eq!(fs::read(&path).unwrap(), data);
        assert_eq!(files(&dir), [NAME]);
        let len = data.len() as u64;
        assert_eq!(seen.last(), Some(&(len, Some(len))));
        assert!(seen.windows(2).all(|w| w[0].0 < w[1].0), "{seen:?}");
    }

    #[test]
    fn a_bad_signature_leaves_nothing() {
        let (server, key, tmp) = (
            MockReleaseServer::start(),
            TestKey::generate(),
            tempfile::tempdir().unwrap(),
        );
        let data = payload();
        server.route("/download/setup.exe", Route::ok(data.clone()));
        // Signed for another file name.
        let c = candidate(
            &server,
            key.sign(&data, "Other_0.2.0_x64-setup.exe", "0.2.0"),
        );
        let e = download(
            &Transport::with_override(),
            &key.update_key(),
            &c,
            tmp.path(),
            &AtomicBool::new(false),
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(matches!(e, UpdateError::Signature(_)), "{e:?}");
        assert!(files(tmp.path()).is_empty());
    }

    #[test]
    fn a_malformed_signature_is_refused_before_downloading() {
        let (server, key, tmp) = (
            MockReleaseServer::start(),
            TestKey::generate(),
            tempfile::tempdir().unwrap(),
        );
        server.route("/download/setup.exe", Route::ok(payload()));
        let c = candidate(&server, "bm90IGEgc2ln".into());
        let e = download(
            &Transport::with_override(),
            &key.update_key(),
            &c,
            tmp.path(),
            &AtomicBool::new(false),
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(matches!(e, UpdateError::Signature(_)), "{e:?}");
        assert!(server.hits().is_empty());
    }

    #[test]
    fn cancelling_stops_and_deletes_the_part() {
        let (server, key, tmp) = (
            MockReleaseServer::start(),
            TestKey::generate(),
            tempfile::tempdir().unwrap(),
        );
        let data = payload();
        server.route("/download/setup.exe", Route::ok(data.clone()));
        let c = candidate(&server, key.sign(&data, NAME, "0.2.0"));
        let cancel = AtomicBool::new(false);
        let mut chunks = 0;
        let e = download(
            &Transport::with_override(),
            &key.update_key(),
            &c,
            tmp.path(),
            &cancel,
            &mut |_, _| {
                chunks += 1;
                cancel.store(true, Ordering::Relaxed);
            },
        )
        .unwrap_err();
        assert_eq!(e, UpdateError::Cancelled);
        assert_eq!(chunks, 1);
        assert!(files(tmp.path()).is_empty());
    }

    #[test]
    fn short_and_oversized_bodies_are_refused() {
        let (server, key, tmp) = (
            MockReleaseServer::start(),
            TestKey::generate(),
            tempfile::tempdir().unwrap(),
        );
        let data = payload();
        // Announces more than it sends.
        server.route(
            "/download/setup.exe",
            Route::ok(data.clone()).with_length(data.len() as u64 + 10),
        );
        let c = candidate(&server, key.sign(&data, NAME, "0.2.0"));
        let run = |c: &Candidate| {
            download(
                &Transport::with_override(),
                &key.update_key(),
                c,
                tmp.path(),
                &AtomicBool::new(false),
                &mut |_, _| {},
            )
        };
        assert!(run(&c).is_err());
        assert!(files(tmp.path()).is_empty());
        // Announces more than the cap.
        server.route(
            "/download/setup.exe",
            Route::ok(data).with_length(DOWNLOAD_CAP + 1),
        );
        assert!(matches!(run(&c), Err(UpdateError::Unreadable(_))));
        assert!(files(tmp.path()).is_empty());
    }
}
