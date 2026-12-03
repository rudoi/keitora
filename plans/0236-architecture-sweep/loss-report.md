# Loss report: proposal → fractured docs

Compared: `plans/0236-architecture-sweep.md` (D1–D15, R1–R22, W1–W12, Dependencies, Risks, Test
rigor), the user's goals (no app-level sandbox; no `gpui/` folder; Tauri deprecated; fix
isolation-caused gaps incl. #234/#235; one PR against `gpui-cutover`) and the refinement history,
against `00-overview.md` … `11-docs.md`.

- **Preserved:** all ~54 top-level items. The overview carries D, R, Dependencies, Risks and Test
  rigor verbatim; each workstream doc covers its W-section.
- **Modified (justified):** R9 narrowed (X4). R11 `ui_stub` deleted (X13). Contract count corrected
  to 95 generated → 102 (X16). The perf/screenshot features stay declared on `keitora-app` and the
  harness forwards them (08: about 150 cfg gates sit in app views). The model crate is excluded
  from W10b (X6). The fake rename moved to W3 (X10). The harness lib is created in W4 (X9).
  `path_key` helpers survive (X1). Diagnostics are ported before Tauri deletion (X7).
  `session-smoke --sandbox` becomes a home flag first (X11). RunSettings fields extended (X12).
  No `keitora-run` crate (X2). The `--home` server-home mapping (X3). The surfaces → terminal/stream
  dependency (X5). The `dispatch_gate` shape (X8). The installer stops the server before replacing
  herdr (X15). The keitora-tasks env-read count is 20, re-counted in 01 (the source said "about 25").
- **Intentionally dropped:** dead seam methods (R11); obsolete Tauri modules (W11 triage); preview
  and Tauri identity code (D7, W10); sign-offs (D2); frontend and Tauri/macOS CI jobs (D4, W10);
  `resync_interval_for_backend` (dead, 06).
- **Unintentionally dropped:** none. The checker flagged four citations (`core/lib.rs`,
  `backend/tasks.rs` wording rows; the `updater/src/bundle.rs` and patches-README moves; the
  clippy.toml ban count). On review, all four are present in 10, 09 and 02, under symbol names
  rather than the proposal's line cites. The clippy.toml count is 90 (fully classified), superseding
  "about 50".
