# 0085a — implementation entry point

Read these first: `../0085-gpui-focus.md`. **The Revisions section (G0–G16) is binding.** Implement only 0085a, which has 4 stages: `terminal-crate`, `source`, `focus-shell` and `input`.

Also read:
- `../0084-gpui-rail/000-prompt.md` (the rules carry over)
- `../0082-gpui-spike/000-prompt.md` (the safety rules for Scratch panes)
- `spikes/gpui-term` (the source to copy from)
- `gpui/FRICTION.md`

Branch: `llm/andrew/keitora/0085-gpui-focus`, from `gpui-poc`. Local only: **never push and never open a PR**.

Rules:
- Build with `-j 4`, after a tasklist check that the machine is quiet.
- Root `cargo test --workspace -j 4` must stay green.
- Every new piece of logic gets tests.
- Placeholder names only.
- No `#NNNN` or "Stage N" in code or commits.
- Every commit ends with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Grep for the username before committing.
- **Never touch a pane this process did not create. Never start or stop a herdr server. Never write under `.keitora`.**
