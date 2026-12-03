# 0005 — The GPUI app reaches the backend through one seam, extracted in slices

**Status:** superseded by the Surface seam (architecture sweep, 2026-12-02); accepted (gpui-poc,
2026-11-28). It was numbered 0001 until it was renumbered to remove a duplicate.

**Context.** The GPUI port needs Keitora's backend, which currently lives inside `src-tauri`, mostly
Tauri-free already behind `EmitSink`. Moving it all at once would be a wide refactor that breaks the Tauri
app mid-way.

**Decision.**
- The GPUI app talks to the backend only through the `Backend` trait, which has two adapters, `MockBackend`
  and `RealBackend`. A shared contract suite runs against both.
- The backend is extracted from `src-tauri` into library crates by **expand, then slices**:
  - First, a crate skeleton plus the first module, re-exported from `src-tauri`.
  - Then one slice per surface, each moving only what that surface needs.
- `src-tauri` keeps building and its tests stay green after every slice.

**Consequences.**
- The React app keeps working until cutover.
- The UI tests stay on the mock.
- Extraction order follows the surfaces, not the module tree.
- Some modules stay in `src-tauri` longer than a big-bang move would leave them.

**Superseded.** The 93-method `Backend` trait became one trait per Surface plus a `Keitora` handle
(see [docs/architecture.md](../architecture.md)); `MockBackend` became the Demo world, which holds
state and no rules; the slices finished and `src-tauri` is gone. The reasons to keep one seam, and to
keep UI tests off the real backend, still hold. See ADR 0004 for how a run is isolated.
