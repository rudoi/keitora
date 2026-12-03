# 001 — core crate skeleton and the moves that need no seam

**Goal.** `crates/keitora-core` exists as a workspace member; `EmitSink`, `locks::lock` and
`project_stores` live in it; `src-tauri` re-exports all three so no caller changes.

**Implementation.**
- Workspace `members` += `crates/keitora-core`; `src-tauri` depends on it.
- `keitora_core::emit::EmitSink` (moved). `src-tauri/src/backend/emit.rs`: `pub use` + `AppSink(AppHandle)`;
  wrap the four `AppHandle` sink sites.
- `keitora_core::locks::lock` (`pub`); `src-tauri/src/lib.rs`: `pub(crate) use keitora_core::locks;`.
- `keitora_core::projects::stores` = `project_stores.rs` verbatim; `lib.rs`:
  `pub(crate) use keitora_core::projects::stores as project_stores;`.
- Core test: `AppSink`-free `EmitSink` recorder sanity (trait object usable across threads).

**Validation.** `cargo test -p keitora-core`; `cargo check -p keitora --all-targets`.

**Commit.** `refactor(core): add the backend core crate with the event seam and project stores`
