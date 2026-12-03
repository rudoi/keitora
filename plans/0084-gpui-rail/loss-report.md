# 0084 — Loss check (light)

The first proposal (7fa00be) is compared with the revised one (01cab96).

**Preserved:**
- the three crates under `gpui/`
- the backend seam and the mock
- the 1:1 logic ports with their tests
- interaction parity for collapse, menus, drag, dock, hints, chips and the build bar
- themes and project hues
- the state file
- headless tests
- screenshots
- the perf note

**Modified, with justification:**
- **Types:** the model now owns TS-shaped types. Mirroring src-tauri structs was a trap, because some are Serialize-only and the frontend reads normalised shapes.
- **Order override:** now transient, matching React.
- **Entities:** one per group with cached heights, because GPUI re-renders a whole view when notified.
- **Async model:** specified for deterministic tests.
- **Seam:** widened with drives, recovery, deps (stub), cold switch, home dir and session hints.
- **Activity:** polled, not event-driven.
- **Comparison:** against the CSS spec by default; the React harness data has real names.

**Dropped on purpose:**
- sticky header, marquee and animated open (R8)
- keyboard reorder
- transfer and switch actions (only recorded by the mock)
- the deps line beyond a stub

Each becomes a parity-checklist gap.

**Dropped by accident:** none.
