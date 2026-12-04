# 008-app-and-evidence

**Sequential.** Rules: `000-prompt.md`.

## Goal
The app's inject-when-idle; screenshots of any visible change, dark and light; the `signoff.md` flows section; the parity notes.

## Prerequisites
7.

## Implementation
`transfer.md` §4 (React timings, abandon on a project change, tests on the mock clock). Write the signoff section in `plans/0103-gpui-real-terminals/signoff.md`, or in `plans/0104-gpui-flows/signoff.md` if #103 hasn't landed.

## Validation
fmt, clippy, `cargo test -j 4 -p keitora-gpui`; look at the screenshots.

## Commit
`fix(gpui): inject the handoff once the restarted session is idle`
