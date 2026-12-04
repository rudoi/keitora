# 001 - Extract `keitora_core::resume`

## Goal

Move the host-neutral resume decision, the resume words, the whole agent command-line builder and the fallback order out of the
Tauri app into a new `keitora_core::resume` module. The Tauri app switches to it with **no behaviour change**.

## Design docs

`01-shared-extractions.md` section A (and Tests for `resume`); `proposal.md` section 1.

## Prerequisites

None (first stage).

## Implementation

Paths: `tauri/` = `src-tauri/src/backend/herdr/`.

1. Dry check of the source: `grep -n "build_agent_args\|next_fallback\|ResumeDecision" src-tauri/src -r` and list every caller; read
   `tauri/resume.rs:63-73, 258-327` and `tauri/agent.rs:41-121` and their tests. Do not change anything yet.
2. **Failing tests first.** Create `crates/keitora-core/src/resume.rs` with only the public signatures (`todo!()` bodies) and add
   `pub mod resume;` to `crates/keitora-core/src/lib.rs` (plus a bullet in the crate doc). Copy the pure `resolve` cases from
   `tauri/resume.rs:502-795` into `resume.rs` `#[cfg(test)]`, rewritten against `resolve(&ResolveInput)` with a tempdir projects dir (stored id
   resumes; stored id without a transcript falls back to the registry id; the registry id a row cleared is skipped; Claude registry id without
   a transcript continues when any transcript exists; empty or missing transcript dir is `Fresh`; `fresh` is `Fresh`; Codex stored id resumes with
   no file check; Codex with no id continues; a row for another CLI is ignored; the three Antigravity cases). Add the new case: a `None`
   `projects_dir` makes Claude `Fresh`. Move the `build_agent_args*` and `next_fallback` tests from `tauri/agent.rs` (about `:200-265`, `:380-580`) into
   `resume.rs`, plus three `ResumeOutcome::of` / `word` cases. Run `cargo test -j 4 -p keitora-core resume` and see them fail (panic on `todo!`).
3. Implement, moving code verbatim where it exists:
   - `enum ResumeDecision { Resume { cli: CliKind, id: String }, Continue, Fresh }` (derive `Clone, Debug, PartialEq, Eq`) from `tauri/resume.rs:63-73`.
   - `struct ResolveInput<'a> { fresh, cli, cwd, row, registry_id, projects_dir, antigravity_dir }` and `fn resolve(&ResolveInput) -> ResumeDecision`: the pure body of
     `ResumeStore::resolve`, same order and "usable" rules (`is_safe_session_id`; Claude `claude_session_file_exists(projects, encoded_cwd_dir_name(cwd), id)`; Codex always;
     Antigravity `<antigravity_dir>/<id>` is a directory). It clears nothing.
   - `fn next_fallback(&ResumeDecision) -> Option<ResumeDecision>` from `tauri/agent.rs:110-121`.
   - `fn resume_words(cli, &ResumeDecision) -> Vec<String>`: the resume arms of `build_agent_args_opts` (Claude `--resume <id>` / `--continue`; Codex `resume <id>` / `resume --last`;
     Antigravity `--conversation <id>` / `-c`), keeping the unsafe-id degrade (`Resume` to `Continue`, Antigravity to `Fresh`).
   - `struct AgentArgsOpts { autonomy: bool, hook_trust: bool }`, `fn agent_args(cli, &ResumeDecision, &AgentArgsOpts) -> Vec<String>` (the whole of `build_agent_args_opts`, built on
     `resume_words`, using `keitora_core::agent_updates::version::CODEX_NO_UPDATE_CHECK`), and `build_agent_args(cli, autonomy, d)` as `agent_args` with `hook_trust: true`.
   - `enum ResumeOutcome { Resumed, Continued, Fresh }` with `of(&ResumeDecision)` and `word(self) -> &'static str` (`"resumed"`, `"continued"`, `"fresh"`; the words at `tauri/mod.rs:1139-1145`).
4. Tauri switch-over:
   - `tauri/resume.rs`: `pub use keitora_core::resume::ResumeDecision;` and make `ResumeStore::resolve(&self, key, &ResolveCtx)` the wrapper: if `ctx.fresh` then `self.clear(key)`;
     fill `projects_dir` from `ctx` or `crate::transfer::claude_projects_dir()`, and `antigravity_dir` from `ctx` or `keitora_tasks::agy_state_dir(&dirs::home_dir()?).join("brain")`; call `resolve`
     with `row = self.resume_row(key)`. Keep its signature. Its tests (`:502-795`) stay and pass unmodified except for imports.
   - `tauri/agent.rs`: delete the moved functions and tests; keep `herdr_kind`, `is_early_exit`, `is_name_taken` and the rest. Re-export or import the core names at the callers
     in `tauri/mod.rs` and `tauri/strict.rs`; use `ResumeOutcome::of(..).word()` where `mod.rs:1139-1145` spelled the words out.
5. Run the validation. If any pre-existing Tauri test needs more than an import change, stop: the move changed behaviour.

## Validation

Run the environment preamble from `000-prompt.md`, then:

```bash
cargo test -j 4 -p keitora-core
cargo test -j 4 -p keitora-tasks
cargo test -j 4 -p keitora
cargo clippy -j 4 --workspace --all-targets -- -D warnings
pwsh scripts/cross-check.ps1 -Target linux -Clippy
git grep -nE '#[0-9]{3,4}' -- crates/keitora-core/src/resume.rs src-tauri/src/backend/herdr/resume.rs src-tauri/src/backend/herdr/agent.rs
```

(The last command must print nothing new.)

## Commit message

```
refactor(core): move the resume decision and agent args into keitora-core

Add keitora_core::resume with ResumeDecision, resolve, resume_words,
agent_args, next_fallback and ResumeOutcome, taken from the Tauri backend.
ResumeStore::resolve is now a thin wrapper that clears on fresh, fills the
default projects and brain dirs, and calls the shared resolve. Behaviour is
unchanged; the Tauri suite passes without edits beyond imports.

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```

## Risks / notes

- `keitora-core` has no `dirs` dependency: the default-dir fill stays in the Tauri wrapper; `resolve` takes injected dirs.
- Citation drift: re-find tests with grep rather than trusting line numbers.
- `agent_args` is not used by GPUI (its Codex output begins with `-c check_for_update_on_startup=false`, which the sandbox grammar refuses); it is extracted whole for the Tauri app and later live work.
