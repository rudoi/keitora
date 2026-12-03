# 009 — S1d: self-update off, binary rename, product strings, license headers

**Sequential.** After 008; the last S1 stage. Rules: `000-prompt.md`.

## Goal

The fork cannot replace itself or phone home for updates, ships as `keitora-herdr`, and carries the
Apache-2.0 modification notices. At the end of this stage S1 is complete and the branch is fast-forwarded
into the fork's `keitora`.

## Prerequisites

- 006 to 008 committed on `keitora-stream`.

## Implementation

Follow `02-fork-stream-mode.md`, D11 (Housekeeping), and `05-distribution.md` only where D11 refers to it:
1. **Self-update off:** the early `Err("self-update is disabled in keitora-herdr; ...")` at the top of
   `update::self_update`, the early `return` in `update::auto_update` before the update-check log, the
   two manifest URLs replaced with the `.invalid` ones. The agent-detection catalog fetch is left alone.
2. **Binary rename:** add `[[bin]] name = "keitora-herdr" path = "src/main.rs"`, keep `[package]
   name = "herdr"`, and mechanically update `env!("CARGO_BIN_EXE_herdr")` to
   `env!("CARGO_BIN_EXE_keitora-herdr")` in the integration tests (`grep -rl CARGO_BIN_EXE_herdr tests`).
3. **Product strings:** `app_dir_name()` (so the fork's config and state are isolated from a stock install),
   the CLI spec/completion/help roots, help URLs and the update hints, exactly the list in D11; **not
   renamed:** `HERDR_*` env vars, socket file names, protocol/source ids, `skills/` and `integration/`
   script names. Fix tests that assert help or completion text.
4. **License:** `LICENSE` untouched; the `// Modified by Keitora (keitora-herdr, a fork of herdr v0.9.5):
   <one-line summary>.` header on every modified source file in S1 (a mechanical pass over
   `git diff --name-only keitora..keitora-stream -- '*.rs'`), the same sentence at the top of `README.md`.
   No claim of upstream endorsement.
5. Tests: `self_update` returns the disabled error and `auto_update` performs no network call (assert via
   the existing update test seams; add one if none exists); `app_dir_name()` returns `keitora-herdr`
   (and `keitora-herdr-dev` in debug); the integration tests and help/completion tests compile and the
   text-assertion unit tests pass; a test or script check that every `.rs` file changed in the branch has
   the modification header (a small `#[test]` that reads the file list is acceptable; otherwise a one-line
   `git grep -L` check in Validation).

## Validation

In `D:/repos/keitora-herdr-stream`, after the tasklist check, `$env:ZIG` set:
```powershell
$t = "$env:LOCALAPPDATA\keitora-gpui-poc\herdr-build\target-stream"
cargo test --locked -j 4 -p herdr --bin keitora-herdr --target-dir $t         # the fork's unit suite (renamed bin)
cargo test --locked -j 4 --no-run --target-dir $t               # integration tests compile with the new bin name
cargo build --release --locked -j 4 --target-dir $t
Test-Path "$t\release\keitora-herdr.exe"                         # True
git diff --name-only keitora..keitora-stream -- '*.rs' | ForEach-Object { if (-not (Select-String -Quiet -Pattern 'Modified by Keitora' -Path $_)) { $_ } }   # prints nothing
```
Expected: lib suite green (or the filters run, if the full suite is too heavy, stated), build produces
`keitora-herdr.exe`, no file lacks the header. **Do not run the integration tests or either exe.**
Then, locally in the fork: `git -C D:/repos/keitora-herdr merge --ff-only keitora-stream` (never push).
Copy `conpty\` next to the built exe for later stages.

## Commit

Two commits on `keitora-stream`, before the fast-forward:

```
feat(stream): disable self-update and rename the binary and product strings to keitora-herdr

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
```
docs(stream): mark modified files and the fork notice as the license requires

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
