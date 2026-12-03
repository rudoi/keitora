//! The updater's only way onto the network.
//!
//! - **https to the release hosts only** (`github.com` and the hosts its release downloads
//!   redirect to, and [`API_HOST`], where GitHub answers "latest release"). Plain http, or
//!   https to another host, is refused.
//! - **Loopback only through an explicit override** (a local mock release server for tests and
//!   the developer's own runs): with it, `localhost`/`127.0.0.1`/`[::1]` are allowed over http or
//!   https. The release hosts still need https.
//! - **Redirects are followed here, hop by hop** (at most [`MAX_REDIRECTS`]), each target checked
//!   by the same rules, relative targets resolved against the hop that sent them.
//! - **Timeouts:** 10 s to connect, then an overall limit per request (the caller's).
//!
//! Any failure to reach a server is `Offline` (the Tauri updater's word for it); a status of 400
//! or more is `Http(code)`.

use std::io::Read;
use std::time::Duration;

use url::{Host, Url};

use crate::UpdateError;

/// The hosts a release's manifest and assets are fetched from.
pub const RELEASE_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
/// GitHub's API host: the channel's "latest release" is read there (the Tauri updater's
/// source). Only a [`Transport::release`] reaches it.
pub const API_HOST: &str = "api.github.com";
/// The most redirects one request follows.
pub const MAX_REDIRECTS: usize = 5;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// What the updater may reach.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transport {
    allow_loopback: bool,
    allow_api: bool,
}

/// A successful (2xx) answer, its body unread.
pub struct Response {
    /// The URL that answered (after redirects).
    pub url: Url,
    /// `Content-Length`, when the server sent one.
    pub content_length: Option<u64>,
    pub body: Box<dyn Read + Send + Sync>,
}

impl Transport {
    /// The release channel's rules: the release hosts and [`API_HOST`].
    pub fn release() -> Transport {
        Transport {
            allow_loopback: false,
            allow_api: true,
        }
    }

    /// The rules with an override address in use: loopback hosts are reachable too.
    pub fn with_override() -> Transport {
        Transport {
            allow_loopback: true,
            allow_api: false,
        }
    }

    /// Whether `url` may be fetched.
    pub fn check(&self, url: &Url) -> Result<(), UpdateError> {
        let host = url
            .host()
            .ok_or_else(|| UpdateError::Refused(format!("{url} has no host")))?;
        let loopback = match &host {
            Host::Domain(d) => d.eq_ignore_ascii_case("localhost"),
            Host::Ipv4(ip) => ip.is_loopback(),
            Host::Ipv6(ip) => ip.is_loopback(),
        };
        if loopback {
            return if self.allow_loopback && matches!(url.scheme(), "http" | "https") {
                Ok(())
            } else {
                Err(UpdateError::Refused(format!("{url} is a local address")))
            };
        }
        if url.scheme() != "https" {
            return Err(UpdateError::Refused(format!("{url} isn't https")));
        }
        match host {
            Host::Domain(d) if RELEASE_HOSTS.iter().any(|h| d.eq_ignore_ascii_case(h)) => Ok(()),
            Host::Domain(d) if self.allow_api && d.eq_ignore_ascii_case(API_HOST) => Ok(()),
            _ => Err(UpdateError::Refused(format!("{url} isn't a release host"))),
        }
    }

    /// GET `url`, following redirects under the same rules, within `timeout` per hop.
    pub fn get(&self, url: &str, timeout: Duration) -> Result<Response, UpdateError> {
        let mut url = Url::parse(url).map_err(|e| UpdateError::Refused(format!("{url:?}: {e}")))?;
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(CONNECT_TIMEOUT)
            .user_agent(concat!("keitora-updater/", env!("CARGO_PKG_VERSION")))
            .build();
        for _ in 0..=MAX_REDIRECTS {
            self.check(&url)?;
            let resp = match agent.request_url("GET", &url).timeout(timeout).call() {
                Ok(resp) => resp,
                Err(ureq::Error::Status(code, _)) => return Err(UpdateError::Http(code)),
                Err(ureq::Error::Transport(_)) => return Err(UpdateError::Offline),
            };
            let status = resp.status();
            if (300..400).contains(&status) {
                let to = resp.header("location").ok_or_else(|| {
                    UpdateError::Unreadable(format!("a {status} redirect with no target"))
                })?;
                url = url
                    .join(to)
                    .map_err(|e| UpdateError::Unreadable(format!("redirect {to:?}: {e}")))?;
                continue;
            }
            if !(200..300).contains(&status) {
                return Err(UpdateError::Http(status));
            }
            let content_length = resp
                .header("content-length")
                .and_then(|v| v.trim().parse().ok());
            return Ok(Response {
                url,
                content_length,
                body: resp.into_reader(),
            });
        }
        Err(UpdateError::Unreadable(format!(
            "more than {MAX_REDIRECTS} redirects"
        )))
    }
}

/// Read all of `body`, refusing more than `cap` bytes.
pub fn read_capped(body: impl Read, cap: u64) -> Result<Vec<u8>, UpdateError> {
    let mut out = Vec::new();
    body.take(cap + 1)
        .read_to_end(&mut out)
        .map_err(|_| UpdateError::Offline)?;
    if out.len() as u64 > cap {
        return Err(UpdateError::Unreadable(format!("larger than {cap} bytes")));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{MockReleaseServer, Route};

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn release_hosts_need_https() {
        let t = Transport::release();
        for ok in [
            "https://github.com/rudoi/keitora/releases/latest",
            "https://github.com/rudoi/keitora/releases/download/v0.6.0/Keitora_0.6.0_x64-setup.exe",
            "https://objects.githubusercontent.com/x",
            "https://release-assets.githubusercontent.com/x",
        ] {
            t.check(&url(ok)).unwrap();
        }
        for bad in [
            "http://github.com/x",
            "https://example.com/x",
            "https://github.com.example.com/x",
            "ftp://github.com/x",
            "file:///C:/x",
        ] {
            assert!(
                matches!(t.check(&url(bad)), Err(UpdateError::Refused(_))),
                "{bad}"
            );
        }
    }

    #[test]
    fn only_the_release_rules_reach_the_api_host() {
        let latest = url("https://api.github.com/repos/o/r/releases/latest");
        assert!(Transport::with_override().check(&latest).is_err());
        Transport::release().check(&latest).unwrap();
        // Still https only, and no other host comes with it.
        assert!(Transport::release()
            .check(&url("http://api.github.com/repos/o/r/releases/latest"))
            .is_err());
        assert!(Transport::release()
            .check(&url("https://api.example.com/x"))
            .is_err());
        assert!(Transport::release()
            .check(&url("http://127.0.0.1:9/x"))
            .is_err());
        Transport::release()
            .check(&url(
                "https://github.com/o/r/releases/download/v1.0.0/a.exe",
            ))
            .unwrap();
    }

    #[test]
    fn loopback_needs_the_override() {
        for local in [
            "http://127.0.0.1:9/releases/latest",
            "http://localhost:9/x",
            "https://[::1]:9/x",
        ] {
            assert!(Transport::release().check(&url(local)).is_err(), "{local}");
            Transport::with_override().check(&url(local)).unwrap();
        }
        // The override doesn't open other hosts or plain http to the release hosts.
        let o = Transport::with_override();
        assert!(o.check(&url("http://github.com/x")).is_err());
        assert!(o.check(&url("http://10.0.0.1/x")).is_err());
    }

    #[test]
    fn a_body_is_read_through_redirects() {
        let server = MockReleaseServer::start();
        server.route("/a", Route::redirect("/b"));
        server.route("/b", Route::redirect(&server.url("/c")));
        server.route("/c", Route::ok(b"hello".to_vec()));
        let r = Transport::with_override()
            .get(&server.url("/a"), Duration::from_secs(5))
            .unwrap();
        assert_eq!(r.url.path(), "/c");
        assert_eq!(r.content_length, Some(5));
        assert_eq!(read_capped(r.body, 5).unwrap(), b"hello");
        assert_eq!(server.hits(), ["/a", "/b", "/c"]);
    }

    #[test]
    fn a_redirect_off_the_rules_is_refused_before_it_is_fetched() {
        let server = MockReleaseServer::start();
        server.route("/a", Route::redirect("https://example.com/evil.exe"));
        let e = Transport::with_override()
            .get(&server.url("/a"), Duration::from_secs(5))
            .err()
            .unwrap();
        assert!(matches!(e, UpdateError::Refused(_)), "{e:?}");
    }

    #[test]
    fn redirect_loops_stop() {
        let server = MockReleaseServer::start();
        server.route("/a", Route::redirect("/a"));
        let e = Transport::with_override()
            .get(&server.url("/a"), Duration::from_secs(5))
            .err()
            .unwrap();
        assert!(matches!(e, UpdateError::Unreadable(_)), "{e:?}");
        assert_eq!(server.hits().len(), MAX_REDIRECTS + 1);
    }

    #[test]
    fn statuses_and_unreachable_servers_map_to_the_banner_s_words() {
        let server = MockReleaseServer::start();
        server.route("/gone", Route::status(404));
        let t = Transport::with_override();
        let e = t.get(&server.url("/gone"), Duration::from_secs(5)).err();
        assert_eq!(e, Some(UpdateError::Http(404)));
        assert_eq!(e.unwrap().to_string(), "HTTP 404");
        // Nothing listens on a port that was just freed.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let e = t.get(
            &format!("http://127.0.0.1:{port}/x"),
            Duration::from_secs(5),
        );
        assert_eq!(e.err(), Some(UpdateError::Offline));
    }

    #[test]
    fn capped_reads_refuse_more() {
        assert_eq!(read_capped(&b"12345"[..], 5).unwrap(), b"12345");
        assert!(matches!(
            read_capped(&b"123456"[..], 5),
            Err(UpdateError::Unreadable(_))
        ));
    }
}
