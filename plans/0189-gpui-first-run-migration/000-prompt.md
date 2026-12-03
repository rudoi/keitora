# 0189 — implementation entry point

Proposal: `plans/0189-gpui-first-run-migration.md`. Branch `llm/andrew/keitora/0189-gpui-first-run-migration`.
Sequential: each stage is tested before the next. New logic ships with `#[cfg(test)]` coverage in the
same commit; tests use temp folders only and never the real home, herdr or webview profile.

1. `001-backend-sources.md` — backend-real readers: resume import, webview prefs, herdr probe.
2. `002-backend-hooks.md` — the hook rewrite over every registered worktree, through `Home::hook_policy`.
3. `003-app-first-run.md` — the app's first-run module, marker, log, permissions, the `main` wiring and
   the end-to-end tests (preview no-op, main-identity active).
