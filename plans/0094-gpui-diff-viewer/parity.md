# 0094 — diff viewer parity (React `DiffView.tsx` → GPUI `gpui/app/src/diff/`)

Status: **at parity on the mock backend**, with the departures listed below. The real engine
is reached through the same seam later (#117).

## Matched

| Area | React | GPUI |
|---|---|---|
| Mount | `absolute inset-0` over `.body` (rail + stage), TopBar stays; opened by the lane's diff button, switching project first for an inactive group | the same overlay in `FocusShell` over the rail-and-stage row, opened by `RailEvent::OpenDiff` from the rail's pending action (which switches first) |
| Close | Esc, ×, any change of active project | the same; the shell closes it on `RailEvent::Focus` when the active key differs; the keyboard goes back to the board, the shown pane or the shell |
| Fresh state per target | keyed on the worktree | a new target replaces the entity |
| Header | worktree name, `vs {label} ▾` (urgent on a base error), `N file(s) · +A −D`, Inline / Side-by-side, Hide whitespace, × | the same strings, sizes and colours |
| Activity bar | 2 px, while `summaryLoading \|\| fileLoading` | the same condition |
| Base error strip | "Diff base unavailable: {e}. Pick another base above." | same text |
| Tree | 288 px, "CHANGED FILES", `scanning…`, count, collapse/expand all when the first row is a folder; error / "Loading changes…" / "No changes vs {label}." | same |
| Tree rows | compact folders, natural case-insensitive sort folders-first, indent 6 + 12·depth (+15 for files), counts only when > 0, status badges A/M/D/R/U on idle/busy/urgent/waiting/accent-2 with `bg0` text, rename label (old basename in the same folder, else the old path, struck through) | same, from the ported `diffRows.ts` logic and its tests |
| Selection | first file when none or a vanished one, ancestors expanded; stale collapse keys pruned; refetch on selection / row shape / whitespace / base | `TreeState::reconcile` + `FileAsk` (query, shape, base nonce) |
| Stale answers | request id; previous rows stay until the next file loads | the same |
| Body states | Select a file… / error / Loading diff… / Binary file — not shown. / No textual changes. / truncated banner | same strings |
| Rows | hunk header row; inline: two 48 px gutters, sign, highlighted text, wrapping; side by side: zipped del/add runs, one gutter a side, divider | same, rows wrap (GPUI `list` measures each row) |
| Colours | `--diff-*`, `.dln-*`, `.dgut-*`, `.tok-*` dark and light | `DiffColors` with the same values |
| Liveness | `worktrees://changed` re-reads at once; a 2 s tick gated on the revision, never overlapping, first tick always reads, revision recorded after a good load | the same (`WorktreesChanged`, `POLL`) |
| Committed first | committed rows paint before the full summary, which then stays authoritative | the same |
| Base picker | Project default, Auto, Upstream, a ref's tip…, fork point of…; text step with prompts, placeholders, Back, Apply, Enter; empty does nothing | the same |
| Base change | re-read base, summary, committed; reload the open file; also on an outside settings change | the same, on `Event::DiffBaseChanged` |
| Persistence | `keitora:diffSbs`, `keitora:diffHideWs`, both default on | `diffSbs`, `diffHideWs` in the state file, both default on |
| Watcher | start on open, stop on close | a synchronous guard held by the view |

## Deliberate departures

1. **Escape in the picker's text step goes back to the menu.** In React it also bubbles to the
   view and closes the whole diff (no `stopPropagation`), which reads as a bug. GPUI layers it:
   text step → menu → closed menu → closed view.
2. **A failed base change toasts** ("Could not change the diff base: …") and keeps the old base.
   React leaves the rejection unhandled.
3. **No hover titles.** The `title` tooltips (folder `path/ — N files`, file `old → new`, "Close
   (Esc)", "Change the diff base", the collapse/expand tools) aren't ported; GPUI tooltips are left
   to the accessibility task, which owns names and descriptions.
4. **Tree rows are a uniform 24 px.** React's folder rows carry an extra 2 px top margin; the tree
   is a `uniform_list`, so every row has one height.
5. **The activity bar is static** (40 % accent while loading), with no slide animation, so it costs
   no frames and needs no reduced-motion rule.
6. **Comments aren't italic.** Only JetBrains Mono Regular is bundled (FRICTION), so `.tok-comment`'s
   italic falls back to upright; the colour matches.
7. **No text selection or copy inside the diff body.** The browser gives React native selection;
   GPUI has none built in. Left to the keymap/accessibility tasks.
8. **The diff calls take the registry key, not the active project.** The view still closes on a
   project switch, as React's does, so nothing visible changes.

## Not in this task

- The Settings drawer's project-default diff base (`SettingsDrawer.diffBase.test.ts`): the
  settings task (#95).
- The real engine behind the seam: #117 (see the proposal's V7 for the refactor it owns).
