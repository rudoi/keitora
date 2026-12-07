# 0263 / W3: One app model, one intent per action

Parent: `plans/0263-post-cutover-architecture.md` (finding F3, workstream W3, decisions R3 and R4).
Siblings: `01-*` (W1 Run settings), `02-*` (W2 lifecycle tests), `04-*` (W4 hook recorder).
Reference state: base `5f2e11f6`, plan commit `19908f47`. Every file:line below was read at that state.

**Ordering gate.** W3 starts only after task #242 (rail before activity) has landed on `main`. That
branch rewrites `keitora-app/src/{store,startup_phases}.rs`, `rail/{mod,groups,layout,tests}.rs`,
`keitora-live/src/real/{mod,exec,tests}.rs`, `keitora-demo/src/mock/*`,
`keitora-surfaces/src/event.rs` and `keitora-core/src/activity/*`. Step 0 below re-verifies every
reference in this document after the rebase. Line numbers are hints, symbol names are the truth.
Never write task or stage identifiers in source or commit messages (AGENTS.md); this document is
exempt because it lives under `plans/`.

## 1. Goal

After W3:

1. There is one **App model**: a GPUI entity, created once by boot, that owns the plain `RailStore`,
   the Surface controller, the backend event pump and the intent flows. Views subscribe to it. No
   view reaches the store through another view (`rail.read(cx).store()` is gone).
2. "What the user is viewing" (the shell's view, whether the window is focused, and the selected
   worktree) is held once, in the model. Attention suppression reads it there, in plain code, and
   no longer recomputes it in `FocusShell`.
3. The `RailEvent` variants that only relay store state are deleted, together with the `last_*`
   mirrors in `RailView`. The few that are real rail UI events stay.
4. Every user action that calls a Surface does it through an intent: a value, run by a controller,
   folded once by plain code into state and notices. This finishes the sweep for Settings, Deps, the
   board inspector and the task form.
5. Removing a project is one intent with one fold (Settings no longer bypasses it), and "the active
   project cannot be removed" is a seam rule that both worlds apply and both views read.
6. The board's drop and menu decisions derive from the task store's rules, so the board and the
   backend cannot disagree (the shipped divergence on `assigned_to == worktree` is fixed).

## 2. Current state

### 2.1 Who owns what today

- `RailView` owns `store: RailStore`, `controller: RailController`, `projects: Arc<dyn Projects>`,
  the backend event pump and the 2.5 s activity poll (constructor `rail/mod.rs:424-512`),
  `dialogs: Option<dialog::Host>`, `restart_watch`, `loaded`, and the `last_*` mirrors
  (struct fields at `rail/mod.rs:~300-418`). It also owns all rail UI: groups, scroll, drag, hint,
  menus, dock, focus.
- `RailStore` (`store.rs:655`, 3706 lines) is GPUI-free. Its intent fold is `store/intents.rs`
  (`begin` / `settle`), the intent values and controller are `rail_controller.rs` (`RailIntent`
  `:19-71`, `RailController::run`), notices are `intent.rs`.
- The board has its own plain `BoardStore` (`board/store.rs`, intents in `board/store/intents.rs`)
  and `BoardController` (`board/controller.rs`). It stays where it is: a board is a view of tasks,
  not shared app state. It reads the rail's data through `RailStore::board_inputs`.
- Boot builds the store (`boot.rs:717`, `rail_opts.store(clock)`) and the view (`boot.rs:720`,
  `RailView::new`). `FocusShell::new` takes `rail: Entity<RailView>` (`focus/mod.rs:501`).
- Three test rigs build the same wiring: `board/tests.rs:121`, `focus/tests.rs:145`,
  `rail/tests.rs:65` (and `rail/tests.rs:469`).

### 2.2 Every site that reaches the store or the rail from outside `rail/`

Reads of the store (`rail.read(cx).store()` or equivalent), non-test code:

| Site | What it reads | Disposition |
|---|---|---|
| `board/mod.rs:209,212` | `board_inputs()` | model (subscribe to `Changed`, `slices.board`) |
| `boot.rs:857` | `badge()` | model |
| `deps_ctl.rs:176,181` | `deps()`, `deps_progress()` | model |
| `focus/mod.rs:1229` | `focus_target()`, `daemon_state()` | model |
| `focus/mod.rs:1468` | a multi-line `.store()` read | model |
| `focus/mod.rs:1489-1490` | `recovery()` | model |
| `focus/mod.rs:1871` | `pane_drive(lane)` | model |
| `focus/mod.rs:1940,1948` | `resolved_of`, `pane_drive` | model |
| `focus/mod.rs:2151` | `key_for_resolved` | model |
| `focus/mod.rs:2161` | `focus_target`, lanes, projects (`key_parts`) | model |
| `group.rs:188,204` | `project_menu`, `worktree_menu` | model (hooks gain a model handle) |
| `settings/health.rs:121,141` | findings, `now_ms()` | model |

Writes (`rail.update(...)`), non-test code:

| Site | Call | Disposition |
|---|---|---|
| `boot.rs:736` | `host_toasts` | stays on `RailView` (root-rail toast host) |
| `demo.rs:302` | `poll_activity_now`, `select_lane` | model |
| `deps_ctl.rs:448` | `restart_to_finish` | model |
| `focus/mod.rs:508` | `host_dialogs`, `watch_focus_loss` | `host_dialogs` to model, `watch_focus_loss` stays |
| `focus/mod.rs:540` | `set_hosted`, `set_background_tracking` | `set_hosted` stays, tracking to model |
| `focus/mod.rs:745` | `set_background_tracking` | model |
| `focus/mod.rs:899` | `leave_region` | stays (rail focus) |
| `focus/mod.rs:1577,1582` | `lane_action` (Launch, Restart) | model |
| `focus/mod.rs:1591` | `refresh_daemon` | model |
| `focus/mod.rs:1686` | `modifiers_changed` | stays (hint UI) |
| `focus/mod.rs:1951` | `drive_action` | model |
| `focus/mod.rs:2143` | `set_perf_open` | stays (dock pressed state) |
| `focus/mod.rs:2178` | `other_key` | stays (hint UI) |
| `focus/mod.rs:2203` | `switch_project` | model |
| `focus/mod.rs:2262` | `select_lane` | model |
| `focus/probe.rs:135` | `select_lane` | model |
| `group.rs:162,195,212,793,1325` | `menu_opened`, `key_reorder`, `begin_drag` through `Hooks::run` | stay (rail UI) |
| `settings/daemon.rs:96` | `restart_watched_daemon` | model |
| `settings/form.rs:634` | `restart_now` | model |
| `settings/form.rs:702` | `switch_project_quietly` | model |
| `settings/form.rs:730` | `add_project` | model |
| `shell/notify.rs:41` | `jump_to` | model |

Reads that are not the store and stay rail UI: `focus/mod.rs:928` (`region_stop`), `:962`
(`keyboard_drag_active`), `group.rs:2471` (`drop_line_in_window`).

Other holders of `Entity<RailView>` or `WeakEntity<RailView>` that change to the model:
`board/mod.rs:193`, `boot.rs:66`, `deps_ctl.rs:98,137`, `settings/daemon.rs:45,57`,
`settings/form.rs:117,154`, `settings/health.rs:39,83`, `settings/mod.rs:124`,
`shell/notify.rs:36`, `focus/mod.rs:388,501,755`. `group.rs:157,628,2457` and the helpers in
`rail/mod.rs` stay on `RailView` (they are rail UI) but also get the model handle where they read the
store.

### 2.3 `RailEvent` and the mirrors

`RailEvent` (`rail/mod.rs:380-417`) has **15** variants (the parent proposal says 16; the count is 15
and only 9 are relays). The `last_*` fields are at `rail/mod.rs:340-360` (`last_focus`, `last_board`,
`last_drive`, `last_badge`, `last_daemon`, `last_recovery`). `sync` (`rail/mod.rs:829-880`) compares
them and emits the events in this fixed order: badge, attention, Focus, LaneSelected (landed select),
`reveal_selected`, Board, Drive, Health, Deps, restart check, Daemon, Recovery, then the group prop
updates. The only emitter of every variant is `RailView`; the subscribers are `FocusShell`
(`focus/mod.rs:517-540`), `BoardView` (`board/mod.rs:210-216`), `DepsController`
(`deps_ctl.rs:143-146`), `settings/daemon.rs:62` and `settings/health.rs:85`.

Classification (a decision, see D4 and D5):

| Variant | Emitted at | Class | Fate |
|---|---|---|---|
| `Focus` | `rail/mod.rs:842` | (a) relay of store state | `slices.focus` |
| `Board` | `:856` | (a) | `slices.board` |
| `Drive` | `:870` | (a) | `slices.drive` |
| `Health` | `:873` | (a) | `slices.health` |
| `Deps` | `:876` | (a) | `slices.deps` |
| `Daemon` | `:1927` | (a) | `slices.daemon` |
| `Recovery` | `:1936` | (a) | `slices.recovery` |
| `Badge(n)` | `:811` | (a) | `slices.badge` (readers call `store.badge()`) |
| `Attention(news)` | `:825` | (a) with a one-shot payload | model event `Attention`; payload now carries `suppressed` |
| `LaneSelected{key}` | `:716,848,1330` | (b) navigation outcome of an intent (click, jump, landed select) | moves to the model, which runs `select_lane`, `jump_to` and the landed select |
| `OpenDiff{key,worktree}` | `:1382` | (b) navigation request from a pending lane action (the project became ready) | moves to the model, which runs pending actions |
| `TogglePerf` | `:1986` | (b) rail UI (footer button) | stays on `RailView` |
| `OpenHelp` | `:1987` | (b) rail UI | stays |
| `OpenSettings(section)` | `:1731` | (b) rail UI (footer, or a health glyph) | stays |
| `DepsAction(kind)` | `:1964` | (b) rail UI (dock card button) | stays; `FocusShell` forwards it to the deps controller, so the controller stops subscribing to the rail |

`RailEvent` shrinks from 15 variants to 4, and the model gets 4 event kinds (D5).

### 2.4 What the user is viewing, today

- `FocusShell.view: View` (`focus/topbar.rs:24`, `Board | Focus | Grid`; 26 reads in `focus/mod.rs`
  and 8 in `focus/element.rs`), plus the per-project memory `views: HashMap<String, View>`
  (`focus/mod.rs:1008,1067,1254,1257`).
- `FocusShell.target: FocusTarget`, a cached copy of `RailStore::focus_target()` (assigned in
  `refresh` at `focus/mod.rs:1280`, used by stage layout at about a dozen sites).
- `RailStore.viewing: ShellView` and `app_focused: bool` (`store.rs:709-710`), with `ui.selected`
  (the selected worktree). `ShellView` (`rail/attention.rs:16`) is the same enum as `View` under
  another name, with `From<View> for ShellView` at `focus/topbar.rs:41`.
- The round trip: `show_view` and the window-activation observer (`focus/mod.rs:678-682,1020-1030`)
  call `push_viewing` (`:1035`), which calls `RailView::set_viewing` (`rail/mod.rs:801`), which calls
  `RailStore::set_viewing` (`store.rs:888`). The store uses it to acknowledge the viewed worktree
  (`derive_attention`, `store.rs:900-925`). Then the store produces news, the rail emits
  `RailEvent::Attention`, and `FocusShell::attention` (`focus/mod.rs:1046-1061`) **recomputes** the
  same suppression from `self.view`, `window.is_window_active()` and `self.target.worktree`
  (`should_suppress_notification`, `rail/attention.rs:29`) before routing. Root-rail runs toast
  through `RailView::toast_attention` (`rail/mod.rs:698`, call at `:815-824`) with no suppression
  (they show no terminal).

### 2.5 Direct Surface calls still in views

| File | Surface calls | In W3? |
|---|---|---|
| `settings/form.rs` | `get_settings` `:334`, `save_project_settings` `:513`, `save_user_settings` `:535`, `commit_settings_to_project` `:546`, `set_skip_permissions` `:604`, `remove_project` `:668` (and `projects` handed to the worktree picker `:722`) | yes |
| `deps_ctl.rs` | `deps_doctor` `:288`, `deps_install` `:369`, `deps_recheck` `:385`, `deps_set_herdr_bin` `:432`, `deps_details` `:455`, `deps_snooze_upgrade` `:497` | yes |
| `board/inspector.rs` | `task_get` `:163`, `task_delete` `:248`, and through `as_actor` (`:199-208`): `task_claim` `:278`, `task_done` `:283`, `task_unclaim` `:289` | yes (the proposal names only get and delete; claim, done and unclaim go through the same field and are included) |
| `dialog/task_form.rs` | `task_new` `:317`, `task_update` `:328` | yes |
| `pane_overlay_store.rs` | sessions, agent updates, projects (`:147,148,221,414,440,538,558,592,598`) | out (D9) |
| `diff/mod.rs` | `diff_watch` `:193`, `diff_base` `:293`, `diff_revision` `:313`, `diff_summary` `:322`, `file_diff` `:454`, `set_diff_base` `:552` | out (D9) |
| `dialog/agent_update.rs` | `agent_update_live_sessions` `:168`, `_run` `:194`, `_stop` `:213`, `_close` `:278` | out (D9) |
| `dialog/{add_project,create_worktree,worktree_picker}.rs`, `settings/agents.rs` | modal flows with their own state | out (D9) |

### 2.6 Remove-project drift

- Rail path: the project menu confirms (`rail/mod.rs:1667-1684`) and dispatches
  `RailIntent::RemoveProject` (`rail_controller.rs:60,210`). The fold (`store/intents.rs:187-195`) on
  success removes the key from the stored expanded set (`update_expanded(forget)`, so the state file
  is rewritten) and toasts "Removed {key} from the registry.".
- Settings path: `settings/form.rs:667-690` calls `projects.remove_project` directly, toasts the same
  text itself and re-reads. It never runs the fold, so the rail state file keeps a stale expanded
  entry. Both paths must be one intent.

### 2.7 The active-project rule today

Written three times as UI-only checks, enforced nowhere below the views: `rail/menus.rs:193`
(`disabled: is_active.then(|| "Switch to another project first")`), `rail/mod.rs:1647-1665`
(`ProjectMenuItem::Remove if active => {}`), `settings/user.rs:85-96` (`.disabled(p.active)` and the
title). The adapters accept the call: `keitora-live/src/real/surface/projects.rs:95-129`
(`remove_project`, which even has a `was_active` branch that reseeds the project) and
`keitora-demo/src/mock/mod.rs:1078-1095` (`remove`, which clears the active entry). The Projects
contract pins the **opposite**: `keitora-surfaces/src/contract/projects.rs:190-209`
`remove_of_the_active_project_clears_it`, wired in the macro at `:386-388`. The seam rules module is
`keitora-surfaces/src/rules.rs` (260 lines: `reorder_refusal`, `restart_terminated_refusal`,
`herdr_path_refusal`, ...); seam refusals use `BackendError::Invalid` (module header).

### 2.8 The board's `decide_lane` copy

`board/dispatch_menu.rs:79-113` re-states the store's refusals: terminal status is invalid; a worktree
lane is invalid when blocked; invalid when `status != Open || assigned_to.is_some()` (comment: "this
one included"); otherwise decided by session state. The store's rule is `keitora-tasks/src/rules.rs:41-58`
`reserve_refusal(id, status, assigned_to, blocked_by, worktree)`: it refuses when assigned to
**another** worktree, when blocked, and when not `open`. So the backend allows a dispatch of an open
task already reserved to the same worktree (it is idempotent: the Demo returns the "already
dispatched" outcome, `keitora-demo/src/mock/mod.rs:1936-1941`, and the board classifies it as a no-op,
`dispatch_menu.rs:34-42`). The board forbids it (test `dropping_on_its_own_lane_is_invalid`,
`dispatch_menu.rs:~449`). A second divergence: the Open lane's release (`:69-75`) is allowed for any
non-terminal assigned card, while `keitora-tasks/src/rules.rs:62-65` `release_refusal` also refuses
`backlog`. Callers of `decide_lane`: `board/store.rs:458,460,461,595` and `dispatch_menu.rs:290,299`.

Dependency fact that shapes the fix: `keitora-app` depends on `keitora-tasks` only as a dev-dependency
(`keitora-app/Cargo.toml:137`), and `keitora-surfaces` depends on it only as an **optional**
dependency enabled by the `contract` feature (`keitora-surfaces/Cargo.toml:17,25`).

## 3. Decisions

**D1. The model is a GPUI entity named `AppModel`, in `crates/keitora-app/src/model.rs`** (a `model/`
folder only if it passes about 800 lines). It owns exactly: the `RailStore`, the `RailController`, the
`Arc<dyn Projects>` the rail used, the event pump and activity poll tasks (moved verbatim from
`RailView::new`), `loaded`, the window's `dialog::Host` (`host_dialogs`), the settings restart watch
(`restart_watch`), and the saved-state `StateFile` (the model saves the expanded groups when
`Changes::save_expanded`). It imports no layout, scroll, drag, hint or focus types. Rule for moving a
`RailView` method: it moves to the model if it touches `self.store`, `self.controller` or
`self.dialogs` and nothing of geometry, focus, scroll, drag, hints, menus or the dock. Method map (by
current line in `rail/mod.rs`):

- Moves: `when_loaded` 647, `host_dialogs` 677, `toast_attention` 698 (becomes a model function that
  jumps through the model), `jump_to` 712, `set_background_tracking` 722, `store` 726 (the model's
  accessor), `loaded` 731, `apply` 788, `set_viewing` 801 (D6), `emit_attention` 807, the store-facing
  half of `sync` 829 (D4), `dispatch` 922, `settled` 943, the expanded-group methods
  `toggle_group`, `collapse_others`, `expand_all` 960-974 (they call the store and `sync`),
  `save_order` 1256, the lane block 1270-1334 (`switch_project`, `switch_project_quietly`,
  `switch_to`, `select_active_lane`, `route_select`, `follow_route`, `select_lane`), `lane_action`
  1337, `run_action` 1352, `kill_session`, `run_kill`, `recovery_start_fresh`, `recovery_focus`,
  `kill_needs_confirm` 1393-1463, `transfer`, `confirm_import`, `start_transfer` 1483-1585,
  `poll_activity_now` 1587, `drive_action` 1629, `remove_project` (confirm then dispatch) 1667,
  `new_worktree` and `create_worktree` 1686-1708, `open_lane` 1710, the dock and daemon block
  1789-1955 (`refresh_daemon`, `restart`, `restart_daemon`, `restart_watched_daemon`,
  `restart_watched`, `watch_restart`, `check_restart`, `restart_now`, `restart_to_finish`), and
  `add_project` 1992.
- Stays on `RailView`: everything about `groups`, `scroll`, `autoscroll`, `reveal_*`, the drag
  methods 976-1264, `hint_action`, `modifiers_changed`, `select_by_number` 1748-1785, `menu_opened`,
  `pick_lane_item` and `pick_project_item` (they only translate a menu pick into a model call),
  `open_diff`, `open_health`, `open_settings` (they emit the UI events), `deps_action`, `footer`,
  `perf_open`, `set_perf_open`, `set_hosted`, `attach`, `host_toasts`, the focus-region methods,
  render and `RailDock`. `RailView::store()` is deleted; its readers use the model.
- `RailView` holds `model: Entity<AppModel>` and a subscription to it.

If a method is ambiguous, apply the rule and note the call in the commit message; do not invent a
split, and never leave a method duplicated in both places.

**D2. Where the model lives and who builds it.** Boot builds it, before any window content, with
`cx.new` at app level (`boot.rs`, replacing the store build at `:717`). `Booted` (`boot.rs:66`) gains
`model: Entity<AppModel>`. It is passed to `RailView::new(model, opts, cx)`, to
`FocusShell::new(model, rail, opts, window, cx)`, and from the shell to the views that need it: the
board (`BoardView::new`, replacing its `rail` parameter), `DepsController::new`, the settings drawer
(`settings/mod.rs:124`) and its Health and Daemon sections, `shell/notify.rs::handle_clicks`, and
`GroupView`/`Hooks` (read-only menu models). Views get it as an `Entity<AppModel>` argument, never
through a global. The three test rigs build the model first, then the views.

**D3. Naming.** "Model" is new vocabulary, so step 12 adds two terms to `GLOSSARY.md`: **App model**
(the one entity holding the app's shared state, which views subscribe to and act on through intents;
it holds no rules) and **Intent** (one user action as a value, run by a controller through a Surface
and folded once into the model by plain code). `RailStore` keeps its name in this change: the rename
(it holds more than rail state now) touches about 200 sites and a 3700-line file and is a follow-up,
so the glossary entry names it as "the plain store inside the App model".

**D4. Events: slices, not relays.** The model emits a single `ModelEvent::Changed { changes: Changes,
slices: Slices }` after every fold. `Slices` is a plain struct of booleans in `store.rs`: `focus,
board, drive, health, deps, daemon, recovery, badge`. The `last_*` mirrors and their equality guards
move into the store as one `Emitted` struct and one method `RailStore::take_slices(restart_watched:
bool) -> Slices`, which does what `sync` does today (`take_focus_dirty` plus the `focus != last_focus`
guard, and so on). That keeps the guard (events only for real changes), makes it a plain testable
function, and removes the mirrors from every view. Views react by reading the model; a view that
cares about one slice returns early when its flag is false. The model never calls `cx.notify()` for a
fold: `RailView` notifies itself and exactly the group views whose props changed from `changes` (the
precision the rail has today), and other views notify on their own slice.

**D5. The model's event set.** `ModelEvent::{Changed{..}, Attention(Vec<AttentionNews>),
LaneSelected{key}, OpenDiff{key, worktree}}`. `Attention` is separate because it is one-shot (drained
by `take_attention_news`). `LaneSelected` and `OpenDiff` are navigation outcomes of model intents.
`RailEvent` keeps `TogglePerf`, `OpenHelp`, `OpenSettings(SettingsSection)`, `DepsAction(kind)`.

**D6. Where "viewing" lives, and how attention reads it.**
- The model holds `view: View` and `app_focused: bool`. `View` (Board, Focus, Grid) moves from
  `focus/topbar.rs` to the model module; `ShellView` and `From<View> for ShellView` are deleted, and
  all of `ShellView`'s users (`rail/attention.rs`, `keymap/bindings.rs`, `store.rs`,
  `focus/mod.rs:2163,2324`) use `View`. The selected worktree stays in the store (`ui.selected`) and
  is not copied.
- Writers, one each: `FocusShell::show_view` calls `model.set_view(view)`; the window-activation
  observer calls `model.set_window_active(bool)`. `push_viewing` and `RailView::set_viewing` are
  deleted. Both model setters call the existing `RailStore::set_viewing` fold.
- Readers: `FocusShell` replaces the field `self.view` with a helper `fn view(&self, cx: &App) ->
  View` that reads the model (34 sites; sites without a `cx` take one, the render sites in
  `focus/element.rs` already have it). The per-project memory `views: HashMap<String, View>` stays in
  `FocusShell` (UI memory of a choice, not a fact about what is on screen) and writes through
  `show_view`.
- `FocusShell.target` stays as the stage-layout baseline that `refresh` diffs against (it is the
  previous `focus_target()`, needed to detect a project change and to plan the stage). The rule goes
  into its doc comment: `target` is read only to lay out the stage, never to decide attention or
  acknowledgement. Replacing it belongs to the FocusShell decomposition (out of scope).
- Attention: the store decides suppression where it derives the news. `AttentionNews` gains
  `suppressed: bool`, computed in `derive_attention` as `!n.background &&
  should_suppress_notification(app_focused, view, ui.selected, worktree)` (the function stays in
  `rail/attention.rs`). `FocusShell::attention` then only routes: `news_route(n.background,
  n.suppressed, cfg!(target_os = "macos"), model.app_focused(), self.os_notifications)`, so it holds
  no copy of view, selected worktree or window state. The root-rail host (the rail as window root,
  `toasts` set) subscribes to `ModelEvent::Attention` too and toasts every non-background item
  (`suppressed` is false there because its view is Board, which shows no terminal). One handler
  shape, two hosts, no `toasts.is_some()` branch inside the model.

**D7. Intent shapes for the remaining views.** All follow the rail's pattern: a value, a controller
that is the only place a Surface is called, a plain fold that returns notices.
- *Rail intents* gain nothing except the remove-project change (D8).
- *Settings*: `settings/controller.rs` with `SettingsIntent::{Read, SaveProject(ProjectSettingsSave),
  SaveUser(UserSettingsSave), Commit, SetSkipPermissions{cli, on}}` and `SettingsDone`; plain fold
  `settings/intents.rs` `settle(intent, done) -> SettingsFolded { notices, reseed: Option<Seed>,
  busy_off: Option<Busy>, applied: Option<(CliKind, bool)> }` reproducing exactly today's `run`
  (`settings/form.rs:550-586`: success toast text, failure toast, busy flag off, reseed only on
  success) and `toggle_autonomy` (`:596-626`). Remove-project is **not** a settings intent: the form
  calls the model's `RailIntent::RemoveProject` (D8). The form keeps `Keitora` only for the worktree
  picker's `projects` (`:722`, an out-of-scope dialog).
- *Deps*: `deps_ctl.rs` gets `DepsIntent::{Doctor, Install{tier, confirm_overwrite}, Recheck{quiet},
  SetHerdrBin{path, prefix}, Details, SnoozeUpgrade}`, a controller over `Arc<dyn Settings>`, and a
  plain fold in `deps_intents.rs` returning `{write_back: Option<DepsStatus>, rows:
  Option<Vec<DoctorRow>>, notices, clipboard: Option<String>}`. `DepsController` keeps its dialog
  state (rows, `checking`, `forced`, `hidden`) and calls the fold; the per-call toast prefixes ("Could
  not start the install", "Re-check failed", "Could not clear the herdr path", "Could not use that
  herdr", "Could not copy details") become constants asserted in the fold's tests. Write-back still
  goes through `Update::Deps` into the store, via the model.
- *Board inspector and task form*: their results are not board state (they land in the panel's `err`
  and the form's `busy`), so they use a stateless call fold instead of `BoardStore::begin/settle`:
  `board/task_calls.rs` with `TaskCall::{Get{id}, Claim{id, actor}, Done{id, actor}, Unclaim{id,
  actor}, Delete{id}, Create{title, description, priority, tags}, Update{id, patch}}`,
  `TaskCallDone`, `BoardController::call(TaskCall)` (the one place those Surface methods are called
  from the app) and `fold(&TaskCall, TaskCallDone, still_selected: bool) -> TaskOutcome { error:
  Option<String>, detail: Option<Option<TaskDetail>>, reload: bool, deselect: bool, close_form: bool }`.
  `InspectorView` and `task_form::Form` take a `BoardController` instead of `Arc<dyn Tasks>`. The
  inspector's Claim and the board card's `BoardIntent::Claim` stay two entry points with different
  presentation (panel error versus the board's error line and `inflight` tracking); both end in the
  same controller `task_claim` call and the same rule (success reloads, failure shows the message
  inline). Folding them further is out of scope.

**D8. Remove-project: one intent, one fold, one rule.**
- Intent and fold: `RailIntent::RemoveProject{key}` and `store/intents.rs:187-195` are the only path.
  `settings/form.rs::remove` calls `model.dispatch(RailIntent::RemoveProject{key})`, which now returns
  a `futures::channel::oneshot::Receiver<bool>` (true: no error). Callers that need completion (the
  form re-reads on success) await it; the others drop it. The form keeps its re-read and busy handling
  after the receiver resolves, and loses its duplicate success toast (the fold's toast is the only
  one).
- Rule: add to `keitora-surfaces/src/rules.rs` `pub const REMOVE_ACTIVE_PROJECT: &str = "Switch to
  another project first";` and `pub fn remove_project_refusal(key: &str, active: Option<&str>) ->
  Option<String>`, returning `Some(REMOVE_ACTIVE_PROJECT.to_string())` when `active == Some(key)`. The
  wording is today's UI text, so no user-visible text changes.
- Error kind: `BackendError::Invalid(message)`. Check order in both adapters: unknown key first
  (`NotFound`, as now), then the rule, then the write.
- Live adapter (`real/surface/projects.rs:95`): after `State::require(&user, &key)?`, evaluate
  `rules::remove_project_refusal(&key, user.active.as_deref())` and return `Invalid`. Delete the now
  unreachable `was_active` bookkeeping and the conditional `emit_project_reseed` (keep
  `emit_projects_reordered` and the unconditional `ProjectsChanged`). The data-layer function
  `keitora_tasks::remove_project_from_registry_at` keeps clearing `active` when it matches; that is
  registry behaviour and is not changed here.
- Demo adapter (`keitora-demo/src/mock/mod.rs:1078`, `remove`): after `idx_by_key`, apply the same
  function against `self.active`; delete the `if self.active == key` block that clears the active
  project and pushes the three events.
- Views read the rule instead of owning it: `rail/menus.rs:193` computes `disabled` from
  `remove_project_refusal(key, active)`; `rail/mod.rs:1647-1665` drops its `if active` arm (the rule
  and the disabled row make it unreachable, and a refused call surfaces as a failure toast through the
  fold); `settings/user.rs:85-96` uses the same function for `disabled` and the title (the title keeps
  "Remove from registry" when allowed).
- Contract: replace `remove_of_the_active_project_clears_it` with `remove_refuses_the_active_project`
  (asserts `BackendError::Invalid` carrying `REMOVE_ACTIVE_PROJECT`, the key list unchanged, the active
  project unchanged, no events), and update the macro entry at `contract/projects.rs:386-388`. Keep
  `remove_drops_a_project` and `remove_refuses_an_unknown_key`. Add a unit test for the function beside
  the other rules tests in `rules.rs`.

**D9. Scope of the remaining direct calls.**
- In: settings form, deps controller, board inspector (get, delete, claim, done, unclaim), task form
  (new, update). These are the four the proposal names, and each drifts or duplicates logic today.
- Out, with reasons: `pane_overlay_store.rs` is the transfer phase machine and its effect interpreter,
  which the parent plan defers as one piece (its calls are the effects, not intents); moving a few of
  them would split one interpreter. `diff/mod.rs` owns a watch lease, revision polling and cached
  summaries; its calls are reads and a watch, and nothing in its results folds into the shared model.
  `dialog/agent_update.rs` and `settings/agents.rs` are modal flows with their own phase state that
  never touch the model. `dialog/{add_project,create_worktree,worktree_picker}.rs` are the same kind of
  modal. None of these is trivially aligned with the model move, and none has a shipped drift, so they
  stay as they are and are listed under Out of scope.

**D10. The board's rules derive from the store's rules.**
- Dependency change: in `keitora-surfaces/Cargo.toml`, make `keitora-tasks` a normal dependency (drop
  `optional = true`; the `contract` feature becomes `contract = []`). It is a leaf crate the app
  already links through `keitora-live`, and `docs/architecture.md` §2 already draws
  `keitora-surfaces -> keitora-tasks`. The app then reaches the rules through Surfaces and gains no
  direct `keitora-tasks` dependency.
- In `keitora-surfaces/src/tasks.rs` add `impl TaskWithDeps { pub fn reserve_refusal(&self, worktree:
  &str) -> Option<String>; pub fn release_refusal(&self) -> Option<String> }`, each a one-line call to
  `keitora_tasks::rules::{reserve_refusal, release_refusal}` with the fields the Demo spreads by hand
  today (`id`, `status.as_str()`, `assigned_to.as_deref()`, `blocked_by`). The Demo's own helper
  (`mock/mod.rs:1905-1913`) calls the method, so the board, the Demo and the store share one call
  shape.
- `decide_lane` keeps its signature and its session-state mapping (idle dispatches, busy or waiting
  queues, offline is invalid) and replaces the status, assigned and blocked checks with
  `card.reserve_refusal(lane_key).is_some()` meaning `Invalid`. For the Open lane it returns `Release`
  when `card.assigned_to.is_some() && card.release_refusal().is_none()`, else `Invalid`. The leading
  `status.is_terminal()` check is dropped because both rules already refuse done and cancelled.
- Behaviour changes, deliberate: (1) an open card assigned to this very worktree is no longer `Invalid`
  on that lane; it is `Dispatch` or `Queue` by session state, and the backend answers an idempotent
  no-op (`ALREADY_DISPATCHED`), which the board already classifies as `Noop`. (2) A `backlog` card
  assigned to a worktree is no longer offered "Release" (the backend refuses it). The "Dispatch to..."
  menu keeps hiding the card's own worktree (the filter in `dispatch_menu_targets`, `:279`): that is a
  presentation choice, not a rule.
- Update the module doc (`dispatch_menu.rs:6-8`) and the `enabled` field comment (`:237`).

**D11. Notification ordering is a contract.** One handler per subscriber, processing slices in
today's fixed order: badge, attention, focus, landed select, (RailView's reveal and group props),
board, drive, health, deps, daemon, recovery. `RailView` subscribes to the model before any other view
(it is created first in boot), so group props and reveal run before `FocusShell` reads them, as `sync`
ordered them. `select_lane` keeps emitting `LaneSelected` **before** it routes the selection
(`rail/mod.rs:1329-1334`: the stage must leave the grid for Focus before it hears the new selection).

Banners: `keitora-app/src/banners/` follows the Keitora handle's event stream and never reads the
rail or the store, so W3 leaves it unchanged. The proposal's diagram listed Banners as an App model
subscriber; that was wrong.

## 4. Change list

Each step compiles and keeps the tests of the crates it touches green. Commit subjects are
Conventional Commits with no identifiers, ending with the `Co-Authored-By` trailer the session
configures. Commit boundaries are suggestions in the order to do them.

**Step 0. Gate and re-verify.** Confirm #242 is on `main`; rebase. Re-run the greps in section 2 and
keep corrected line numbers in your notes. Re-read `store.rs` (`Changes`, `focus_target`,
`derive_attention`), `rail/mod.rs` `sync`, and `real/surface/projects.rs`. Record baseline counts:
`cargo test -p keitora-app`, `cargo test -p keitora-surfaces --features contract`,
`cargo test -p keitora-live`, `cargo test -p keitora-demo`. Stop and report if the `RailEvent`
variants, the `Changes` struct or the intents moved in ways this plan does not describe.

**Step 1. Seam rule for the active project (no GPUI).** `rules.rs`: constant, function and unit tests
(D8). Live `remove_project`: apply the rule, delete the `was_active` branch. Demo `remove`: apply the
rule, delete the clearing block. Contract case replaced and macro entry updated. Fix every test that
removes the active project, found with `grep -rn 'remove_project("' crates`:
`keitora-demo/src/mock/tests.rs:459-470` (rewrite as: the active removal is refused, a non-active
removal works, a missing key is `NotFound`; for the "no active project" assertions use a world built
with `with_active(None)`), `keitora-demo/src/mock/settings_tests.rs:85` (use
`World::standard().with_active(None)` or switch the active project first),
`keitora-live/src/real/tests.rs:2484,2543` (remove a non-active project; for the registry-root test
pick a second project and assert its folder stays), `keitora-live/src/sessions/tests.rs:3124` (same).
`store.rs:3370` (`other-proj`) and the `shared-tools` callers are fine. Subject:
`fix(projects): refuse removing the active project at the seam`.

**Step 2. Views read the rule.** `rail/menus.rs`, `rail/mod.rs` `pick_project_item`,
`settings/user.rs`. Existing tests for the disabled row and button stay (text is unchanged). Subject:
`refactor(rail): read the active-project rule instead of copying it`.

**Step 3. Board decisions derive from the store's rules.** `keitora-surfaces` Cargo change,
`TaskWithDeps::{reserve_refusal, release_refusal}`, Demo helper updated, `decide_lane` rewritten
(D10), docs and comments updated. Tests in section 5. Subject:
`fix(board): derive drop and menu decisions from the task rules`.

**Step 4. Model skeleton, store ownership moves, relays still forwarded.** Add `model.rs` with
`AppModel` (D1) and `ModelEvent` (D5), and move the store, controller, pump, poll, `loaded`, dispatch
and settle, apply, and the lane and intent methods per the D1 map. Add `Slices`, `Emitted` and
`take_slices` to `store.rs` (D4) with plain tests. `RailView::new(model, opts, cx)` subscribes to the
model and, **temporarily**, re-emits the old 15 `RailEvent` variants from `ModelEvent`s so no other
view changes yet. Boot builds the model (D2); the three test rigs build it. `RailView::store()`
becomes `store(&self, cx: &App)` delegating to the model so the test diff stays mechanical. Subject:
`refactor(app): move the rail store, controller and intents into an app model`.

**Step 5. Move readers one slice at a time.** Each is its own commit and deletes the relay it
replaces and the matching `last_*` field:
- 5a Board: `BoardView::new(model, ...)`, `slices.board`; delete `RailEvent::Board`, `last_board`.
- 5b Health and Daemon: `settings/health.rs`, `settings/daemon.rs`, `settings/mod.rs:124`,
  `settings/form.rs` rail field; delete `RailEvent::{Health, Daemon}`, `last_daemon`.
- 5c Deps: `DepsController::new(model, ...)`; `FocusShell` forwards `RailEvent::DepsAction` to it;
  delete `RailEvent::Deps` and the controller's rail subscription.
- 5d Focus, Drive, Recovery, Badge: `FocusShell::new(model, rail, ...)` handles `Changed` in one
  handler in the D11 order; delete `RailEvent::{Focus, Drive, Recovery, Badge}`, `last_focus`,
  `last_drive`, `last_recovery`, `last_badge`; the `focus/mod.rs` store reads from section 2.2 move to
  `model.read(cx).store()`.
- 5e Navigation and attention: `ModelEvent::{LaneSelected, OpenDiff, Attention}` consumed directly by
  `FocusShell` and the root-rail host; delete the remaining relay variants. `shell/notify.rs`,
  `focus/probe.rs`, `demo.rs` and `boot.rs:857` switch to the model. `group.rs` hooks gain the model
  handle for `project_menu` and `worktree_menu`. After 5e, `rail.read(cx).store()` has no caller and
  `RailView::store()` is deleted.
Subjects: `refactor(app): subscribe the <view> to the app model`.

**Step 6. Viewing in the model (D6).** Move `View` to the model module, delete `ShellView` and the
`From` impl, add `set_view` and `set_window_active`, delete `push_viewing` and `RailView::set_viewing`,
add `FocusShell::view(cx)` and replace the 34 reads. Document `target`'s role. Subject:
`refactor(app): hold what the user is viewing in the app model only`.

**Step 7. Attention suppression in the store (D6).** Add `AttentionNews::suppressed`, compute it in
`derive_attention`, reduce `FocusShell::attention` to routing, unify the root-rail host. Plain tests
in section 5. Subject: `refactor(attention): decide suppression in the store`.

**Step 8. One remove-project intent.** Make `dispatch` return the oneshot receiver; route
`settings/form.rs::remove` through it; drop the duplicate toast. Add a plain store test and a window
test (section 5). Subject: `fix(settings): remove a project through the rail intent`.

**Step 9. Board inspector and task form intents.** `board/task_calls.rs`, `BoardController::call`;
`InspectorView` and `task_form::Form` constructors take a `BoardController`; `BoardView` passes it
(`board/mod.rs:199-202,533`, `inspector.rs:224`). Subject:
`refactor(board): run inspector and task form calls as intents`.

**Step 10. Settings intents.** `settings/controller.rs`, `settings/intents.rs`; `form.rs` calls the
controller and applies `SettingsFolded`. Subject: `refactor(settings): run saves and reads as intents`.

**Step 11. Deps intents.** `DepsIntent`, controller and fold in `deps_ctl.rs` and `deps_intents.rs`.
Subject: `refactor(deps): run doctor, install and pin calls as intents`.

**Step 12. Docs.** `GLOSSARY.md`: add **App model** and **Intent** (D3). `docs/architecture.md`: add a
short "The app model" subsection after §3 (what it owns, the four events, "views never call a Surface;
they dispatch an intent", and the exceptions in D9), and update the §10 "Add a view" bullet to say
"subscribe to the App model and add an intent for anything that calls a Surface". Subject:
`docs(architecture): describe the app model and intents`.

## 5. Tests

Principle: behaviour moves to plain store and fold tests; window tests stay only for wiring.

New plain tests (no window):
- `store.rs`: `take_slices` reports each slice only on a real change (the equality guards moved from
  `rail/mod.rs`: an unchanged focus target gives no `focus`; a daemon change gives `daemon`; a restart
  watch flip gives `daemon`; unchanged drive facts give no `drive`); a no-op fold gives all false.
- `store.rs` and `rail/attention.rs`: news carries `suppressed`: true for the selected worktree while
  the window is focused in Focus and Grid, false in Board, false when the window is not focused, false
  for another worktree; a background item is never suppressed. The existing `set_viewing`
  acknowledgement tests (among the 68 store tests) stay, ported from `ShellView` to `View`.
- `store/intents.rs`: `RemoveProject` success forgets the expanded entry and toasts once; failure
  leaves the entry (`rail_controller_tests.rs:407,422` stay).
- `keitora-surfaces/src/rules.rs`: `remove_project_refusal` for active, other, none.
- Contract: `remove_refuses_the_active_project` runs unchanged against the Demo and the live adapter
  over a Test home (`keitora-live` lib tests and `tests/live_canary.rs`).
- `board/dispatch_menu.rs`, the central proof of D10, named
  `an_open_card_reserved_to_this_worktree_is_allowed_there`: a card `Open` with
  `assigned_to == Some("a")` and sessions `a: Idle` gives `decide_lane(&c, "a", true, &s) ==
  Decision::Dispatch`; with `a: Busy` it gives `Queue`; the same card on lane `b` is `Invalid`. Also a
  table test that for every combination of status (5), assigned (none, same, other) and blocked (no,
  yes), `decide_lane` is `Invalid` exactly when `card.reserve_refusal(lane).is_some()` or the session
  is offline (so the board can never again disagree with `reserve_refusal`); a backlog assigned card
  is `Invalid` on the Open lane, and an open assigned card is `Release` there. Flip the existing
  `dropping_on_its_own_lane_is_invalid` to the new expectation and rename it.
- `keitora-surfaces`: unit tests that `TaskWithDeps::{reserve_refusal, release_refusal}` match the free
  functions; the Demo's dispatch tests keep passing unchanged.
- `board/task_calls.rs`: fold tests per call: success reloads; a delete of the still-selected task
  deselects; a failed delete of a task no longer selected is silent; a failed call returns the
  message; a successful create or update closes the form; `Get` carries the detail, or keeps the old
  one on error.
- `settings/intents.rs`: success toast text per save, failure toast, reseed target per intent
  (`Seed::Project`, `Seed::User`, `Seed::Project` for commit), busy flag per intent, autonomy applied
  only on success.
- `deps_intents.rs`: write-back on Recheck and SetHerdrBin success, a quiet recheck drops its failure,
  each failure prefix, details returns the clipboard text.

Window tests that move or change:
- `rail/tests.rs:407-424` and `:2314` assert `RailEvent::Health` and `RailEvent::Board` counts: replace
  with the plain `take_slices` tests above plus one window test that subscribes to the **model** and
  sees one `Changed` per fold. Delete the relay assertions.
- `rail/tests.rs:1939` (`OpenDiff`) subscribes to the model; `:2247-2293` (`TogglePerf`, `OpenHelp`,
  `OpenSettings`) and `:2403` (`DepsAction`) keep subscribing to the rail.
- Every test that reads `r.rail.read(cx).store()` (about 20, in `board/interaction_tests.rs`,
  `board/shell_rail_tests.rs`, `board/tests.rs`, `focus/tests/*`) changes mechanically to
  `r.model.read(cx).store()`; the rigs expose `model`.
- `board/dispatch_menu.rs` tests at `:436-471` that encode the old rule (own lane, active card on own
  lane) change as in D10; the others stay.
- `focus/tests/settings_form.rs:315` (the remove action recorded by the Demo) still passes; add a case
  that removing through Settings leaves no stale expanded key in the rail state file (the shipped
  drift), using an in-memory `StateFile`.
- The Demo tests listed in step 1.

Screenshots (harness over the Demo world, never the live app): run `keitora-harness screenshot OUT
--view rail`, `--view board` (with its existing dispatch or drag demo flags) and `--view focus
--settings-demo providers` and `--settings-demo daemon` before step 4 and again after step 11, in
light and dark (`--theme`), and compare. They must be identical, because no visible text or layout
changes (the removed-active-project row keeps its text).

## 6. Validation

Per step: `cargo fmt`, `cargo clippy --workspace --all-targets` clean, and the tests of the crates the
step touches (`-p keitora-app`, `-p keitora-surfaces --features contract`, `-p keitora-demo`,
`-p keitora-live`). Before pushing the W3 commit group: `cargo test --workspace` and `yarn test`
(AGENTS.md). CI is Linux-only, so read the Windows-gated paths you touch (`boot.rs`, `shell/badge`)
rather than assuming them.

Greps that must hold at the end:
- `grep -rn "rail.read(cx).store()" crates/keitora-app/src` returns nothing.
- `grep -rn "RailEvent::" crates/keitora-app/src` shows only `TogglePerf`, `OpenHelp`, `OpenSettings`,
  `DepsAction`.
- `grep -n "last_focus\|last_board\|last_drive\|last_badge\|last_daemon\|last_recovery"
  crates/keitora-app/src/rail/mod.rs` returns nothing.
- `grep -rn "ShellView" crates` returns nothing.
- A grep of `crates/keitora-app/src` for the Surface methods of section 2.5's in-scope rows
  (`task_get`, `task_delete`, `task_new`, `task_update`, `task_done`, `task_unclaim`, `task_claim`,
  `deps_doctor`, `deps_install`, `deps_recheck`, `deps_set_herdr_bin`, `deps_details`,
  `deps_snooze_upgrade`, `save_project_settings`, `save_user_settings`,
  `commit_settings_to_project`, `set_skip_permissions`, `get_settings`, `remove_project`) lists only
  the controllers (`rail_controller.rs`, `board/controller.rs`, `settings/controller.rs`, the deps
  controller) and test code.
- `git grep -nE '#[0-9]{3,4}' -- <changed files>` and `git log -1 --format=%B | grep -E '#[0-9]'` are
  empty (AGENTS.md), and fixtures use only placeholder names.

Manual, on a Test home through the harness (never against the user's real home or the user's running
Keitora or herdr; stop anything you start by PID only): add two projects, expand both, remove the
non-active one from Settings and confirm the rail's saved expanded list no longer names it; confirm
the active project's Remove is disabled in the project menu and in Settings.

## 7. Risks

- **Notification ordering (main risk).** Replacing eager relays with one `Changed` event changes who
  hears what and when. Mitigations: D11's fixed handler order, `RailView` subscribing first,
  `LaneSelected` before routing, and keeping `FocusShell`'s whole reaction in one handler rather than
  one subscription per slice. The launch, drive, recovery and attention window tests
  (`focus/tests/{recovery_panes,daemon_updates,pane_overlays,launch_failure}.rs` and the rail
  attention tests) are the net; run them after every step 5 commit, not only at the end. Re-entrancy:
  a handler that updates the model (for example `refresh` calling a model method) must do it outside
  the event delivery of the same fold, as `FocusShell` does with the rail today.
- **Precise notification.** If the model called `cx.notify()` per fold, every observer would re-render
  on every poll tick (the activity poll runs every 2.5 s). Keep D4's rule that the model only emits
  events and views notify themselves. The `dock_renders` tests exist, and the perf baselines
  (`pwsh scripts/perf.ps1`, only on a quiet machine) are the check if render counts move.
- **Active project race.** The live rule reads `user.active` at call time; a switch racing a remove
  gets a clear `Invalid` instead of a silent reseed. Nothing in the app sends the call for the active
  project (both views disable it first), so no user flow changes.
- **Board behaviour change.** Dropping an open card on its own worktree now dispatches (a no-op reply)
  instead of showing the invalid chip. That is the backend's behaviour and what the Demo already
  models; say so in the PR description.
- **Cargo change.** Making `keitora-tasks` a non-optional dependency of `keitora-surfaces` must not
  create a cycle (tasks does not depend on surfaces) and adds no new link (the app already links tasks
  through live). Verify with `cargo tree -p keitora-surfaces`.
- **Mechanical size.** About 60 test sites change from `rail` to `model` reads; do them in the step
  that makes them necessary, not in a final sweep, so each step stays reviewable.
- **Conflicts with sibling workstreams.** W2 removes gates in `keitora-live/src/sessions/tests.rs` and
  `real/tests.rs`, which step 1 also edits (the `remove_project` tests). W2 lands first in the commit
  order; rebase W3 over it and re-apply step 1's test edits to the ungated files. W1 changes how
  `registry_view` resolves projects; step 1 touches `projects.rs` in the same module, so re-read it
  after W1 and keep the rule call independent of how the registry is resolved.

## 8. Out of scope

- Decomposing `FocusShell` and `TerminalPane`, including replacing `FocusShell.target` and moving its
  decisions into the model. This change only removes the store from `RailView` and the second copy of
  "viewing"; the decomposition is the follow-up the parent plan files.
- The transfer effect interpreter and its handoff policy (`pane_overlay_store.rs`), and the other
  direct callers in D9 (diff, agent updates, the modal dialogs).
- Renaming `RailStore` (D3), merging the inspector's claim with the board card's claim (D7), and any
  change to `BoardStore`.
- Any change to the Surfaces' traits or events beyond the new seam rule, and to the registry's own
  clear-active-on-remove behaviour in `keitora-tasks`.

## 9. Cross-references

- **01 (W1, Run settings).** Touches `keitora-live/src/registry_view.rs` and the registry resolution
  that `remove_project` reads through `State`. Step 1 here changes the body of `remove_project` only
  after the `require` call; re-read it after W1. W1's removal of the unused process-registry twins does
  not touch `remove_project_at`, which the live adapter keeps.
- **02 (W2, lifecycle tests).** Edits gates in `keitora-live/src/sessions/tests.rs` and
  `real/tests.rs`, where step 1 changes three `remove_project("proj")` tests. `contract/projects.rs` is
  not gated by W2's `launches` change, so the new refusal case runs on Linux CI against both worlds
  from the day it lands.
- **04 (W4, hook recorder).** No overlap (`keitora-tasks` status and drive stores, `keitora-cli`,
  `keitora-fake-agents`). The only shared crate is `keitora-tasks`, where W3 adds no code.
- **Parent.** F3 and W3 are in `plans/0263-post-cutover-architecture.md`. This document refines R3
  (board rule copy folded in) and R4 (seam rule), and corrects two claims there: the `RailEvent` count
  is 15 with 6 genuine UI or navigation events, and the existing Projects contract case asserts the
  opposite of the new rule and must be replaced, not only supplemented.
