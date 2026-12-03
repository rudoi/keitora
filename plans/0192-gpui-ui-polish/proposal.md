# 0192 — GPUI UI polish parity: the switch toast and the hover tooltips

## Goal

Match React's small UI feedback, copy word for word:

1. **"Switched to {project}."** after a successful non-silent switch
   (`src/lib/switchProject.ts:69`). React's lane routes (a lane picked in another project, a
   lane action or diff there, New worktree there) switch silently. A direct switch (the group
   header, the board's switcher, Settings' project list) toasts.
2. **The 18 hover tooltips** GPUI lacks:

   | Where | React | Copy |
   |---|---|---|
   | Lane stage chip | `Lane.tsx:116` | "state file unreadable — showing last good value", or the stage detail |
   | Lane status block | `:240` | "Terminated" when terminated |
   | Lane name | `:244` (`nameTitle`) | "{name} — Terminated" / "{name} — {driver} deciding" / "{name} — needs input" or "{name} — {sessionState}" / the lane's path when available / "{name} — {status label}" |
   | Lane work dot | `:255` | "building" or "agent busy" |
   | Lane drive chip | `:304` | the drive tag's title (the model's `DriveTag.title`) |
   | Group name | `ProjectGroup.tsx:87` | the project key |
   | Group wait ring | `:94` | "needs input" |
   | Group driven count | `:102` | "{n} worktree(s) driven by another worktree" |
   | Group work dot | `:109` | "building" or "agent busy" |
   | Group live count | `:115` | "{count} live session(s)" (plural by live sessions) |
   | Group path | `:125` | the project root |
   | Group ago | `:131` | "working now" or "last activity" |
   | Search: older | `TerminalSearch.tsx:364` | "Older match (Enter)" |
   | Search: newer | `:367` | "Newer match (Shift+Enter)" |
   | Search: case | `:373` | "Case sensitive" |
   | Search: regex | `:380` | "Regular expression" |
   | Search: close | `:384` | "Close (Esc)" |
   | The live pill | `TerminalPane.tsx:2114` | "Back to the live output (End)" |

## Design

- **The copy is pure model functions** in `gpui/model` beside the rail models (lane name
  title, group titles), tested against React's strings. The rail and pane only render them.
- **Each tooltip uses the test-visible `banners::tip`**, so a test can hover the element and
  read the text. Elements that need a hover target get an id in `ids.rs`.
- **The switch:** `Rail::switch_project` toasts on success; the lane routes call a silent
  `switch_to`.

## Tests

- **Model:** each title's branches.
- **Rail and pane:** hover each new tooltip's element and see its copy (a `tooltip_shows`
  helper on the rail and focus rigs).
- **The switch:** a group-header switch toasts "Switched to {key}."; a lane picked in another
  project doesn't.

## Out of scope

- The project-scope health glyph's tooltip (not in the listed sources).

## Quality pass (`/code-review high` and `/simplify`)

Fixed:
- **A terminated lane kept its status block** (code review, important). The tooltip's box
  centred the block, which has no height of its own, so it drew 0px tall. The box now
  stretches its child, and a test checks the block's height and its "Terminated" title.
- **Settings' project pick switches quietly** (code review, important). Its "unsaved project
  edits were discarded" notice shares the toast's slot, so the switch toast would replace it
  (or be replaced). The header and the board still say "Switched to …".
- **The tooltip ids are cached** with the group's and lanes' other ids (`GroupIds.tips`,
  `LaneLabels`), and so is the stage chip's title. Only the lane name's and the counts' titles
  are built as they render (code review, nit; simplify).
- **A deciding lane with no driver name** falls through to its session state rather than
  "alpha —  deciding" (code review, nit).
- **One `status_label`** (the model's, re-exported). **`switched_to` is model copy** beside the
  titles (simplify).

Skipped:
- **Hover checks for the header's right end** (the driven and live counts, the work dot). A
  hover brings the header's actions over them, as in React; the model tests cover their copy.
- **Moving `banners::tip` to a shared module, converting the rail's older `Tooltip::new`
  sites, and one shared `tooltip_shows` test helper.** A wider refactor of code outside this
  change.
- **Passing the tooltip into `work_dot`, `wait_ring` and `status_block`** instead of a box: one
  small element per titled dot.
