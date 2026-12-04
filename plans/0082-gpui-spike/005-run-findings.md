# Stage 5 — release run + findings

**Goal:** numbers and a recommendation.

## Steps
1. Build-load check, then `cargo build --release -j 4` (the HLSL compiles through fxc). Record the
   clean release build time.
2. Run `--measure-start` ×5, `--run typing`, `--run burst` (guarded), `--run switch` and
   `--run typing-under-load`. Sample memory with `memsample` during an idle period, a burst and
   afterwards.
3. Sample the installed Keitora's memory, read-only, while it runs. Record its mounted Session and
   Controller counts. If `keitora.log` already has `latency-probe` lines, use them (read-only).
   Otherwise note that probe numbers can be added later.
4. Write `plans/0082-gpui-spike/findings.md`:
   - a summary against the D9 guidance
   - per-hop latency aligned with Keitora's hops
   - burst and switch numbers (absolute)
   - memory, with the caveats
   - the friction log digest
   - surprises
   - a recommendation (go, no-go or more data)
   - next steps

   Scrub it.
5. `cargo test -p gpui-term-core -j 4` is green, and the root `cargo test --workspace` is unaffected
   (run it once, after the build-load check).

**Commit:** `docs(spike): record GPUI spike measurements and findings`
