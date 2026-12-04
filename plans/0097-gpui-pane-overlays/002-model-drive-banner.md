# 002 — model: the pane drive banner

**Sequential.** Rules: `000-prompt.md`.

## Goal
Proposal §1 in `gpui/model/src/drive.rs`: `PaneDrive`, `pane_drive`, `DriveBannerAction`
(`label`, `id`, `menu_item`), `DriveBannerButton`, `PendingLine`, `DriveBannerView`,
`BANNER_SUMMARY_MAX`, `drive_banner_view`.

## Implementation
`/tdd`: port `drive.test.ts` `paneDrive` (4 cases) and `driveBannerView` (6 cases) first, red; then the
code. Add: an empty `escalated_reason` counts as none; a view with no pending prompts gives 0 even when
the activity says more; the `menu_item` mapping.

## Validation
`cargo test -j 4 -p keitora-ui-model drive`; clippy `-p keitora-ui-model`.

## Commit
`feat(gpui-model): add the pane drive banner's view`
