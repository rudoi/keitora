# 004 — RealBackend

**Goal.** `RealBackend: Backend` over the core, passing the contract suite.

**Implementation.** Home, Worker (R8), Bridge (EmitSink → Event, R15), element-wise mapping (R9), typed errors (R3), NoSessions, Opener (OsOpener with sandbox env for shells, RecordingOpener for tests), skeleton table from the proposal.

**Tests.** `backend_contract!` over `Sandbox::create(tempdir)`; worker survives a panicking job; dropped backend ends the worker; skeleton answers per table; open calls go to the opener with resolved dirs.

**Commit.** `feat(gpui): add the real backend over the backend core`
