//! A plain shell on a REAL server over a Test home, on a Mac: started through the backend's
//! sessions, typed into, and gone with its server.
//!
//! Runs only with `KEITORA_TEST_HERDR_BIN` naming a built `keitora-herdr`, and skips with a
//! note otherwise. Everything it touches is in a temp Test home, and its server ends with it.
#![cfg(target_os = "macos")]

mod common;

use common::{herdr_bin, start, until};
use keitora_surfaces::World;
use keitora_test_home::TestHome;

#[test]
fn a_shell_pane_runs_on_the_test_homes_real_server() {
    let Some(bin) = herdr_bin() else { return };
    let th = TestHome::temp(&World::standard());
    let (server, mut guard, _live) = start(bin, &th);
    let home = keitora_live::Home::new(&th.run_settings().unwrap()).unwrap();
    let lanes = home.server_lanes().unwrap();
    let env: Vec<(String, std::ffi::OsString)> = lanes
        .pane_vars
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect();
    let pane = server
        .create(&lanes.lanes[0].dir, &env, None)
        .expect("a pane");
    server
        .send_text(&pane.pane_id, "echo si$((40+2))gn")
        .unwrap();
    server.send_keys(&pane.pane_id, "Enter").unwrap();
    assert!(until(|| server
        .read(&pane.pane_id, 20)
        .is_ok_and(|t| t.contains("si42gn"))));
    server.stop().expect("the server stops");
    guard.1 = true;
}
