# 004: the live snapshot helper and the vitest exclude

**Goal.** One read-only before/after check for every isolated run (D10–D12), and `yarn test` that is
immune to vendored spike checkouts (D15).

**Prerequisites.** 003. The README already refers to the script.

**Implementation.**
- `scripts/gpui-live-snapshot.ps1`, to the interface in proposal "Exact specifics". It is
  read-only, it never kills anything and it never selects by image name.
- `vite.config.ts`: add `test.exclude = [...configDefaults.exclude, "spikes/**/vendor/**"]`
  (`configDefaults` from `vitest/config`), keeping TypeScript happy (`yarn tsc --noEmit` if the
  config is type-checked).

**Validation.**
- Run the script's `-Out` twice back to back against the real machine (read-only), then
  `-Compare`. It must exit 0, so the live state is stable.
- Run `-Compare` on two hand-edited temp copies:
  - a `KEITORA_HOME` file size change → 1;
  - a new process under `herdr-stock\` → 1;
  - a registry modified-time change with no fixture → 0;
  - the same change with `"proj"` in a temp registry file → 1.

  The registry fixture scan reads from a `registry.path` inside the snapshot, so the test can point
  it at a temp file.
- Run `yarn test`; it passes with the junction present.

**Commit.** `chore(gpui-perf): add a read-only live snapshot check and keep vendored spikes out of vitest`
