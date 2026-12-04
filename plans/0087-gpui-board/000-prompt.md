# 0087 — implementation entry point

Read these first: `../0087-gpui-board.md`. **The Revisions section (E1–E6) is binding.**

Also read:
- `../0084-gpui-rail/000-prompt.md` (the rules carry over)
- `gpui/FRICTION.md`
- the React sources named in the plan

Stages, in order:
1. model-backend
2. layout-cards
3. drag-menu-filter
4. perf-parity

Branch: `llm/andrew/keitora/0087-gpui-board`, from `gpui-poc`. Local only: **never push and never open a PR**.

Rules:
- Build with `-j 4`, after a tasklist check that the machine is quiet.
- Root `cargo test --workspace -j 4` must stay green.
- Every new piece of logic gets tests.
- Placeholder names only.
- No `#NNNN` or "Stage N" in code or commits.
- Every commit ends with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Grep for the username before committing.
- No herdr is involved; the board runs on the mock backend only.
