# 0003 — Upstream changes to herdr and GPUI are carried as vendored patch sets

**Status:** accepted (gpui-poc, 2026-11-28). Amended by the architecture sweep: paths only.

**Context.** The latency work needs changes to herdr: the render gate and Windows timers. The UI-latency
work may need changes to GPUI's present path. Forking either project wholesale would make upgrades and
upstreaming hard. The byte-stream herdr fork (`keitora-herdr`) is a separate, larger decision, owned by
the other worktree.

**Decision.**
- Small upstream changes live as **patch files** (`patches/`), applied by a build script or
  `[patch.crates-io]` (herdr's patches were retired when the keitora-herdr fork replaced them; see
  ADR 0001).
- Each patch keeps the upstream Apache-2.0 notice, and is switched by a flag where it changes behaviour.
- Upstream PRs are offered by the user.

**Consequences.**
- Moving to a new upstream version means re-applying a few small patches.
- Builds that use patched dependencies are reproducible from a script.
- Release builds must name which patches they include.

**In use.** `patches/` carries the GPUI patch sets, applied as vendored copies of five crates under
`vendor/` through `[patch.crates-io]`.
