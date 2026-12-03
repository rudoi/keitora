# 0004 — Isolation is Run settings; Keitora has no sandbox mode

**Status:** accepted (2026-12-02). Supersedes the "sandbox home" and live sign-off design that grew
during the GPUI port, and ADR 0005 (backend seam and slices, numbered 0001 until the sweep; now complete).

**Context.** During the GPUI port, the app learned a *sandbox*: a seeded throwaway home in which
every capability was allowed, while live data needed per-capability sign-offs. Sandbox-ness was
decided in about 20 places and branched on in about 105 production sites across six crates. The
production binary seeded git repos, vetted a fake agent by hash, built a synthetic pane profile, and
filtered the registry. Many later bugs and parity tasks existed only to carry a sandbox-only
behaviour over to real projects.

**Decision.**
- Keitora runs on whatever home its **Run settings** name: registry, Keitora home, data folder,
  herdr server, agent CLI discovery. They are resolved once at startup from CLI flags and the
  environment. There is no sandbox mode, no live sign-off, and no capability tier.
- Isolating a run means passing different Run settings. Seeding a **Test home**, putting **Fake
  agents** on its path, and refusing a Test home that overlaps the user's real folders all live in
  test-support code. That code launches Keitora (or builds it in-process) with those settings.
- Fake agents go through the production launch path, including its path checks (where an agent may
  lie and what it may be named). Production vets nothing by hash.
- Test builds keep the compile-time live-path guard (`keitora-tasks`, armed only under `cfg(test)`
  / its test feature). It protects the user's real registry from tests. It is not a runtime mode.

**Consequences.**
- One code path for real use and for tests. Tests exercise what users run.
- The app trusts its settings. A person who points Keitora at their real home from a test script
  gets their real home. The rails against that live in the test launcher.
- Test homes need env-level isolation for agent CLIs and panes (user profile, `CODEX_HOME`,
  `CLAUDE_CONFIG_DIR`, the herdr fork's process-env carrier). The test launcher sets these on the
  process it starts. Keitora does not set them.
