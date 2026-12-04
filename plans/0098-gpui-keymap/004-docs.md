# 004 — docs

**Goal:** the written record matches the code.
**Prerequisites:** 003.

## Implementation
- `gpui/FRICTION.md`: rewrite "`d` is a key-down handler, not a binding" (now `Board && !Input`); add
  keymap entries (WM_CHAR only after an unhandled keydown; Input's Ctrl+arrows win; hosted rail
  propagation; root Tab kept for accessibility).
- Module docs: `keymap.rs` (no longer provisional), `help.rs`, the `focus/mod.rs` header.

## Validation
`git grep -nE '#[0-9]{3,4}'` on changed files is empty.

## Commit
`docs(gpui): record the keymap's key-dispatch findings`
