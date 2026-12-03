# 0104 loss check

Compared `proposal.md` (design plus Refine cycle 1 and 2 binding revisions; later overrides earlier) against
`seams-and-guard.md` (SG), `transfer.md`, `drive.md` and `agent-updates.md`. Read-only; no builds or tests.
One source fact checked: `src-tauri/src/agent_updates/mod.rs:106` holds 22 spaces in the unknown-shell message.

Status key: **P** preserved; **M** modified (reason given); **S** superseded by the named later revision;
**U** UNINTENTIONALLY DROPPED (listed below).

## Binding revisions

| item | status | where |
|---|---|---|
| R-B1 | M: `fakes.lock` replaced by hash of the build's fake (N4); guard order and reparse refusal kept | SG §3.2, §1.3 |
| R-B1b | M: env list extended per N5 (ComSpec, SystemDrive, windir, APPDATA, LOCALAPPDATA; PATH adds `%SystemRoot%`) | SG §3.3, §1.2 |
| R-B1c | P | SG §1.1 (`contain`); transfer §2 (`run_import`) |
| R-m1 | P | SG §1.4 (`SystemLauncher.taskkill`) |
| R-m2 | P | SG §3.4; §3.2 step 5 |
| R-M2c | M: SG §3.5 bans 4 names; `codex_version` and resolving `persist_worktree_cli` are kept out of core's surface rather than banned (see Notes) | SG §3.5 |
| R-B2 | M: hash replaces lock (N4); `Cmd` arm gated by host's `allowed`; fake-npm argv assertion not carried (U) | agent-updates §1.2, §1.3, §2.1, §4; SG §5 |
| R-fc3 | P | agent-updates §2.2 |
| R-fc23 | P | agent-updates §2.3 |
| R-m5 | P: `RunRefusal` with exact Display, Tauri wire unchanged, GPUI maps by variant; `PaneError` reasoning cites R-m5 | agent-updates §1.1, §2.3; SG §1.5, open issue 3 |
| R-fc16 | M: literal copied byte-for-byte; run corrected to 22 spaces (verified against source) | agent-updates §1.2, open issue 2 |
| R-fc19 | P | agent-updates §2.3 (`PromptPayload`) |
| R-m8 | M: own thread holding `Weak`; also stops on read failure; spawn-error departure recorded | agent-updates §2.4 |
| R-M1 | M: steps, not orchestrator; `codex_version` becomes `probe_version`; GPUI uses sync `transfer::flow`; shared step-order test dropped (S: N7) | transfer §2, §2.1 |
| R-fc6 | M: `codex_version` is `SystemLauncher::version`; probe leaves `resolve_env` (N6); `target_available` host-computed; `refresh_integration` runs after recovery lock, not an after-persist hook (N7); `nix` dep | SG §1.4; transfer §1.1, §2, §2.1 |
| R-M2 | M: `Arc` registry, `begin_owned`, `Weak<State>`, `request_cancel_all`, drop test kept; skip/refuse rules replaced by N1 held set; resume-skip test not carried (U) | SG §4; transfer §3 |
| R-M3 | P | SG §2.2 |
| R-B3 | S (N2) for the generic rule; text rules, Enter after 60 ms, exited-agent refusal kept; "generic never sendable" test not carried (U) | SG §2.2; transfer §3 |
| R-B4 | P: end to end; `ResumeArg`, launch by CLI, generic fallback, restart test; NoPanes fallback removed by R-B4 itself | transfer §5; 000-prompt stage 7 |
| R-M3b | M: read cap is 2000 (N10), not 500; four shapes and their tests kept | SG §2.1 |
| R-M4 | P: 800 ms / 400 ms / 15 s, abandon on project change, departure; timeout keeps file via transfer §7 `a_handoff_that_is_never_injected_stays_injectable` (name differs) | transfer §4, §7 |
| R-M5 | P: mock fixes and cases; phase subsequence; `mock-thread-1` | transfer §6, §7 |
| R-m9 | P: `map_one` failure text; `every_outcome_maps` | transfer §3 |
| R-m10 | P: resolved name, `<sb>/transfer`, refusal and junction tests | transfer §3 |
| R-m11 | P: object-safe `spawn_app_server` | SG §1.4 |
| R-m6 | M: 178 counted, 13 stay (proposal ~12), 165 move; count proof in each stage | transfer §1.2, §1.3; drive §1; agent-updates §1.5 |
| R-m7 | P: core and backend-real scans | SG §3.5 |
| R-fc7 | P: 3 DB tests rewritten; payload test stays | drive §1 |
| R-fc10 | M: adds pending count of `drive_prompts` (drive decision 1) and N9 request counts | drive §2 |
| R-fc11 | P | drive §3 |
| R-fc12 | M: core takes `&LocalStore`; no `drives_at(db)` in core (replaces proposal Architecture); opener kept | drive §1, §4.1 |
| R-fc13 | P: wire-parity test in backend-real | drive §5, §1 |
| R-fc9 | P: `empty()` removed; `real_tests.rs:98` changes | drive §4.2, §4.4, decision 2 |
| R-M6 | M: `wait` withdrawn; `read` served; send/reset/wake/swap refused with exact reasons; listed for review_gate | drive §0, §4.3 |
| N1 | P: held set, resume and launch and terminate refused, restart exempt; `dispatch` use of `is_transferring` dropped (U) | SG §4; transfer §3, §5 |
| N2 | P: strict rule only | SG §2.2; transfer §5 |
| N3 | M by orchestrator decision 1: ancestor clause dropped; SG body still states it (see Notes) | SG §2.2, §6, decision 1 |
| N4 | P: no lock file; `share_mode` handle held across spawn; held-file test | SG §3.2, §5 |
| N5 | P: exact list; fake asserts it | SG §3.3, §5 |
| N6 | P | SG §1.3, §3.5; transfer §2 |
| N7 | S: cross-host step-order test dropped; GPUI order and placement rules kept | transfer §2, §2.1 |
| N8 | P: 1a/1b split, stays list, counts | transfer §1.1-1.3 |
| N9 | P: `rm`/`rp` in revision; serve on move | drive §2, §3 |
| N10 | P: claim/resolve, 64 KiB cap, gate re-check, `1..=2000`, `--wait` note | drive §0, §4.3 |
| N11 | P: `Cmd` line, `CMD_METACHARS`, exit-3 test; argv assertion not carried (U) | agent-updates §1.3, §4 |
| N12 | P: resume arm with `& exit`; #103 tests updated; regex not restated | transfer §5 |
| N13 | P: forbidden list; registry `global` allowed | SG §3.5 |
| N14 | M vs OQ4: own crate, no core dependency, own copy of replies | SG §5 |
| N15 | P: 8 KiB refusal, file kept | SG §2.2; transfer §2, §3 |
| N16 | P, not cited by name: stages 1-6 on gpui-poc, rebase at 7 | 000-prompt header; transfer §5 |
| OQ1 | P: all pure transfer code moves | transfer §1.2 |
| OQ2 | P: `CodexLauncher` trait, guard-issued `VettedExe` | SG §1.3, §1.4 |
| OQ3 | P: `drives_revision` in keitora-tasks; poll-driven, no SessionsChanged refetch (implicit) | drive §2, §3 |
| OQ4 | M: `keitora-sandbox-fake` as own crate; `fakes.lock` S (N4) | SG §5 |
| OQ5 | P: four pane verbs refused quickly | drive §0, §4.3 |

## Scope and Out items

| item | status | where |
|---|---|---|
| In: `keitora_core::transfer` modules and sync flow | P | transfer §1.2, §2, §2.1 |
| In: `keitora_core::drive` views and three actions | P | drive §1 |
| In: agent_updates pane half, prompt detector | P | agent-updates §1 |
| In: src-tauri glue and re-exports | P; "DispatchGate / strict launch stay" not restated (Notes) | transfer §1.2; drive §1; agent-updates §1.6 |
| In: five transfer stubs | P | transfer §3 |
| In: drive actions and `drives_list` | P; `drives_list` read-only on live home (decision 2) | drive §0, §4.2 |
| In: four agent-update methods and prompt event | P | agent-updates §2.3, §2.4 |
| In: flow guard | P; `drives_list` read exception M | SG §3; drive §0 |
| In: `PaneIo` in sessions/ | P; terminal-crate fake ops dropped (U) | SG §2.1 |
| In: `contract_flows.rs` macro | P | transfer §7; drive §7; agent-updates §4 |
| In: mock corrections | P | transfer §6; drive §6; agent-updates §3 |
| In: runnable fake Codex | M: `keitora-sandbox-fake`, installed as codex, claude, npm | SG §5 |
| In: inject handoff once idle | P | transfer §4 |
| Out: drive request runner | M: `read` served, four verbs refused quickly | drive §0, §4.3 |
| Out: transcript preview, switch confirm, diagnostics (#97 departures 4, 6) | U: in no doc | none |
| Out: strict Codex launch on restart; `pty://resume` notice | U: in no doc | none |
| Out: agent update dialog | P | agent-updates header |
| Out: `codex_hooks.rs` | U: in no doc | none |
| Architecture: transfer async bodies with persist closure | S (R-M1) | transfer §2 |
| Architecture: `drives_at(db)` and path-taking actions | S (R-fc12) | drive §1 |
| Technical design: "stop at NoPanes" fallback | S (R-B4) | transfer §5 |
| Technical design: `SettingsParts.pane` as `Option` | S (R-fc23) | agent-updates §2.3 |
| Technical design: prompt watch on session worker | S (R-m8) | agent-updates §2.4 |
| Technical design: `FlowsSubject` fields | M (`seed_drive` added) | transfer §7; drive §7 |

## Unintentionally dropped

1. **Out items not recorded.** Transcript preview, switch confirm, diagnostics action, strict Codex launch on
   restart, `pty://resume` notice and `codex_hooks.rs` appear in none of the four docs. The proposal says each
   is "recorded in the report", and no doc in this folder holds that record.
2. **R-B3 / N2 test gap.** No test that a binding running the generic fake is refused (inject and send give
   `Unavailable`, handoff kept). No test for the strict check's fail-closed cases (empty or missing pid list).
3. **R-M2 test gap.** No test that a boot resume of a held key is skipped during a transfer. Only restart and
   rail launch are tested.
4. **N1 text gap.** SG §4 keeps `is_transferring` for the second-transfer refusal only; N1 also keeps the
   dispatch use.
5. **R-B2 / N11 test gap.** Nothing asserts the fake npm's argv. N11 and R-B2 say the contract asserts it.
6. **Seam 5 (tibs' answer 2).** Fakes in the terminal crate's fake ops are not listed; SG §2.1 names only
   `sessions/fake.rs`.
7. **Stage list (`000-prompt.md`).**
   a. Count proofs for stage 3 (drive §1) and stage 4 (agent-updates §1.5) are missing from the Rules, which
      require counts only for 1a and 1b.
   b. agent-updates §5 (npm candidate host parameter with its core order test, `npm/` subtree, `[codex] path`
      entry, `install_fakes` update tree) is named in no stage.
   c. transfer §2.1 (core `transfer::flow` and its 11 core tests) is named in no stage. Stage 2 says only "steps".

## Notes

- **SG is internally inconsistent on N3.** SG §2.2 (line 182) and §6 assumption 1 (line 336) still require the
  ancestor clause and `parent_pid`. Orchestrator decision 1 (line 361) drops both. Fix the body before stage 7.
- **R-M2c ban list.** SG §3.5 bans `global`, `trail`, `trail_warn` and `host_trusted`, but not `codex_version`
  or `persist_worktree_cli`. Both are kept out of core's surface, so the ban is redundant rather than missing.
- **Two proposal IDs.** `R-m5` (RunRefusal, line 303) and `R-M5` (contract mock, line 390) are distinct; both
  are preserved.
- **Count drift.** The proposal says 165 move of 181, with about 16 staying. The docs say 178 counted, 13 stay,
  165 move. The docs' measured numbers are the ones to use.
- **Implicit stage coverage (not dropped).** Drive §3 (poll, `task_dbs`, `Moved`) and §5 (`bind_drive`,
  `file_request`) fall under stage 6 only by implication. `Sandbox::build` creating `tmp` and `transfer`
  (SG §6.2) and the keitora-sandbox-fake crate (SG §5) fall under stage 5 by implication.
- **Proposal Risks not carried.** Banner visibility (drive check needs #103 terminals), size, and #103 timing.
  These are not binding IDs.
- **DispatchGate.** The proposal's Architecture says it stays in src-tauri; transfer §1.2's stays list does not
  name it. It is not moved, so there is no loss.
- **Attribution.** The 000-prompt commit rule asks for `Co-Authored-By: Claude Opus 5.5`. The current session
  attribution for commits is Claude Haiku 5.5. Confirm which to use.

## Orchestrator follow-up
Every item under "Unintentionally dropped" is restored as a "Loss-check restorations (binding)" section
in `seams-and-guard.md`, `agent-updates.md` and `transfer.md`, or as edits to `000-prompt.md` and the
stage files. The SG N3 body now matches decision 1. Trailer: `Co-Authored-By: Claude Opus 5.5
<noreply@anthropic.com>`, per the session's attribution.
