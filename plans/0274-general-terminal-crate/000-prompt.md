# 0274 — implementation entry point

Proposal: `../0274-general-terminal-crate.md` (binding; its Decisions are agreed and its appendices
list every file, line and import edit). Line numbers in it are for the tree it was written
against: if one has moved, find the item by name.

Branch: `llm/andrew/keitora/0274-general-terminal-crate`.

## Stages

Implementation is **sequential**. Each stage builds, its tests pass and it is committed before the
next starts. Seams come first, inside the existing crates; the move is then mechanical; docs, CI
and the outside-build proof come last.

1. `001-copy-filter.md` — `copy_text` takes a filter; `selection::unfiltered`.
2. `002-opener-split.md` — `Opener`, `RecordingOpener`, `Opened`, `OpenError` leave `opener.rs` and `file_validation.rs`.
3. `003-archive-setting.md` — the snapshot-history setting moves to `archive_setting`.
4. `004-herdr-paste.md` — the paste chunking splits out of `paste.rs` into its own module.
5. `005-wire-split-herdr-feature.md` — `keitora-stream`: `wire` and `wire::codec`, the `herdr` feature, optional deps.
6. `006-term-crate-stream.md` — create `keitora-term`, move all of `keitora-stream` into it, delete `keitora-stream`.
7. `007-term-crate-terminal.md` — move the general `keitora-terminal` modules, tests and the paste chunking into `keitora-term`; switch every dependent.
8. `008-wording-and-readme.md` — neutral comment wording in the moved files; the crate README.
9. `009-ci.md` — the `rust-term` job, the `rust` aggregate, Windows steps, `ci-local.ps1` rows.
10. `010-docs-and-proof.md` — doc edits, the outside-build proof, the workspace-wide final check.

## Test rigor

- New logic ships with `#[cfg(test)]` coverage in the same commit. Untested new logic is not done.
- Moved tests keep passing with the same assertions. A test that has to change for a seam (an
  added argument, a new import path) changes only that; its checks stay as they were.
- Run `cargo test -p <crate>` for each crate the stage touches, and `cargo clippy -p <crate>
  --all-targets` too. One cargo process at a time (they share the `target/` lock).
- No `--workspace` runs until stage 10. A stage that edits dependents builds and tests each
  dependent by name.
- Do not edit a moved test's assertions to make it pass. If one fails, the move or the seam is wrong.

## Rules

- No task numbers or stage names in code, comments or commit messages (`AGENTS.md`). Before
  each commit: `git grep -nE '#[0-9]{3,4}' -- <changed files>` is empty and so is
  `git log -1 --format=%B | grep -E '#[0-9]'`. These plan files are exempt.
- Conventional Commits: `type(scope): description`, one line, no trailing task tag.
- Public repo: placeholder names only in code, fixtures, docs and commit text (`proj`,
  `my-game`, `Alice`, `user@example.com`, `C:/Users/x/...`).
- Commit trailer: `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Stage whole files. The pre-commit hook can drop the unstaged hunks of a partly staged file.
- Use `git mv` for every moved file, so history follows it. Edit after the move, in the same
  commit.
- Text a person reads (README, docs, comments) is plain and short.
- Sub-agents work in this checkout and take turns running cargo.
