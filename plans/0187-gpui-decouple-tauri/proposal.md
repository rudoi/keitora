# 0187 — The GPUI build stops reading src-tauri

Task #187, a cutover item: the GPUI app must build once src-tauri is gone.
- Branch: `llm/andrew/keitora/0187-gpui-decouple-tauri`, from `gpui-poc` `01c702cc`.
- **Left alone:** `signoff.rs`, `launch.rs` and `settings/preview.rs`, where #179 is landing.

## What the GPUI build reads from src-tauri today

- **Icons:**
  - `gpui/app/build.rs` embeds `src-tauri/icons/icon.ico` in the exe.
  - `gpui/bundle/src/plan.rs` (`Paths::icons`) packs `32x32.png`, `128x128.png`, `128x128@2x.png`,
    `icon.icns` and `icon.ico` from `src-tauri/icons`.
- **The updater public key:** `gpui/updater/src/verify.rs` holds `TAURI_PUBLIC_KEY`, copied by hand from
  `src-tauri/tauri.conf.json` (`plugins.updater.pubkey`).
- **The key scripts:**
  - `scripts/cli.ts` reads the key from `tauri.conf.json`;
  - `check-updater-sig.ts` checks a signature against it;
  - `updater-signing-key.sh` rotates the key, but writes only `tauri.conf.json`.

## Design

- **Icons:**
  - The five files GPUI uses are copied into `gpui/icons/`.
  - `build.rs` and `Paths::icons` read them there, and the bundle test asserts that path.
  - src-tauri keeps its own icons, unchanged. The two sets can diverge later if the preview gets its
    own icon.
- **One key source:** `gpui/updater/updater-key.pub` holds the base64 public key, one line.
  - `verify.rs` embeds it with `include_str!` (`PUBLIC_KEY`, trimmed), replacing the copied constant.
  - A test asserts it equals `tauri.conf.json`'s `pubkey` while that file exists, so the two apps
    can't drift during the one-release coexistence (ADR-0002: the cutover manifest must verify for
    installed Tauri builds).
- **The scripts:**
  - `cli.ts` gains `committedGpuiUpdaterPubkey()`.
  - `check-updater-sig.ts` checks the signature against the Tauri key, as today, and also fails when
    the GPUI key differs.
  - `updater-signing-key.sh` writes the new key to both files, and verifies against both.
  - The release-lib tests cover the GPUI key read.
- **src-tauri is unchanged.**

## Tests

- **Updater:** the embedded key decodes; it equals the Tauri key while both exist.
- **Bundle:** the icon paths are under `gpui/icons`, and the files exist.
- **Scripts:** the GPUI key read (vitest, in `scripts/release.lib.test.ts` or a sibling).

## Revisions after refine (binding)

A fact-check and adversarial review (sonnet) confirmed that the three `src-tauri` reads above are all
there are in the GPUI build, bundle, release and CI. Taken:
- **R1. The path filter:** `gpui-release.yml`'s pull-request paths gain `gpui/icons/**`, so an
  icon-only change still builds the bundles. `gpui/updater/**` already covers the key file.
- **R2. The key:** `verify.rs` reads `include_str!("../updater-key.pub")` through `public_key()`,
  trimmed (`.trim()` isn't const).
  - The drift test fails when `tauri.conf.json` exists and its key differs or is empty. With the file
    gone, it skips explicitly. It goes at cutover.
  - The docs that name `tauri.conf.json` as the key's source are reworded to name both files:
    `verify.rs`, `gpui/packaging/README.md`, `CONTRIBUTING.md` and the `release.lib.ts` message.
- **R3. The scripts:**
  - **`check-updater-sig.ts`** checks against the GPUI file, the primary source, plus a temporary
    equality check with `tauri.conf.json`. Cutover only deletes that branch.
  - **`committedGpuiUpdaterPubkey()`** trims, and rejects an empty key.
  - **`updater-signing-key.sh`** validates both targets before writing either, then writes both (the
    key file with a trailing newline).
- **R4. Out of scope, reported:**
  - **Two GPUI includes of the React app's files:** `gpui/app/src/focus/topbar.rs` includes
    `src/assets/keitora-mark.png` in a test, and `gpui/app/src/theme.rs` includes `src/themes.css` in
    the build. They aren't `src-tauri`, but they go with the React app at Tauri removal.
  - **Removing `src-tauri` from the workspace** (`Cargo.toml`, `Cargo.lock`), for Tauri removal.

## Quality pass

- **`/code-review high`:** no blocking finding. One pre-existing gap and seven nits, all taken.
  - **The key script** backs both key files up first, and restores them if anything fails before the
    secrets upload. A failed second write, or a failed upload, can no longer leave the repo trusting
    a key whose private half was deleted, or leave the two files apart.
  - **The docs:** CONTRIBUTING's whole "Updater signing" section now names both files. The signature
    mismatch message names "the committed updater key", not `tauri.conf.json`, and so does
    `release.yml`'s header.
  - **The path filter:** `release.yml`'s pull-request paths include `gpui/updater/updater-key.pub`.
  - **A byte-order mark:** `public_key()` drops one, as the scripts' JS reader does, so both read the
    same file the same way.
  - **The drift test** skips only when `src-tauri/` is gone. A wrong path, or an unreadable config,
    fails it.
  - **The icon test** compares paths under the repo's own `gpui/icons`, not a substring of the
    checkout's path.
- **`/simplify`:** a self-review, since the new code is about 60 lines: two path edits, a key
  function and its test, a script branch, and a reader with tests. Nothing to simplify.

## Land prep

- On `gpui-poc` `01c702cc`; the trunk didn't move, so no rebase was needed.
- Every commit builds on its own.
- **Validation passed:**
  - fmt and the three clippy runs;
  - `cargo test --workspace`: 7048 passed, 0 failed, 17 ignored;
  - bins with the features: 1372 passed;
  - `yarn test`: 1482 passed, including the new key-reader cases;
  - the macOS and Linux cross-checks with clippy.
- **Not run here:** the key rotation script. It needs macOS (`pbcopy`) and real secrets; it is
  syntax-checked, and its logic is covered through `check-updater-sig.ts` and the reader tests.
