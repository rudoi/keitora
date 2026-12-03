# 003 — Sandbox home

**Goal.** A sandbox the real backend can be trusted with (P6, R4, R5, R7, R10, R11).

**Implementation.** New crate `gpui/backend-real` (`keitora-ui-backend-real`). `sandbox::Sandbox::{create(root, &World), open(root, &LiveHomes), reset(root)}`, `LiveHomes::from_env()`, hermetic git, relative paths, marker `keitora-gpui-sandbox.toml`. `gpui-sandbox` bin (`[--reset] [dir]`, default `%TEMP%\keitora-gpui-sandbox`), `scripts/gpui-sandbox.ps1` wrapper (never deletes).

Content check per path (C3) exposed as a filter the backend reuses on every load (C4).

**Tests.** created world resolves to exactly the World (names, status); open refuses: no marker, overlap with each live home, an entry resolving outside; reset refuses without marker.

**Commit.** `feat(gpui): add the sandbox home for the real backend`
