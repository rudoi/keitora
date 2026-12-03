# 0083 — Loss check (light)

The first proposal (1c0b237) is compared with the refined proposal (4bfbd9a).

**Preserved:**
- measuring before patching
- the bare ConPTY baseline
- patches built outside the repo and switched by env vars
- the isolated server protocol and abort rule
- glyph-frame and cursor-frame timing
- `HERDR_RENDER_PROF`
- the out-of-scope list
- client-side quick wins

**Modified, with justification:**
- **Cursor-text fast path cut:** its flicker risk cannot be measured here.
- **Patch matrix reshaped:** B, B prime, C1, C2 and C3, with ablations only if C3 wins (review).
- **New injector:** keys now come from a high-resolution injector with tick phase (review H5).
- **New configurations:** L and B are alternated, and B-loaded is added (review M3).
- **QPC server traces added:** without them the hop breakdown would be guesswork (review M4).
- **Safety protocol rewritten after the source check:**
  - CLI allowlist
  - per-server Job
  - WaitNamedPipeW probes
  - marker plus start-time identity
  - shared-state snapshot
  - correct socket path
  - bundled ConPTY copy
  - Zig 0.16.0 build requirement

**Unintentionally dropped:** none.
