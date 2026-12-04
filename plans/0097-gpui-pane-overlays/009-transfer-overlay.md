# 009 — app: the transfer overlay and its focus

**Sequential.** Rules: `000-prompt.md`.

## Goal
Proposal §9 item 3 (the overlay, backdrop, spinner, Cancel with its own focus handle, the ticker) and
§8's focus rule (the `keyboard_owner` order, the focus key, the call sites).

## Implementation
`/tdd`, red first, with the transfer and focus tests from §12: it covers the pane and hides the banner;
the keyboard goes to Cancel and the terminal gets no keys; Cancel works by click and by Enter; the
keyboard returns to the pane afterwards, also when the banner stays; the diff view keeps the keyboard;
Ctrl+1..9 still work; a hidden-lane transfer shows when that lane is selected; the backdrop is opaque
over a non-running pane; the elapsed line follows the clock.

## Validation
`cargo test -j 4 -p keitora-gpui`; clippy (both feature sets).

## Commit
`feat(gpui): cover the shown pane with the transfer overlay`
