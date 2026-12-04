//! `keitora-fake-herdr`: the fake terminal server the Mac server tests start in place of the
//! bundled one. A dev tool, never bundled. It uses only the socket `HERDR_SOCKET_PATH` names
//! (and the client socket beside it), runs no shell, and takes:
//!
//! - `server`: serves both sockets until it is told to stop (or a few minutes passed);
//! - `status server --json`, `server stop`, `pane list`, `workspace create …`: calls.
//!
//! The words in the file `<its own path>.switches` change what it does: `slow` (a second
//! before it listens), `one-socket` (only the API one), `ignore-stop`, `hang-stop` (a stop
//! gets no answer either), `wrong-status` (another socket's name), `busy` (it listens with a
//! full queue and answers nothing).
#![allow(clippy::disallowed_methods)] // this crate is its own process: it reads its environment

use std::process::ExitCode;

#[cfg(not(unix))]
fn main() -> ExitCode {
    eprintln!("the fake terminal server serves Unix sockets only");
    ExitCode::from(2)
}

#[cfg(unix)]
fn main() -> ExitCode {
    unix::main()
}

#[cfg(unix)]
mod unix {
    use std::io::{self, BufRead, BufReader, Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::process::ExitCode;
    use std::time::Duration;

    use serde_json::{json, Value};

    /// How long a server serves when nothing stops it.
    const LIFE: Duration = Duration::from_secs(240);

    pub fn main() -> ExitCode {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let words: Vec<&str> = args.iter().map(String::as_str).collect();
        let Some(api) = std::env::var_os("HERDR_SOCKET_PATH").map(PathBuf::from) else {
            eprintln!("HERDR_SOCKET_PATH is not set");
            return ExitCode::from(2);
        };
        let done = match words[..] {
            ["server"] => serve(&api),
            ["server", "stop"] => call(&api, "stop"),
            ["status", "server", "--json"] => call(&api, "status"),
            ["pane", "list"] => call(&api, "list"),
            ["workspace", "create", ..] => call(&api, "create"),
            _ => Err(io::Error::other(format!("unknown call {words:?}"))),
        };
        match done {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        }
    }

    fn has(switch: &str) -> bool {
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let mut file = exe.into_os_string();
        file.push(".switches");
        std::fs::read_to_string(file).is_ok_and(|t| t.split_whitespace().any(|w| w == switch))
    }

    /// One call: the server's answer, printed.
    fn call(api: &Path, what: &str) -> io::Result<()> {
        let mut s = UnixStream::connect(api)?;
        writeln!(s, "{what}")?;
        let mut answer = String::new();
        s.read_to_string(&mut answer)?;
        if answer.is_empty() {
            return Err(io::Error::other("no answer"));
        }
        println!("{answer}");
        Ok(())
    }

    /// Listen on `path`, first removing a file nothing listens on, as the real server does.
    fn bind(path: &Path) -> io::Result<UnixListener> {
        match UnixStream::connect(path) {
            Ok(_) => return Err(io::ErrorKind::AddrInUse.into()),
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => std::fs::remove_file(path)?,
            Err(_) => {}
        }
        UnixListener::bind(path)
    }

    fn serve(api: &Path) -> io::Result<()> {
        if has("slow") {
            std::thread::sleep(Duration::from_secs(1));
        }
        let client = api.with_file_name(format!(
            "{}-client.sock",
            api.file_stem().unwrap_or_default().to_string_lossy()
        ));
        let listener = bind(api)?;
        std::thread::spawn(|| {
            std::thread::sleep(LIFE);
            std::process::exit(0);
        });
        if !has("one-socket") {
            let second = bind(&client)?;
            // Connections are taken and dropped.
            std::thread::spawn(move || second.incoming().for_each(drop));
        }
        if has("busy") {
            // Never taken, so the queue stays full.
            let mut queue = Vec::new();
            while let Ok(s) = UnixStream::connect(api) {
                queue.push(s);
            }
            loop {
                std::thread::sleep(LIFE);
            }
        }
        for s in listener.incoming().flatten() {
            let (api, client) = (api.to_path_buf(), client.clone());
            std::thread::spawn(move || answer(s, &api, &client));
        }
        Ok(())
    }

    fn answer(s: UnixStream, api: &Path, client: &Path) {
        let mut line = String::new();
        let mut reader = BufReader::new(s);
        if reader.read_line(&mut line).is_err() {
            return;
        }
        let mut s = reader.into_inner();
        let mut say = |v: Value| {
            let _ = s.write_all(v.to_string().as_bytes());
        };
        match line.trim() {
            "status" => {
                // SAFETY: two calls that take no pointer and can't fail.
                let detached = unsafe { libc::getsid(0) == libc::getpid() };
                let socket = match has("wrong-status") {
                    true => "/elsewhere.sock".into(),
                    false => api.to_string_lossy(),
                };
                say(json!({
                    "running": true, "version": "0.9.5", "protocol": 22, "socket": socket,
                    "capabilities": {"detached_server_daemon": detached}
                }));
            }
            "list" => say(json!({"result": {"panes": []}})),
            "create" => say(json!({"result": {"root_pane": {
                "workspace_id": "w1", "pane_id": "p1", "terminal_id": "t1"
            }}})),
            "stop" if has("hang-stop") => std::thread::sleep(LIFE),
            "stop" if has("ignore-stop") => say(json!({"result": {}})),
            "stop" => {
                say(json!({"result": {}}));
                let _ = std::fs::remove_file(api);
                let _ = std::fs::remove_file(client);
                std::process::exit(0);
            }
            _ => {}
        }
    }
}
