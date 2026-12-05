# Loss report (proposal after refine → singletonized proposal)

Compared `eb9111d6:plans/0238-typing-under-load.md` with the singletonized document.

- **Preserved:** every user decision: agent boost out but pulled forward if it dominates; on by
  default with a Settings toggle and `KEITORA_SCHEDULING`; MMCSS experiment only; loaded rows
  report-only with budgets unchanged; perf fork bin moved to the pinned sidecar while
  `keitora-gpui-poc` stays protected; build demotion only measured; lock split stays in 252; the
  fork gets its own `sched` module; never realtime.
- **Modified (justified in the document's Corrections section):**
  - The override flag is `--herdr-patched-bin`.
  - `KEITORA_PERF_TRACE` is path-valued.
  - Managed homes come from `ServerSettings::from_homes`, since `installed_server` needs a
    bundled build.
  - The injector stamp is reused (`injector_late`).
  - The boost point is before `shell::home::start`.
  - The harness gets `Knobs.scheduling` through its flag.
- **Unintentionally dropped, now restored:**
  - The "each its own switch" rationale line.
  - Per-named-mitigation pairing (`--mitigations compare-each`).
  - The MMCSS "(experiment, off by default)" label.
  - The run purposes (pure app scheduling vs fork server + agent).
- **Recorded as decisions (new in singletonize):**
  - No-homes runs default off; real user runs default on (decision 7).
  - The knob accepts name lists for triage (11).
  - MMCSS targets the same hot roles as `hot-threads` (12).
- **Updated:** complexity is now about 30 files.
