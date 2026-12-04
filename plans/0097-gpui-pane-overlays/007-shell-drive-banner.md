# 007 — app: the shell wiring, the overlay view and the drive banner

**Sequential.** Rules: `000-prompt.md`.

## Goal
Proposal §7 (`StageLane.resolved`, `RailStore::pane_drive`, `RailEvent::Drive`), §8 (the pane's
`Status` emit; lane-aware `subscribe_in`; `Held.resolved`; `sync_pane_overlay` and its call sites; the
`pane_overlays` field, accessor and render child; the shell's test `renders`), §9 (the view with the
drive banner; lift `banners.rs`'s `Button` and `tip` to `pub(crate)` for reuse), §10 (the layers doc),
§11 (all five zero-work tests), and the drive-banner tests in §12.

## Implementation
`/tdd`: the zero-work tests and the banner tests first (`focus/tests/pane_overlays.rs`, registered with
the other focus test modules), red. Then the wiring. Drive actions go through the rail's
`drive_action` (now `pub(crate)`).

## Validation
`cargo test -j 4 -p keitora-gpui`; clippy (both feature sets).

## Commit
`feat(gpui): draw the drive banner over the shown pane, with no work while hidden`
