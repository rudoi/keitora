# 005 — app wiring

**Goal.** `keitora-gpui --backend real` runs on a sandbox and refuses otherwise.

**Implementation.** cli: `--backend mock|real`, `--sandbox <dir>` / `KEITORA_GPUI_SANDBOX`, `--live-home` (+ `KEITORA_GPUI_LIVE_HOME=signed-off`); real accepts `--terminals mock` only (C2), the perf runs, and `--screenshot` with `--live-home`. main: SystemClock, no mock ticker, the sandbox state file (R6).

**Tests.** cli parse/validation table; the home choice as a pure function.

**Validation.** Screenshots of the rail on the sandbox, dark and light, looked at.

**Commit.** `feat(gpui): run the app on the real backend with --backend real`
