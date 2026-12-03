# 0177 / 01 — Shared extractions (keitora-core `resume` and `recovery::driver`)

Source: `proposal.md` revision 5, sections 1 and 2. Base: `gpui-poc` at `40a4ab91`.
Paths are repo-relative. `tauri/` means `src-tauri/src/backend/herdr/`.

## Goal

Move the host-neutral resume decision and the recovery driver out of the Tauri app into
`keitora-core`, so the GPUI real backend can use them. The Tauri app moves onto both
extractions and **its behaviour does not change**: its whole `src-tauri` suite stays green
after each extraction. One stage per extraction.

## Context it depends on

- Nothing from the other docs. The other docs depend on this one:
  - `02-backend-surface-and-contract.md` uses `ResumeOutcome`.
  - `03-gpui-resume.md` uses `resolve`, `resume_words`, `next_fallback`, `ResumeOutcome`.
  - `04-gpui-recovery.md` uses everything in `recovery::driver`.
  - `06-live-and-managed.md` section 2 (managed server) uses `recovery::driver` too.
- Verified facts about the tree (2026-11-30):
  - `keitora-core` depends only on `keitora-tasks` (`crates/keitora-core/Cargo.toml`), so
    there is no cycle. It has no `dirs` dependency. Its `test-support` feature exists
    (`Cargo.toml:11`); `src-tauri` dev-dependencies already enable it (`src-tauri/Cargo.toml:85`).
  - These types already live in core and are re-exported by the Tauri app, so the moved driver
    can name them from core: `Generation`, `ServerInstance`, `ServerStartHow`, `DeathEvent`,
    `ReconcileOutcome` (`crates/keitora-core/src/server.rs:16`, `:39`, `:49`, `:90`, `:104-111`),
    `SessionKey` (`crates/keitora-core/src/session.rs:7`), `HeadroomSnapshot`
    (`crates/keitora-core/src/headroom.rs:22`). The re-exports are `tauri/ops.rs:262`,
    `tauri/reconcile.rs:122`, `src-tauri/src/lifecycle.rs:17`, `src-tauri/src/backend/mod.rs:70`,
    `tauri/watchdog.rs:33`.
  - `RecoveryMachine`, `Event`, `Command`, `Phase`, `ResumeMode`, `ResumeOutcomeKind`,
    `RecoveryParams` are already in `crates/keitora-core/src/recovery/machine.rs`; the payload is
    in `crates/keitora-core/src/recovery/payload.rs`.
  - The transcript helpers `claude_session_file_exists`, `claude_project_has_sessions`,
    `encoded_cwd_dir_name`, `pick_jsonl`, `session_id_from_jsonl` live in
    `crates/keitora-core/src/transfer/transcript.rs` (`:29`, `:35`, `:61`, `:156`, `:198`).
    The Tauri-only default `claude_projects_dir()` is `src-tauri/src/transfer.rs:691`; core has
    `claude_projects_dir_from(config_dir, home)` (`transcript.rs:16`).
  - `CODEX_NO_UPDATE_CHECK` is already in core: `keitora_core::agent_updates::version`
    (`crates/keitora-core/src/agent_updates/version.rs:19`, value `["-c",
    "check_for_update_on_startup=false"]`).
  - `is_safe_session_id` is `crates/keitora-tasks/src/config.rs:209`: length at most 128, first
    byte ASCII alphanumeric, every byte alphanumeric, `-` or `_`.

## Files

Create:
- `crates/keitora-core/src/resume.rs` (new module `keitora_core::resume`).
- `crates/keitora-core/src/recovery/driver.rs` (new, moved from `tauri/recovery/driver.rs`).

Edit:
- `crates/keitora-core/src/lib.rs`: add `pub mod resume;` and a bullet for it in the crate doc.
- `crates/keitora-core/src/recovery/mod.rs`: add `pub mod driver;`; update the doc comment (the
  driver now lives here; the thread and the server still belong to the host).
- `crates/keitora-core/src/headroom.rs`: add `FakeHeadroom` under
  `#[cfg(any(test, feature = "test-support"))]`.
- `src-tauri/src/headroom.rs`: delete its `FakeHeadroom` (`:14-58`); tests keep importing
  `crate::headroom::FakeHeadroom` through the existing `pub use keitora_core::headroom::*`.
- `tauri/resume.rs`: `ResumeDecision` (`:63-73`) becomes `pub use keitora_core::resume::ResumeDecision;`;
  `ResumeStore::resolve` (`:258-327`) becomes the wrapper described below.
- `tauri/agent.rs`: `build_agent_args`, `build_agent_args_opts` (`:41-107`) and `next_fallback`
  (`:110-121`) move; `agent.rs` keeps `herdr_kind`, `is_early_exit`, `is_name_taken`, etc.
- `tauri/mod.rs`, `tauri/strict.rs` (the callers of `build_agent_args*` / `next_fallback`; find them
  with `grep -n "build_agent_args\|next_fallback" src-tauri/src -r`).
- `tauri/recovery/mod.rs`, `tauri/recovery/driver.rs` (becomes a thin adapter or is deleted).
- `src-tauri/src/lifecycle.rs` (the `Recorder` implementation).

## Design

### A. `keitora_core::resume`

Move out of the Tauri app, unchanged in behaviour:

| New item in `keitora_core::resume` | Taken from |
|---|---|
| `enum ResumeDecision { Resume { cli: CliKind, id: String }, Continue, Fresh }` (derive `Clone, Debug, PartialEq, Eq`) | `tauri/resume.rs:63-73` |
| `struct ResolveInput<'a>` and `fn resolve(&ResolveInput) -> ResumeDecision` | the pure body of `ResumeStore::resolve`, `tauri/resume.rs:258-327` |
| `fn next_fallback(&ResumeDecision) -> Option<ResumeDecision>` | `tauri/agent.rs:110-121` |
| `fn resume_words(cli: CliKind, d: &ResumeDecision) -> Vec<String>` | the resume arms of `build_agent_args_opts`, `tauri/agent.rs:48-107` |
| `struct AgentArgsOpts { autonomy: bool, hook_trust: bool }` (confirmed) and `fn agent_args(cli, &ResumeDecision, &AgentArgsOpts) -> Vec<String>` | `build_agent_args_opts` moved whole (`tauri/agent.rs:48-107`); `build_agent_args(cli, autonomy, d)` is `agent_args` with `hook_trust: true` |
| `enum ResumeOutcome { Resumed, Continued, Fresh }` with `fn of(&ResumeDecision) -> ResumeOutcome` and `fn word(self) -> &'static str` (`"resumed"`, `"continued"`, `"fresh"`) | the words at `tauri/mod.rs:1139-1145` |

`ResolveInput<'a>` (all fields public):

```rust
pub struct ResolveInput<'a> {
    pub fresh: bool,
    pub cli: CliKind,
    pub cwd: &'a Path,                       // the worktree the agent runs in
    pub row: Option<&'a ResumeRow>,          // keitora_tasks::ResumeRow, the stored row
    pub registry_id: Option<&'a str>,        // the worktree registry's persisted id
    pub projects_dir: Option<&'a Path>,      // Claude's projects dir; None = cannot be located
    pub antigravity_dir: Option<&'a Path>,   // Antigravity's brain/ dir; None = cannot be located
}
```

`resolve` is pure and clears nothing. Order, identical to Tauri (`tauri/resume.rs:258-327`):

1. `fresh` -> `Fresh`. (The caller clears the store; see the wrapper.)
2. The stored `row`, if `row.cli == cli`: its `session_id`, when usable, gives `Resume { cli, id }`.
   Otherwise remember `row.cleared_id`.
3. `registry_id`, when usable and not equal to the remembered `cleared_id`, gives `Resume`.
4. Else Claude: `Continue` when `claude_project_has_sessions(projects, encoded_cwd)`, else
   `Fresh`. Codex: `Continue`. Antigravity: `Fresh`.

"Usable" is `is_safe_session_id(id)` (the shared rule, unchanged) and, per CLI: Claude
`claude_session_file_exists(projects, encoded, id)` where `encoded = encoded_cwd_dir_name(cwd)`;
Codex always; Antigravity `<antigravity_dir>/<id>` is a directory. A `None` `projects_dir` (or an
`encoded_cwd_dir_name` error) makes every Claude check fail; a `None` `antigravity_dir` makes every
Antigravity check fail. This matches Tauri's `claude_dir()` / `antigravity_brain_dir()` closures.

The Tauri wrapper `ResumeStore::resolve(&self, key, &ResolveCtx)` keeps its signature and tests, and
becomes:

1. If `ctx.fresh`: `self.clear(key)`.
2. Fill the default dirs core cannot compute: `projects_dir = ctx.projects_dir.map(Path::to_path_buf)
   .or_else(|| crate::transfer::claude_projects_dir().ok())`; `antigravity_dir = ctx.antigravity_dir`
   else `keitora_tasks::agy_state_dir(&dirs::home_dir()?).join("brain")`.
3. Call `keitora_core::resume::resolve` with `row = self.resume_row(key)`.

`agent_args` is pure over the CLI, the decision and `AgentArgsOpts`. It is for the Tauri app and #184; the GPUI sandbox uses `resume_words` (its Codex output always begins with `-c check_for_update_on_startup=false`). The Tauri call sites call it with
the autonomy they have and `hook_trust: true` (or the value they pass today). The unsafe-id rule moves
with it: an id that fails `is_safe_session_id` degrades `Resume` to `Continue` (Antigravity: to
`Fresh`), `tauri/agent.rs:55-64` (the `Resume` arm of `build_agent_args_opts`). The agent unit tests (`tauri/agent.rs` tests that call
`build_agent_args*` and `next_fallback`, about `:200-265` and `:380-580`) move to core with the code;
`tauri/resume.rs` tests that call `store.resolve` (`:502-795`) stay in Tauri (they test the wrapper)
and a pure copy of each case is added to core against `resolve`.

### B. `keitora_core::recovery::driver`

Move into `crates/keitora-core/src/recovery/driver.rs`, from `tauri/recovery/driver.rs`:
`ResumeReport` (`:33`), the `ResumeRunner` trait (`:42`), `ResumeDispatch` (`:55`), the `Executor` trait
(`:66`), `Clock` (`:89`), `Driver` and its methods (`:92-321`), `run_resume` (`:327-352`). Move `GateView`
(`tauri/recovery/mod.rs:36-51`, the struct and its `Default`) beside them. All of these are
host-neutral.

What the move needs besides updated imports:

- **`Recorder` trait** (new, shape confirmed), in `recovery::driver`, for the two lifecycle records the driver writes
  (`tauri/recovery/driver.rs:229` `RecoveryPhase`, `:243` `RecoveryTiming`):

  ```rust
  pub trait Recorder: Send {
      fn phase(&self, from: &'static str, to: &'static str, reason: String);
      fn timing(&self, sustain_ms: u64, resume_ms: u64, sessions: u32, failed: u32, final_cap: u32);
  }
  ```

  `Driver::new` takes a `Box<dyn Recorder>` as one more argument. The Tauri implementation calls
  `lifecycle::record(LifecycleEvent::RecoveryPhase { from, to, reason })` and
  `lifecycle::record(LifecycleEvent::RecoveryTiming { .. })` (`src-tauri/src/lifecycle.rs:51-67`).
  The driver passes `from.as_str()` / `to.as_str()` of the machine's `Phase`.
- `FakeHeadroom` (`src-tauri/src/headroom.rs:14-58`, `#[cfg(test)]`) moves to
  `crates/keitora-core/src/headroom.rs` under `#[cfg(any(test, feature = "test-support"))]`.
- The driver tests (`tauri/recovery/driver.rs:354-1061`) split: the ones that use `RecoveryGate`,
  `ServerGate` / `GateRefusal` (`:357`, `:359`, `:438`) or `lifecycle::with_capture` (`:781`
  `record_timing_goes_to_the_lifecycle_log`) stay in Tauri; the rest move to core.
- `Executor` stays a trait object (`Box<dyn Executor>`).
- **The handle moves too (decided).** Move, from `tauri/recovery/mod.rs`, into `recovery::driver`:
  `PayloadReader` (`:141-156`), `RecoveryHandle` (`:158-264`: `death`, `boot_recovery`, `user_restart`,
  `explicit_stop`, `shutdown`, `resume_now`, `focus`, `start_fresh`, `cancel`, `cancel_project`, `observe`,
  `transfer_lock`, `snapshot`, `reader`), `TransferGuard` (`:273-283`), `Parked` and `Parked::spawn`
  (`:285-321`) and `controller()` (`:323-343`), and `recording_handle` (`:266`, under
  `#[cfg(any(test, feature = "test-support"))]`). `controller(params)` returns
  `(RecoveryHandle, Arc<RwLock<GateView>>, Parked)`: the core version returns the shared view, and Tauri
  wraps it with `RecoveryGate::from_view(view)` where it called `controller` (`tauri/recovery/mod.rs:323`
  built `Arc<RecoveryGate>` itself). `RecoveryGate`, `ServerGate`, `GateRefusal`, `Notifier`,
  `NoopNotifier` and `impl Notifier for tauri::AppHandle` stay in Tauri. The handle's thread name stays
  `herdr-recovery`; the Tauri tests that use `recording_handle` keep working through a re-export.
  `RecoveryHandle::start_fresh` keeps its contract: it returns `false` and sends nothing when the key has
  no queue entry that is not already `resuming` (`:213-222`).
- Tauri keeps: `RecoveryGate`, `ServerGate`, `GateRefusal` (`tauri/gate.rs:24-46`), `Notifier` and
  `NoopNotifier` (the `tauri::AppHandle` impl), and `BackendResumeRunner`.

### C. Sequencing rule

Stage 1 is section A, stage 2 is section B. After each stage run the full `src-tauri` test suite and
the `keitora-core` suite; the Tauri behaviour is unchanged. Extraction is the default. The first step of
stage 2 is the dry read, and its result is recorded in the stage's commit message. If it finds more than the
adjustments listed above, take the fallback: do not extract, and the GPUI loop
described in `04-gpui-recovery.md` is replaced by a loop over `RecoveryMachine::step` /
`next_deadline` with the same behaviour.

## Tests

- `keitora-core`, `resume.rs`: pure `resolve` cases copied from `tauri/resume.rs:502-795` (stored id
  resumes; stored id without a transcript falls back to the registry id; the registry id a row cleared
  is skipped; Claude registry id without a transcript continues when any transcript exists; empty or
  missing transcript dir is `Fresh`; `fresh` is `Fresh`; Codex stored id resumes without a file check;
  Codex with no id continues; a row for another CLI is ignored; the three Antigravity cases).
  Plus new: a `None` `projects_dir` makes Claude `Fresh`.
- `resume_words`, `agent_args`, `next_fallback`: the existing `tauri/agent.rs` tests, moved.
- `ResumeOutcome::of` and `word`: three cases.
- `recovery::driver`: the moved driver tests, over a `FakeExecutor`/`FakeRunner` and a recording
  `Recorder`; one new test that the recorder receives the phase and timing records the machine emits.
- `src-tauri`: the full suite, green, after each stage. The wrapper's tests
  (`resume.rs` `resolve_*`, `agent.rs` removed ones) must pass unmodified except for imports.

## Out of scope

- Any GPUI code (see 03 and 04).
- Moving `RecoveryGate`, `ServerGate`, `GateRefusal`, `Notifier` to core (they stay in Tauri).
- Capturing Codex ids from hook payloads, Antigravity support in GPUI (the shared code supports it).

## Open items

None. All three items of the first draft are decided above: extraction is the default and the dry read is
recorded in the stage commit message; `Recorder { phase, timing }` is confirmed; `AgentArgsOpts { autonomy,
hook_trust }` is confirmed.

## Findings for the planner

All resolved.

1. Resolved: the handle (`RecoveryHandle`, `PayloadReader`, `TransferGuard`, `Parked` and `spawn`, `controller`,
   `recording_handle`) moves to `keitora_core::recovery::driver`; `controller()` returns
   `Arc<RwLock<GateView>>` and Tauri wraps it in `RecoveryGate::from_view`; `RecoveryGate`, `ServerGate` and
   `Notifier` stay in Tauri (Design B).
2. Resolved: `start_fresh`'s Tauri contract (`false` when there is no queue entry that is not `resuming`) moves
   with the handle; the Backend return type is in `02-backend-surface-and-contract.md`.
3. Resolved: the sandbox uses `resume_words`; `agent_args` is for Tauri and #184. The proposal's section 1 sentence
   is corrected.
4. Resolved: citation drift is corrected in this document (`tauri/mod.rs:1076-1095`, `GateView`
   `tauri/recovery/mod.rs:36-51`, admit rules `:84-116`, `machine.rs:133-146` for `ResumeOutcomeKind` and
   `:124-130` for `ResumeMode`, `machine.rs:246-250`). Everything in `src-tauri/` and `crates/` was unchanged
   by the rebase onto `a964a585`.
