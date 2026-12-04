# 0139: GPUI live home, never write the live registry

**Task:** #139, which blocks #132. **Branch:** `llm/andrew/keitora/0139-live-home-registry-readonly`
from `gpui-poc@bedea7ee`.

## The defect

On `--live-home`, the real backend wrote the user's own registry (`%APPDATA%\keitora\keitora.toml`)
with no guard. The live registry belongs to the user's Keitora, which watches it: a changed active
project switches that app and rewrites its hook files.

The writes came from:
- `set_active_project`, which a lane click in another project calls;
- `reorder_projects`;
- `remove_project`;
- `set_diff_base`.

#132's research found it (`plans/0132-gpui-live-home-terminals/research/live-home.md` §1.1).

## The fix

- **Switching project on live changes the preview's view only.** A `LiveActive` pick is laid
  over every live registry read, and the backend's reads and the settings services share it.
  - The pick stays in memory: every run opens on the user's own active project.
  - It is forgotten, and the rail reseeded, once its project leaves the registry. So it can't
    jump back if the project is registered again.
- **Reorder, remove and set diff base answer `Unavailable` on live.** The settings writes
  already did.
- **One gate.** Every registry write goes through `Home::writable_registry`, or the settings
  `Registry::writable`, and both refuse live data. The herdr pin write checks for itself too,
  rather than relying on the deps service being sandbox-only.
- **Clippy bans.** These are listed in `gpui/backend-real/clippy.toml`, and each allowed call
  site states why it is safe:
  - every registry writer and project `keitora.toml` writer in `keitora-core` and
    `keitora-tasks`: the `_at` registry forms, `UserConfig` `update_at`, `modify_at`, `save_to`
    and the `set_*_at` setters, the `config_edit` setters, the discovery writers, and
    `ProjectConfig::write`/`write_initial`;
  - the process-registry forms were already banned.

## Tests

- **`no_call_writes_a_live_registry`.** On a live-shaped home over a temp registry, with no
  update schedule so nothing touches the machine's agent CLIs:
  - a project switch changes `current_project` and tells the rail;
  - an unknown key is `NotFound`;
  - reorder, remove, set diff base, the update interval and skip permissions are
    `Unavailable`;
  - the herdr pin and skipping an update are refused;
  - the file's bytes are unchanged;
  - then the user's own Keitora removes the picked project: the preview goes back to the
    registry's active project, tells the rail, and leaves only the user's edit on disk.
- **`a_live_pick_lies_over_the_registry_until_its_project_goes`:** the shared pick, as the
  settings services read it.

## Quality pass

`/code-review high` found five issues, all fixed:
- the settings services ignored the pick;
- the test ran the production update schedule;
- the ban list was missing writers;
- the herdr pin relied on its caller being sandbox-only;
- a stale pick never cleared.

The diff is small and adds no abstractions beyond the gate and the pick, so I did the simplify
pass inline rather than through four agents.
