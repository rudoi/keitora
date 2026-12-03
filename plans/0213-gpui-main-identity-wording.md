# 0213 — Main-identity wording

Under `main-identity`, nothing the user sees should say "Keitora Preview" or call the app "the
preview". The preview build's text stays byte-for-byte the same.

## Mechanism

`keitora_ui_model::brand`, a new module in the lowest crate shared by the app, the backends and
the updater:

- **`APP_NAME`** is "Keitora Preview" or "Keitora". **`THE_APP`** is "the preview" or "Keitora".
- **`pick(preview, main)`** chooses a text by identity. It is a `const fn` that panics if the `main`
  text contains "preview" in any case, so every routed constant is checked at compile time in
  *both* builds.
- **The names** come from the identity tables the app, its `build.rs` and the bundle already
  share (`gpui/app/src/shell/brand.rs`, included by path).
- **The feature:** `keitora-ui-model` gains a `main-identity` feature, and the app's
  `main-identity` turns it on. An app test holds the app's identity and the text's identity
  equal.

## Changed (identity-aware now)

| Where | Text |
|---|---|
| `app/cli.rs` | `--help` about line: the main-defaults change's `ABOUT` already picks by identity; a test holds it |
| `model/deps.rs` | the bundled-server mismatch card ("this Keitora Preview needs … Reinstall Keitora Preview.") |
| `updater/lib.rs` | `NotInstalled` and `Location` errors (the update banner) |
| `updater/install.rs` | "another Keitora Preview is using the updates folder" |
| `backend-real/cli_notice.rs` | the link-the-CLI toast ("shipped with Keitora Preview?") |
| `backend-real/flows/drive_serve.rs` | `NO_SWAP`, and a restart's refusal (`LEFTOVER`) |
| `backend-real/flows/drive_live.rs` | the real-projects drive refusals `NO_RELAUNCH`, `NO_ANTIGRAVITY`, and the wait for an agent (`OWN_SHELL`: "preview shell" / "shell") |
| `backend-real/health.rs` | `NOT_REPAIRED_READ_ONLY`, `_NO_SERVE`, `_CLI` |
| `backend-real/hooks.rs` | `FILL_NOTHING`, `FILL_NOT_SHOWN` |
| `backend-real/launch.rs` | `NO_DATA_DIR` |
| `app/board/inspector.rs` | `READ_ONLY_NOTE` |
| `backend-real/real.rs` | `LIVE_SETUP_NEEDS_SIGNOFF` |
| `backend-real/tasks.rs` | `LIVE_TASKS_REFUSAL` |
| `backend-real/real.rs` | `LIVE_REGISTRY_READ_ONLY` |
| `backend-real/setup.rs` | `LIVE_REMOVAL` |
| `backend-real/sessions/pane_io.rs` | the paste refusal (sandbox, or an agent with the permission to drive) |
| `backend-real/status.rs` | the writer version (`<v>-preview` → the main identity's version as is) |
| `bundle/release.rs` | the `.sig` untrusted comment ("signature from the Keitora Preview release") |

The three permission refusals (`READ_ONLY_NOTE`, `LIVE_SETUP_NEEDS_SIGNOFF`,
`LIVE_TASKS_REFUSAL`) quote the preview's Settings switches in the preview. The main build has
no such switch, so there they name the routes that carry the permission: the installed app, or
`KEITORA_GPUI_LIVE_TASKS` / `KEITORA_GPUI_LIVE_EDIT` for a `--live` run.

The window title, taskbar group, AUMID, exe version resource and installer strings already came
from `brand` (`set_app_identity`, `build.rs`, `PRODUCTNAME`). A new bundle test renders the main
installer and checks that it never says "preview".

## Kept on purpose

- **The Settings page "Preview"** (`app/settings/preview.rs`): its title, the "Use my real
  projects", "Let the preview edit …", "Launch agents on live lanes" and "Let the preview drive
  agents" switches, notes and confirmations. The section exists only in the preview build (the
  main build turns every real-data feature on with no switch), so its text is never shown under
  `main-identity`.
- **`launch.rs`'s sign-off refusal** keeps the main-defaults change's wording, which names both
  builds in one sentence ("for the preview, with "Use my real projects" on in Settings"). It
  is shown only to a `--live` run without the sign-off; splitting it by identity is a follow-up.
- **`drive_live.rs` `APP_RUNNING`** ("your Keitora app is running: …") never says preview; who
  serves drives while another Keitora runs is part of that same mode.
- **Identifiers, paths and test fixtures**: `com.keitora.gpui-preview`, `KeitoraPreview_…`,
  `preview.json`, the `settings-preview*` ids, and the `Channel::Preview` / `Identity::Preview`
  enums. None of them is user text.
- **Doc comments** that describe the preview.

## Tests

- `model::brand`: the names per identity, the case-insensitive check, and that `pick` refuses a
  main text that says preview.
- **Per crate, under both identities.** Each of these collects its user-facing texts and asserts
  that the preview says "preview" and the main identity never does:
  - `backend-real::wording_tests`
  - the updater's banner errors
  - the app's `--help`
  - the bundle's rendered main installer and its `.sig` comment
- **Main-identity runs:** the app's filtered test run with `--features main-identity`, and the
  model, updater and backend subsets with `--features keitora-ui-model/main-identity`.

## Docs

The packaging README notes that taskbar pins to `keitora-app.exe` break after the cutover, and
that re-pinning fixes them. ADR 0002's cutover section and the 0188 plan point to that note.
