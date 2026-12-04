//! The dependency service's network over the app's own blocking HTTP client: the release
//! manifest and the herdr asset an install downloads. Both the requested URL and the final
//! one after redirects must pass the allowlist; there is no plain-HTTP fallback.

use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use keitora_core::deps::manifest::{
    check_url, classify_request_error, host_allowed, Net, NetError, DOWNLOAD_TIMEOUT, TEXT_TIMEOUT,
};

/// The real [`Net`]. Call only from a blocking thread.
pub(crate) struct HttpNet {
    allowed: Box<dyn Fn(&str) -> bool + Send + Sync>,
    agent: ureq::Agent,
}

impl HttpNet {
    /// Restricted to [`host_allowed`].
    pub(crate) fn new() -> HttpNet {
        HttpNet::with_policy(host_allowed)
    }

    /// With a custom URL policy (the loopback test).
    pub(crate) fn with_policy(allowed: impl Fn(&str) -> bool + Send + Sync + 'static) -> HttpNet {
        HttpNet {
            allowed: Box::new(allowed),
            agent: ureq::AgentBuilder::new()
                .user_agent(concat!("keitora-app/", env!("CARGO_PKG_VERSION")))
                .build(),
        }
    }

    fn get(&self, url: &str, timeout: Duration) -> Result<ureq::Response, NetError> {
        check_url(url, &*self.allowed)?;
        let resp = self
            .agent
            .get(url)
            .timeout(timeout)
            .call()
            .map_err(|e| request_error(&e))?;
        check_url(resp.get_url(), &*self.allowed)?;
        Ok(resp)
    }
}

/// A ureq failure as a [`NetError`]: a status is `Http`, a timeout `Timeout`, TLS or proxy
/// trouble `Tls`, a failed lookup or connect `Offline`.
fn request_error(e: &ureq::Error) -> NetError {
    match e {
        ureq::Error::Status(code, _) => NetError::Http(*code),
        ureq::Error::Transport(t) => {
            let chain = t.to_string();
            let is_timeout = chain.to_ascii_lowercase().contains("timed out");
            let is_connect = matches!(
                t.kind(),
                ureq::ErrorKind::Dns | ureq::ErrorKind::ConnectionFailed
            );
            classify_request_error(is_timeout, is_connect, None, &chain)
        }
    }
}

impl Net for HttpNet {
    fn get_text(&self, url: &str) -> Result<String, NetError> {
        self.get(url, TEXT_TIMEOUT)?
            .into_string()
            .map_err(|e| NetError::Other(e.to_string()))
    }

    fn download(
        &self,
        url: &str,
        dest: &Path,
        on_bytes: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<(), NetError> {
        let resp = self.get(url, DOWNLOAD_TIMEOUT)?;
        let total = resp
            .header("content-length")
            .and_then(|l| l.trim().parse::<u64>().ok());
        let mut body = resp.into_reader();
        let mut file = std::fs::File::create(dest).map_err(|e| NetError::Io(e.to_string()))?;
        let mut buf = vec![0u8; 64 * 1024];
        let mut done = 0u64;
        on_bytes(0, total);
        loop {
            let n = match body.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {
                    return Err(NetError::Timeout)
                }
                Err(e) => return Err(NetError::Other(e.to_string())),
            };
            file.write_all(&buf[..n])
                .map_err(|e| NetError::Io(e.to_string()))?;
            done += n as u64;
            on_bytes(done, total);
        }
        file.flush().map_err(|e| NetError::Io(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    /// Serves `bodies` in order, one connection each, on a loopback port.
    fn serve(bodies: Vec<(u16, Vec<u8>)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for ((status, body), stream) in bodies.into_iter().zip(listener.incoming()) {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                    line.clear();
                }
                let head = format!(
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(&body).unwrap();
            }
        });
        base
    }

    #[test]
    fn a_url_off_the_allowlist_is_refused_before_any_request() {
        let net = HttpNet::new();
        assert!(matches!(
            net.get_text("https://example.com/latest.json"),
            Err(NetError::HostNotAllowed(_))
        ));
        assert!(matches!(
            net.get_text("http://github.com/latest.json"),
            Err(NetError::HostNotAllowed(_))
        ));
    }

    #[test]
    fn text_and_a_download_come_back_over_loopback_http() {
        let base = serve(vec![
            (200, b"{\"version\":\"1\"}".to_vec()),
            (200, b"MZ fake herdr".to_vec()),
            (404, Vec::new()),
        ]);
        let prefix = format!("{base}/");
        let net = HttpNet::with_policy(move |u| u.starts_with(&prefix));
        assert_eq!(
            net.get_text(&format!("{base}/latest.json")).unwrap(),
            "{\"version\":\"1\"}"
        );

        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("herdr.zip");
        let mut seen = Vec::new();
        net.download(&format!("{base}/herdr.zip"), &dest, &mut |d, t| {
            seen.push((d, t))
        })
        .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"MZ fake herdr");
        assert_eq!(seen.first(), Some(&(0, Some(13))));
        assert_eq!(seen.last(), Some(&(13, Some(13))));

        assert_eq!(
            net.get_text(&format!("{base}/gone.json")),
            Err(NetError::Http(404))
        );
    }
}
