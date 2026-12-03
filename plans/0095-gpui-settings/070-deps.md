# 070 — dependencies: controller, section, DepsUpgrade

**Goal.** Deps state owned by the shell, the Dependencies section, the DepsUpgrade dialog with its
inline steps, the rail's deps line wired to it (proposal DepsSection/DepsUpgrade, D6, R1, R8, R11).

**Implementation.**
- `deps_ctl.rs`: `DepsController` entity (shell-owned, C6): snapshot read from the rail's store (one source), results written back through `Update::Deps`,
  progress from `Event::DepsProgress`, doctor rows (reloaded when the run type,
  pin or floor type changes), `install(tier)` (overwrite question → live-session confirm when no
  dialog is open; R1), recheck, clear pin, browse (R11), restart to finish, copy details, the
  DepsUpgrade auto-open on a new prompt key and `forced` open.
- `dialog/deps_upgrade.rs`: `dialog_model` view with `DepsUpgradeStep::{Main, ConfirmRestart,
  ConfirmOverwrite}` inside one frame; Hide/Later (snooze when not hard and not busy), Re-check,
  Copy details, Retry / Try direct download.
- `dialog/file_picker.rs` (or beside `FolderPicker`): `FilePicker` global.
- `settings/deps.rs`: the section from `settings_model`.
- `rail.rs`: the deps line's buttons call the controller instead of `UiStub::Deps`.
- `--dialog-demo deps-upgrade`.

**Tests.** Controller: install paths (overwrite replace/keep/cancel, live-session confirm), progress
line, failure + try direct, auto-open once per prompt, snooze; dialog steps inside one frame (no
queued second dialog); section rows/actions/pin/recheck; rail deps line opens the dialog.

**Commit.** `feat(gpui): dependency setup in settings, the herdr upgrade dialog and the rail's deps line`
