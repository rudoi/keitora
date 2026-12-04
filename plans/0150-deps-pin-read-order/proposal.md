# 0150 — Machine reads land in the order they started

Branch `llm/andrew/keitora/0150-deps-pin-read-order`, off gpui-poc `71651061`. Task #150.
It plans on top of #147, which splits `refresh_machine` into a read and a store, and stores
`finish`'s machine in the same locked section as the terminal run. Implementing starts only
after #147 lands; this plan names #147's shape where it depends on it.

## The race

`Inner::refresh_machine` (`crates/keitora-core/src/deps/service.rs`) reads the machine
without the state lock:
1. the pin (`HerdrConfig::pinned`);
2. the herdr in use (`current_exe`);
3. its `--version`, which spawns a process, so the read takes time;
4. the route and the overwrite target (file checks).

Then it takes the lock and **overwrites `State::machine` unconditionally**.

Callers that read the machine:
- **Inside a run:** `run` (upgrade.rs), before choosing a tier, and `finish`, after the run
  pins.
- **Unguarded during a run:**
  - `DepsService::refresh` (a host's startup)
  - `recheck` (the UI's "Check again")
  - `doctor`
- **Guarded during a run:** `set_herdr_bin` and `restart_to_finish` both refuse while a run
  is going. The deferred `retry_restart` reads after it restarts.

So with two reads in flight, the one that *finishes* last wins, not the one that *started*
last. For example:
- `recheck` reads pin `a` and blocks in `--version`.
- The run pins `b`, and `finish` stores `{pinned: b}`.
- `recheck` then stores `{pinned: a}`.

The snapshot now says the old pin. Its effective floor and route are computed from a binary
that is no longer the one in use. The view stays wrong until the next read. The hosts don't
re-read on their own, so nothing fixes it until the user acts.

## Goal

The machine stored is always the one whose read **started** last. A read that started before
another read was stored is dropped. Nothing is refused, and no caller waits for another.

## Design

1. **A read ticket.** `State` gains two fields:
   - `machine_issued: u64`, the last ticket handed out;
   - `machine_stored: u64`, the ticket of the machine in `State::machine`.
2. **Taking a ticket.** `read_machine()` (from #147) takes a ticket under the lock
   (`machine_issued += 1`) *before* its first read (the pin). It returns a
   `MachineRead { ticket, machine }`.
3. **Storing.** `store_machine(&mut State, MachineRead) -> bool` stores only if
   `ticket > machine_stored`, then sets `machine_stored = ticket`. It runs under an
   existing lock: #147's `finish` section, or a short one of its own. It returns whether
   the read was stored.
4. **`refresh_machine()`** stays as read-then-store for the callers that don't need the
   same lock as anything else.
5. **Readers of the result** (`doctor`, `run`) keep reading `st.machine` after the store.
   - If their own read was dropped, the machine in place came from a *later* read, so it is
     at least as new.
   - `run`'s tier choice and overwrite check therefore never act on a machine older than
     their own read.

Why "started last" is the right order: every input to the machine (the pin, discovery, the
binary on disk) is read after the ticket is taken. So a later ticket sees the world at a
later time, or the same time. The one write the service makes itself is the run's or
`set_herdr_bin`'s pin. It happens before that caller's own read starts, so its ticket is
newer than any read already in flight.

Not chosen:
- **Refusing `recheck`, `refresh` and `doctor` during a run:**
  - `doctor` and `recheck` are UI reads that must answer;
  - the deferred-restart thread can't be refused at all;
  - it wouldn't fix the race between two non-run reads.
- **Holding the state lock across the read:** it does process I/O, and the floor observer
  takes the lock from the status loop.
- **A read mutex serialising the reads:**
  - `recheck` would wait out a run's `--version`;
  - the lost update still happens if a reader holds stale inputs it read before the
    mutex;
  - a ticket is cheaper and needs no extra lock.

## Tests (deterministic: gates, no sleeps)

All of them go in `crates/keitora-core/src/deps/service_host_tests.rs`, with a test-only
`GatedHerdrConfig`. It wraps `MemHerdrConfig`, and its `current_exe` can be held on a
channel the test releases. This is the point after the pin is read and before the store,
the same channel shape as `HeldNet`. It runs entirely in memory, with no files and no
processes.

1. **A stale read doesn't overwrite a newer one** (the red test):
   - pin `a`, then `recheck` on a thread, held after reading the pin;
   - set the pin to `b` and `refresh()` on the test thread (stored);
   - release the held read;
   - the snapshot's `pinned_bin` is `b`.
2. **A run's finish wins over a recheck that started before it** (depends on #147):
   - `recheck` held after reading the old pin;
   - a fake install runs to Done and pins;
   - release the recheck;
   - the snapshot still shows the run's pin, and the Done event's snapshot does too.
3. **A dropped read leaves the newer machine whole,** not mixed: the route and current
   version still match `b`.
4. **Tickets in order:** a plain unit test of `store_machine` that sets the stored and
   dropped cases (a newer ticket replaces; an equal or older one is dropped).

## Scope

- In: `service.rs` (state fields, read/store, the callers), `doctor.rs` and `upgrade.rs`
  (only if #147's read/store split changes their calls), and the tests above.
- Out:
  - `set_herdr_bin`/`restart_to_finish` refusal rules: unchanged.
  - The Tauri host (`src-tauri/src/deps`): it shares this service and needs no change.
- No GLOSSARY or ADR change: an internal ordering rule with no new domain term.

## Validation

The lane brief's full set (fmt, the clippy runs, workspace tests, `yarn test`). There's no
UI change, so no screenshots, and perf doesn't apply (no hot path).

## Revisions after refine (binding)

A fact-check (sonnet) and an adversarial review (opus) ran against this plan and the code.
Every real finding is folded in below, and these revisions override the sections above.

- **V1. Corrected facts:**
  - **`restart_to_finish` is not guarded.** It checks for a run once, drops the lock, and
    claims nothing, so its read can overlap a run that starts during its restart.
  - **The hosts' startup reads differ.** The Tauri host's startup calls `recheck` (on
    `deps-startup`); only the GPUI host calls `refresh`.
  - **GPUI serialises its own reads.** It runs `refresh`, `recheck`, `doctor` and
    `set_herdr_bin` on the single settings worker, so they never race each other. GPUI's
    race is against the run, the deferred-restart thread and an outside write. Tauri
    commands have no such worker.
- **V2. Each read is consistent with itself.** This is the main design change.
  - **The problem:** every `HerdrConfig::current_exe` impl reads the pin again on its own,
    so a single read could store `{pinned: a, current: b}`. `effective_floor` then
    quietly falls back, and nothing re-reads.
  - **The fix:** `read_machine` reads `pinned()` again after `--version`. If it changed, it
    retries with a fresh ticket, up to 3 attempts. If the pin is still moving after that,
    the read is dropped and logged; the machine in place stays consistent, and the next
    read fixes it.
  - **Not chosen:** a new `current_exe_for(pinned)` trait method. It would change four
    impls (both hosts and two fakes) for what one local check does. Discovery (`PATH`)
    stays outside this guarantee, as it is today.
- **V3. The guarantee, narrowed.**
  - **Guaranteed:** the machine in place comes from the newest consistent read that started
    after any write the service made. Every service pin write (the run's swap and
    restore, and `set_herdr_bin`) is followed by its own read with a newer ticket.
  - **Not ordered:** an outside write (another host on the shared registry, or a hand edit)
    has no reader of its own. V2's check still turns a read that saw that write into a
    retry under a newer ticket, rather than a stored mix.
- **V4. One machine per caller.**
  - **`store_machine` returns the machine now in place,** cloned under the store's lock,
    rather than a bool.
  - **`doctor` and the run's `drive` use that return value.**
  - **`drive` passes its copy into `select`,** which stops re-reading
    `st.machine.current_version`. A `recheck` stored in between could otherwise mix two
    machines into one tier decision.
  - **The Done snapshot is built from `st.machine` after the store,** never from `finish`'s
    own read (#147's locked section).
- **V5. Accepted, and stated.**
  - Between the run's swap and `finish`'s store, snapshots from progress or `set_tier` can
    show the old pin. `finish` corrects it.
  - `start_install`, `build` and `details_report` read the machine in place with no fresh
    read. Tickets keep that machine monotonic but don't make it fresh, which is a non-goal.
  - The Tauri host's `service_tests.rs` keeps its own config fakes, and is out of scope.
- **V6. Test rig.** `GatedHerdrConfig` holds `pinned()`: it takes the value, signals
  "entered" on one channel, blocks on a "release" channel, then returns the value.
  - **Armed once, then off,** so the run's own reads and the test thread's reads never
    block.
  - **The rig needs a constructor that takes a config.** A test keeps
    `Arc<GatedHerdrConfig>` and passes `Box::new(arc.clone())`, through the existing
    `impl HerdrConfig for Arc<T>`.
  - **Every held-read test waits on "entered"** before it writes the pin, so it fails
    without the fix every time.
- **V7. Tests, revised.**
  1. **The stale-pin test:** recheck held after reading `a`. Pin `b`, then `refresh` on the
     test thread. Release the held read. Assert `pinned_bin` is `b`, and that recheck's own
     returned snapshot shows `b`.
  2. **A run's finish wins** (needs #147): recheck held. The run swaps and finishes, then
     `wait_idle`. Release. The last `deps://status` event and recheck's returned snapshot
     both show the run's pin.
  3. **No mixed machine:** recheck held after reading `a` while the pin moves to `b` with
     no other read. Release. The machine is consistent (`pinned == current == b`), through
     V2's retry.
  4. **`store_machine` ordering** (unit): a newer ticket replaces; an equal or older one is
     dropped and returns the machine in place.
  5. **`select` uses `drive`'s machine:** a check, under the rig, that the version on the
     tier decision is from `drive`'s read.

### Round 2 (adversarial, opus) — binding

A second adversarial pass checked V1–V7. It found the design sound, with three changes.

- **V8. The guarantee has an exhaustion case.**
  - **When V2's retries run out, the read is dropped,** and the machine in place may then be
    *older* than that caller's read. For `finish`, that can mean a Done snapshot without the
    new pin.
  - **Only an outside writer can cause it,** by writing the pin three or more times inside
    one read. The service's own writes are each a single write followed by a read.
  - **We still drop, and log it at warn level.** Storing the last attempt would bring back
    the mixed machine that V2 exists to prevent.
  - **V3 is amended:** the guarantee holds unless the retries run out.
- **V9. The gate can fire on the Nth `pinned()` call.**
  - **Test 1 arms it on call 2,** which is V2's re-read. The held read is then a consistent
    `{a, a}`, and only the ticket can drop it. Without this, V2's retry alone would pass
    tests 1 to 3.
  - **Test 3 arms it on call 1.**
  - **Every wait on "entered" uses `recv_timeout`,** so a gate that never fires fails the
    test instead of hanging it.
  - **`GatedHerdrConfig::current_exe` calls the inner config's `current_exe`,** never its own
    gated `pinned()`.
- **V10. Test 5 is dropped.**
  - **There is no hold point** between `drive`'s store and `select`'s read, so the test
    could never fail without the fix.
  - **The guarantee is in the signature instead:** `select` takes the version as a
    parameter, so it can't read `st.machine` again.

Refine is closed: the decisions above stand. The plan is complexity small, and it skips
fracture, singletonize and loss check.

## Sequencing

Implementing starts after #147 lands, rebased onto it:

1. One commit,
   `fix(keitora-core): machine reads land in the order they started, each consistent with itself`.
   It includes:
   - tickets, the V2 check, `store_machine` returning the machine, and `select` taking the
     version;
   - `GatedHerdrConfig`, a rig that takes a config, and tests 1–4.
   It is written test-first: test 3 and the unit test go red first, then test 1 (red until
   the re-read exists), then test 2.

### After #147 landed (binding)

#147 landed in a different shape from the one planned above.
- **What changed:** `swap` calls `refresh_machine()` right after `set_pinned`, while the run
  is still Running, and `finish` is unchanged. There is no separate store under `finish`'s
  lock.
- **Effect on this plan:** the ticket lives in `refresh_machine` itself, which covers every
  read: `swap`'s, `set_herdr_bin`'s, `finish`'s, the deferred restart's, `recheck`,
  `refresh` and `doctor`.
  - `swap`'s read follows the run's own pin write, so its ticket is newer than any read
    already in flight.
  - Test 2 holds the recheck until the run is done, then releases it.
  - `store_newer` is a free function over the slot and its ticket, so the unit test needs
    no `State`.
- **Implemented as sequenced,** in one commit:
  - Red first: the mixed-pin test stored `{a, b}`, and the stale-pin and install tests
    timed out at the gate (the pre-fix code never re-reads the pin).
  - Then green, and the deps suite passed 10 runs in a row.

## Quality pass

- **`/code-review high`:**
  - **Taken: the `refresh_machine` doc and the warn line.** They overpromised and misled.
    The doc now names the exhaustion case, and the log says the read was dropped and the
    earlier machine kept.
  - **Taken: the a→b→a case.** A pin an outside writer moves and moves back between the
    two pin reads goes unseen. This is now stated in `read_machine`'s doc.
  - **Not changed: three findings already decided at refine.**
    - Exhaustion returns an older machine (V8). This was kept deliberately, because storing
      the last attempt would store a mixed machine.
    - A→b→a, and outside writes that aren't ordered (V3). These are documented, and only
      an outside writer can cause them.
- **`/simplify`:**
  - **Taken:**
    - The issued ticket is an `AtomicU64` on `Inner`, so no lock round-trip per attempt.
    - One test rig: `Rig` holds the gated config, and `GatedRig` is gone.
    - A `park_recheck` helper, and `pin_a_of_two`.
    - Gate locks tolerate poison, as `MemHerdrConfig`'s do.
  - **Skipped:**
    - `MachineRead` as a tuple: the named fields read better.
    - Merging the gate with `HeldNet`: the shapes differ (counted, with an "entered"
      signal).
    - `#[must_use]` on `refresh_machine`: most callers rightly want only the store.
    - A stamped `Machine`: it would touch every `st.machine` reader.
    - The tier guess in `start_install` reading `st.machine`: a non-goal (V5).
    - A cheaper pin re-read: one config load, next to the `--version` process.
