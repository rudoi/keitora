# 010 — model: theme modes, settings form, dispatch steps

**Goal.** The pure rules the drawer's Appearance, Project, User and provider sections use, in
`gpui/model` (`keitora-ui-model`), with React's tests ported.

**Implementation.**
- `theme_mode.rs`: `Palette` (8, React order), `ThemeMode { System, Dark, Light, Palette(Palette) }`,
  `THEME_MODES` (11, React order), `label`, `as_str`, `parse` (React's stored values), `ThemeKey`,
  `resolve(mode, os_dark)`, `resolve_key`, `ThemeKey::is_dark`, `ThemeKey::terminal_key`
  (`keitora_terminal::themes` keys), `ThemeKey::ALL` (10). Port `src/lib/theme.test.ts`.
- `settings.rs`: wire types of `get_settings` (`SettingsSnapshot`, `SettingsProject`,
  `SettingsProjectProvider`, `SettingsUser`, `SettingsUserProject`, `SettingsUserProvider`, snake_case,
  `ByCli` maps keyed like React's `Record<CliKind, …>`), the save payloads (`ProjectSettingsSave`,
  `UserSettingsSave`), `ProviderForm`, `seed_project_forms`, `seed_user_forms`, `build_provider_saves`,
  `default_cli_buttons`, `build_diff_base(kind, text)`, `pos_int`, `ProviderCopy` (`PROVIDER_COPY`),
  `not_found_copy`, `project_forces_copy`, `provider_group_state`. Ports `settingsForm.test.ts`,
  `ProviderSettingsGroup.test.ts`, `SettingsDrawer.diffBase.test.ts`, `settings.test.ts`.
- `dispatch_steps.rs`: `StepRows` (proposal D7) and `PLACEHOLDERS`, with tests for the reseed rule.

**Validation.** `cargo test -j 4 -p keitora-ui-model`; clippy `-D warnings` on the crate.

**Commit.** `feat(gpui-model): theme modes, the settings form rules and the dispatch step list`
