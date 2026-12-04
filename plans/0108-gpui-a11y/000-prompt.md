# 0108 implementation: entry point

Branch `llm/andrew/keitora/0108-gpui-a11y` (from `gpui-poc` 4fc7b004). Design: `proposal.md` (with
its binding revisions) fractured into `01-toolkit-and-patches.md`, `02-surfaces.md`,
`03-verification.md`; checklists `settings-drawer-checklist.md`, `narrator-smoke.md`.

Implementation is **sequential**: each stage builds on the one before, is test-first (`/tdd`,
red then green), and is one Conventional Commit that builds and passes on its own. New logic ships
with its `#[cfg(test)]` tests in the same commit. Before each build: no `cl.exe`/`link.exe`/UBT,
10 GB free RAM, D: over 150 GB free; `-j 4`; tests with `KEITORA_CONFIG_HOME` on a temp dir.
No plan ids or plan paths in code or commit messages.

| Stage | File | Commit |
|---|---|---|
| 1 | `001-toolkit.md` | `feat(gpui): add the accessibility toolkit, labels and kill switch` |
| 2 | `002-patches-dialogs-menus.md` | `feat(gpui): name and describe dialogs and menu items through patched gpui-base and gpui-component` |
| 3 | `003-rail.md` | `feat(gpui): give the rail roles, names and keyboard stops` |
| 4 | `004-announcer.md` | `feat(gpui): announce rail reorders to screen readers` |
| 5 | `005-board.md` | `feat(gpui): give the board roles, names and keyboard stops` |
| 6 | `006-pane-shell.md` | `feat(gpui): name the pane, its overlays and the view switch` |
| 7 | `007-perf.md` | `test(gpui): pin accessibility's zero per-frame cost` |
