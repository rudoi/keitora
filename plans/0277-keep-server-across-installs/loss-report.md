# 0277 loss report

Compared: original `2511b3e3`, refined `b48087c4`, final `1b16b651` (working tree).

## Preserved

- Goal items 1-4 (matching build keeps server and `herdr\`; changed build stops; inputs drift offers restart; sidecar-less installer cannot touch the server).
- Build fingerprint shipped in `herdr\`; hashes taken before signing.
- NSIS same-build check with file-existence check; content trusted by name (Risks).
- Changed build stops first; uninstaller unchanged.
- macOS checks staged fingerprint before stopping; Windows app stops nothing.
- Missing `inputs` counts as no drift; per-pane values excluded.
- Out of scope: option B, release-metadata banner, `reload_config`, exit code 2 follow-up.
- No fork change, no pin bump; Fracture skipped, Singletonize kept, light Loss check.
- Risks: first upgrade restarts once; drift false positives; no-record Windows case.
- Tests and `packaging/README.md` updates.

## Modified

- Fingerprint is a canonical text with a two-line file (justified: specified in detail).
- Only keitora-bundle computes it; the app reads the file (justified: no shared crate).
- Installer is a rendered per-bundle template, not NSIS defines (justified: cargo-packager has no template data).
- Launch record is a separate `server-launch.json`, not an extended start record (justified: Mac-only, ownership-bearing, pinned by tests).
- Windows with no record now compares the reported version. The original said unknown means same build. Justified as a safety net, but it weakens "an upgrade changes nothing".
- macOS adoption uses a record pre-check instead of `same_image` (justified: Checked, Singletonize 1).
- Windows "app closed" assumption is no longer listed. Ordering implies it; not verified.
- macOS re-exec risk: the "reads resources beside it" clause is not addressed separately.
- Banner Restart goes through the shell and `restart_daemon` with confirm (justified: Singletonize 3).
- `release.yml` `-NoSidecar` for unhosted CI added (justified: Refine log).

## Intentionally dropped

- Banner conditional on `restarts_terminals`; now always "may restart" (Refine 1).
- Shared fingerprint function in keitora-core (Refine log).
- Inherited remove list and XDG/SHELL/PATH from the inputs digest (Refine log).
- Open questions 1-3 (answered in Refine log).

## Unintentionally dropped

- Risk: "Windows file locks on a changed build are unchanged from today: the stop runs first." No risk entry; only ordering in §2 covers it.
- Rationale: "The ConPTY files are Microsoft-signed and never re-signed, so they're covered as they ship." Absent.

## User decisions

1. Windows and macOS in scope: OK.
2. Inputs drift keeps server, offers restart, no forced restart: OK (§5).
3. Sidecar-less needs `--no-sidecar`; installer leaves `herdr\` and server untouched: OK (§2, §6).
4. "May restart" on both platforms; no `reload_config`: OK.
5. Option B out of scope: OK.

Commit: see below.
