# 0116 — implementation entry point

Read `proposal.md`; later refine cycles there supersede the sections above them. Each stage
is one green commit; every test runs with the live-path guard and temp homes.

1. Call shapes: model types, Backend methods and events, mock, RealBackend `not_yet`.
2. keitora-core `agent_updates` + version probes + `MachineProber` (src-tauri re-exports).
3. keitora-core `deps` (+ `http`, `DepsHost`, `HerdrGate`, EmitSink sink).
4. RealBackend wiring + contract cases.
