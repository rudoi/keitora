# 0085b — implementation entry point

Read these first: `../0085b-gpui-selection-links-search.md`. **The Revisions section (K1–K7) is binding.**

Also read:
- `../0085-gpui-focus.md`, sections G5 and G8 (still binding where K doesn't override them)
- `../0085-gpui-focus/000-prompt.md` (the rules)
- `gpui/FRICTION.md`
- the React sources named in the plan

Stages, in order:
1. ports
2. selection
3. links
4. search
5. live-perf

Branch: `llm/andrew/keitora/0085b-gpui-selection-links-search`. Local only: **never push and never open a PR**.

Rules:
- Build with `-j 4`, after a tasklist check that the machine is quiet.
- Root `cargo test --workspace -j 4` must stay green.
- Every new piece of logic gets tests.
- Placeholder names only.
- No `#NNNN` or "Stage N" in code or commits.
- Every commit ends with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Grep for the username before committing.
- **Never touch a pane you did not create. Never start or stop the live herdr. Live runs use isolated-patched only, with the full guard sequence. Never let an automated run launch a real opener.**
