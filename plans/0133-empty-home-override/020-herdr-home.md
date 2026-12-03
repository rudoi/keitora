# 020 — herdr home in keitora-terminal

Goal: the GPUI herdr resolver agrees with keitora-tasks on a whitespace-only `KEITORA_HOME`.
Implementation: `herdr::keitora_home_var(vars)` (a `lookup` that also skips whitespace-only), used by
`herdr::keitora_home` and the `IsolatedTarget` deny-list.
Validation: whitespace-only `KEITORA_HOME` falls back to `USERPROFILE`; the deny-list ignores it.
Commit: `fix(terminal): treat a whitespace-only KEITORA_HOME as unset`.
