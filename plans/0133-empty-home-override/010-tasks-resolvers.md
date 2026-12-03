# 010 — keitora-tasks resolvers

Goal: a blank `KEITORA_HOME` / `KEITORA_CONFIG_HOME` resolves like an unset one.
Implementation: `home.rs` gains `non_blank` + `env_override(var)` (warns once per var through
`log::warn!` when a blank value is ignored); `keitora_home` and `user_config_dir` use it and pass the
normalized value to `live_guard::enforce`; `inherited()` stores normalized values; the guard's unset
message says "unset or empty".
Validation: pure tests on `non_blank`, `keitora_home_from`, `user_config_dir_from`, `check`; two
child-process probes (blank `KEITORA_HOME`, blank `KEITORA_CONFIG_HOME`) aborting with the message.
Commit: `fix(tasks): treat a blank home or config-home override as unset`.
