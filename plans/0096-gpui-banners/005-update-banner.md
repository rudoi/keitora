# 005 — UpdatesStore, quit seam and the update banner

**Sequential.** After 001 and 004; before 006, 007. Rules: `000-prompt.md`.

## Goal

The app-level updater owner, the quit seam, and the banner stack's first strip: the update banner with
every button wired, mounted under the TopBar.

## Prerequisites

- 001 and 004 committed. #105 status re-checked: if the app shell landed, `quit_for_update` goes in its
  `shell/` module and sets its latch (still quits nothing on the mock).

## Implementation

Proposal sections "Architecture" (Data flow, Rendering cost), "App update banner" (Store, state machine,
quit seam, release notes), "BannerStack", "Shell changes", "Tests" (Banners, update items).
1. `gpui/app/src/updates.rs`: `UpdatesStore`, `UpdatesCenter` global, `init`, `store`, `state`, `banner`,
   `install`, `dismiss`, `check`; subscribe first, then seed; toasts from `toast_for`.
2. `gpui/app/src/shell_quit.rs`: `quit_for_update` recording `UiStub::QuitForUpdate`.
3. `gpui/app/src/banners.rs`: `BannerStack` with `updates` observed and the update strip only (the other
   fields arrive in 006 and 007; the struct is the proposal's, unused fields not yet added). Strip styled
   per "App update banner: Style"; `Release notes` through `LinkOpeners` drained as the pane does; busy
   spinner via `spinner::spinner`. Ids in `ids.rs`.
4. `FocusShell`: `banners: Entity<BannerStack>` cached with `StyleRefinement::default().w_full()` between
   the TopBar and the body; `updates::init` called in `main.rs`, `screenshot.rs` and the test harnesses
   right after the toast layer.
5. Tests, in `banners_tests.rs`: `no_banner_by_default`, `install_downloads_then_applies_then_asks_to_quit`,
   `a_failed_download_shows_the_error_tone_and_retry`, `retry_after_a_failed_apply_skips_the_download`,
   `dismiss_hides_only_that_version`, `updates_store_is_the_one_owner`, `a_manual_status_toasts`,
   `release_notes_are_recorded_by_the_opener`, `a_failed_release_notes_open_toasts`; a `check` unit test;
   render-count scaffolding (`renders` counter, test-only).

## Validation

After the tasklist check:
```powershell
cargo test -j 4 -p keitora-ui-backend -p keitora-gpui
cargo clippy -j 4 -p keitora-gpui --all-targets -- -D warnings
cargo clippy -j 4 -p keitora-gpui --all-targets --features keitora-gpui/perf,keitora-gpui/screenshot -- -D warnings
```
Expected: all pass; with no update available the shell tests and layout are unchanged (an empty stack has
zero height).

## Commit

```
feat(gpui): show the app update banner from one updates store

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
