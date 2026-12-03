# 0146: keitora-herdr headless test server socket dirs collide across parallel tests

Found during 0145. The fork's headless test suite fails now and then on Windows with
`bind test listener`, and passes on rerun. It hit about one in three runs of the `stream`
filter.

## Facts (fork `keitora` at `e628011`)

- `test_headless_server_with_event_hub` (`src/server/headless/tests/mod.rs`) builds every
  headless test server. About 119 tests call it, and the test harness runs them on parallel
  threads of one process.
- It names the server's socket folder
  `temp_dir()/hh-{process id}-{SystemTime nanos since the epoch}` and binds
  `<dir>/client.sock` with `crate::ipc::bind_local_listener`.
- On Windows, `bind_local_listener` turns the whole path into a namespaced pipe name
  (`GenericNamespaced`) and creates it with `reclaim_name(false)`, so the pipe is the first
  instance of that name. A second listener with the same name fails to create, and the helper
  panics on `expect("bind test listener")`. Then the helper writes the marker file at `path`.
- On Windows `SystemTime::now()` moves in 100 ns ticks. A call costs much less than that. Two
  threads, or even two calls in a row on one thread, can read the same tick, so two servers can
  get the same folder and the same pipe name. Every test server lives for its whole test, so
  the first one's pipe still exists when the second one binds.
- On Unix the clock has nanosecond steps, so a collision is far rarer, but it can still happen.

## Root cause

The name is only unique if no two servers in one process read the same clock tick. That isn't
guaranteed, and on Windows it fails often.

## Proposal

1. Move the name into its own function, `test_server_socket_dir()`, and add a process-wide
   counter to it: `hh-{pid}-{nanos}-{n}`, where `n` comes from a `static AtomicU64`
   (`fetch_add(1, Relaxed)`).
   - The pid and counter make the name unique within the process. The nanos stay in the name,
     so a leftover folder from an earlier process that had the same pid isn't reused.
2. **Test, at the helper's seam:** `test_server_socket_dirs_are_unique_under_a_burst`. Eight
   threads wait on a `Barrier`, then each takes 64 names. The test asserts all 512 are
   distinct.
   - Against today's helper this fails on Windows almost every run: one thread's 64 calls in a
     row already share ticks. It passes deterministically with the counter.
   - On Unix it is green before and after the fix; the property still holds there.
3. Nothing else changes in the server, the protocol or the build. Only the test module is
   touched.

## Out of scope (listed in the report, not fixed)

Other test helpers in the fork use the same pid + nanos pattern. These ones bind pipes or
sockets:

- `src/server/client_transport.rs` `unique_test_path`. On Windows it is `herdr-{name}-h{pid}-{nanos}.sock`.
- `src/api/server.rs` `unique_test_path`.

The rest only make folders: `app/mod.rs`, `app/api/plugins/mod.rs`, `app/api/worktrees.rs`,
`session.rs` (Unix), `worktree.rs` and `app/tab_bar_status.rs` (Unix). They have not been seen
to flake. A shared test-only helper for all of them would spread the fork's divergence from
upstream across many files, so that belongs in a separate task if wanted.

## Keitora side

- No code change. The pin is **not** bumped: the change is test-only, so the sidecar binary
  would be the same, and a bump would only force a rebuild.
- This branch carries the plan only. The fork's `keitora` branch fast-forwards to
  `keitora-146` on landing.

## Validation

All runs happen only after the quiet window closes. Each one goes through a fork worktree
script that:

- strips every `HERDR_*` variable;
- uses a scratch XDG folder and a scratch Zig cache;
- unsets `NoDefaultCurrentDirectoryInExePath`;
- uses only our own fixtures;
- never starts or contacts a live server.

Checks:

- **Red:** the new test fails against today's helper on Windows. Record the panic and also the
  OS error behind `bind test listener`, which would confirm the pipe-name collision.
- **Green:** `cargo fmt --check`, fork clippy with `-D warnings`, and the headless test module
  five times in a row with no `bind test listener`. Then the full fork suite once, `-j 4`.
- **Keitora repo:** the plan commit only. The commit hook runs its usual check.

## Commits

- **Fork:** one commit, `test(server): give each headless test server its own socket dir`,
  carrying the test and the fix together so every commit is green. Lowercase conventional, with
  no AI co-author line (fork AGENTS.md).
- **Keitora:** the plan docs, with the usual trailer.

## Refine verdict: approve with binding revisions

A read-only adversarial review confirmed the fix and corrected the explanation and the test.
These revisions are binding and replace the matching text above.

- **R1. The real bind failure.** On Windows `reclaim_name(false)` does nothing: the
  interprocess 2.4.4 listener's do-not-reclaim hook is empty. The real failure comes from
  `PipeListenerOptions::create`, which always asks for the first instance of the name
  (`FILE_FLAG_FIRST_PIPE_INSTANCE`). A second create with the same name therefore fails with
  ERROR_ACCESS_DENIED (os error 5, `PermissionDenied`), and the red run should show exactly that.
  The clock claim stands: std reads `GetSystemTimePreciseAsFileTime`, which moves in 100 ns
  ticks.
- **R2. How long a name stays taken.** On Windows the listener moves into an accept thread that
  blocks until a client connects. Dropping the server only removes the marker file. So each
  test's pipe name stays taken until the test process exits, not just until the test ends.
- **R3. A deterministic red test.** The name takes the clock value as a parameter:
  - `test_server_socket_dir_at(nanos)` builds the name.
  - `test_server_socket_dir()` reads the clock and calls it.
  - The test asserts that two calls with the same `nanos` give different folders. That fails
    against the old naming on every OS and passes with the counter.
  - The barrier burst test is dropped: it is green on Unix before the fix and its red was down
    to timing.
- **R4. Precedent.** The counter copies the `static AtomicU64` + `fetch_add(1, Relaxed)` naming
  in `src/api/server/subscription_socket_tests.rs`.

**Non-binding notes taken:**

- The `expect` gets context that says which step failed, the pipe create or the marker write,
  so a red or flaky run names the cause.
- The fork's `// Modified by Keitora` header on the test module gets a note about the
  socket-folder naming.
- Reruns of the headless module are extra evidence; the deterministic test is the proof.

**Checked, no change needed:**

- **Sibling helpers stay out of scope.** On Windows both put the caller's own literal name in
  the path, so a collision is far rarer. They are listed in the report.
- **No pin bump.** `herdr-fork-build.py` fetches the pinned commit by hash, and nothing compares
  the pin with the fork's branch tip.

## As built

- **Fork:** `keitora-146` at `badf627`, one commit with no AI co-author line.
  - The new `test_server_socket_dir()` / `test_server_socket_dir_at(nanos)` name each folder
    `hh-{pid}-{nanos}-{n}`, where `n` comes from a process-wide `AtomicU64`.
  - A failed bind now panics with the socket path and the OS error.
  - The `Modified by Keitora` header notes the change.
- **Red:** before the counter, `test_servers_started_on_one_clock_tick_get_their_own_socket_dirs`
  failed: both calls returned `...\Temp\hh-<pid>-7`. Green after.
- **Validation** (all runs isolated: `HERDR_*` stripped, scratch XDG):
  - Clippy with `--tests -D warnings` is clean.
  - The headless test module passed five runs in a row (184 tests each) with no bind failure.
  - The full fork suite passed: 3,447 tests, 14 ignored.
  - The changed file passes rustfmt. `cargo fmt --check` over the whole fork fails only in
    files this change doesn't touch: CLI usage strings from the fork's earlier binary rename were
    never reformatted. This is pre-existing and left out of scope.
- **Pin:** not bumped (test-only).
