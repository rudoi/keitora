# 003 — S0: bursty load, human cadence, `fixed<ms>` injector

**Sequential.** After 002; before 004. Pure functions only, no server contact. Rules: `000-prompt.md`.

## Goal

The three pieces of the live-like load profile that 004's `latency` mode consumes, each unit-tested:
the bursty load generator, the human typing cadence, and a generalized fixed-gap cadence.

## Prerequisites

- 002 committed (the `stream-probe` bin and its argument parsing exist).

## Implementation

Follow `01-prototype.md`, "Load profile" (**keep** `load_cmd` and the 50 ms injector):
1. `core/src/workload.rs`: `bursty_load_cmd(seed, secs, n) -> String`, the seeded
   `powershell -NoProfile -EncodedCommand <base64 UTF-16LE>` generator (Stopwatch-driven bursts of 1-40
   lines of 60-110 printable ASCII characters, 0-2 ms apart, exponential gaps with mean 100 ms; no `_`
   in any line). Uses the existing seeded `XorShift` (`workload.rs:19`).
2. `core/src/inject.rs`: `human_schedule(seed, n) -> Vec<Duration>` (lognormal median 120 ms, sigma 0.5,
   clamped to 30-1500 ms; 10% chance per key of a burst of 3-8 keys at 40-70 ms gaps; Box-Muller from two
   `next_u64`, no new dependency). A `Cadence` parser accepting `fixed<ms>` (any integer, same seeded
   0-16 ms offset as `inject::schedule`) and `human`; `fixed50` must reproduce today's `inject::schedule`
   exactly.
3. `stream-probe` argument parsing for `--cadence`, `--load-panes` (<= `MAX_LOAD_PANES`, isolated
   servers only), `--keys`, `--hold-secs` (new; used by the idle-with-load CPU cell).
4. Tests (`#[cfg(test)]`): `bursty_load_cmd` ends with `\r`, has exactly one `\r`, the encoded part is
   only `[A-Za-z0-9+/=]`, is under 8000 characters, is deterministic for a seed and differs across seeds;
   decoding the base64 shows no `_` in the script's line template; `human_schedule` strictly increasing,
   median gap within 100-145 ms over 10 000 draws, burst frequency within 5-15% of keys, gaps within
   30-1500 ms; `Cadence` parsing (`fixed50`, `fixed20`, `human`, rejects `fixed0` and garbage);
   `fixed50` schedule equals `inject::schedule` for the same seed.

## Validation

From `spikes/gpui-term`, after the tasklist check:
```powershell
cargo test -p gpui-term-core -j 4
cargo clippy -p gpui-term-core -j 4 --all-targets
```
Expected: all pass, no warnings, previously existing workload and inject tests unchanged. No herdr run.

## Commit

```
feat(spike): add a bursty load generator and human and fixed-gap typing cadences

Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>
```
