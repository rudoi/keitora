//! The agent providers Keitora can run in a worktree and the static facts the rail needs
//! about each (`src/lib/providers.ts`).

use serde::{Deserialize, Serialize};

use crate::types::{CliKind, CLI_KINDS};

/// `s` as a provider, or `None` when it names none.
pub fn parse_cli_kind(s: Option<&str>) -> Option<CliKind> {
    let s = s?;
    CLI_KINDS.into_iter().find(|c| c.as_str() == s)
}

/// Per-provider values, one entry per provider. On the wire an object keyed by provider
/// (`claude`, `codex`, `antigravity`), like React's `Record<CliKind, …>`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ByCli<T> {
    pub claude: T,
    pub codex: T,
    pub antigravity: T,
}

impl<T> ByCli<T> {
    /// One entry per provider, each `f(cli)`.
    pub fn from_fn(mut f: impl FnMut(CliKind) -> T) -> Self {
        ByCli {
            claude: f(CliKind::Claude),
            codex: f(CliKind::Codex),
            antigravity: f(CliKind::Antigravity),
        }
    }

    pub fn get(&self, cli: CliKind) -> &T {
        match cli {
            CliKind::Claude => &self.claude,
            CliKind::Codex => &self.codex,
            CliKind::Antigravity => &self.antigravity,
        }
    }

    pub fn get_mut(&mut self, cli: CliKind) -> &mut T {
        match cli {
            CliKind::Claude => &mut self.claude,
            CliKind::Codex => &mut self.codex,
            CliKind::Antigravity => &mut self.antigravity,
        }
    }

    /// Replace one provider's entry.
    pub fn set(&mut self, cli: CliKind, value: T) {
        *self.get_mut(cli) = value;
    }
}

/// Availability before the first fetch: only Claude.
pub fn initial_availability() -> ByCli<bool> {
    ByCli::from_fn(|c| c == CliKind::Claude)
}

/// `fetched` with Claude forced available.
pub fn with_claude_available(fetched: ByCli<bool>) -> ByCli<bool> {
    ByCli {
        claude: true,
        ..fetched
    }
}

/// Display name: "Claude" / "Codex" / "Antigravity".
pub fn cli_title(cli: CliKind) -> &'static str {
    match cli {
        CliKind::Claude => "Claude",
        CliKind::Codex => "Codex",
        CliKind::Antigravity => "Antigravity",
    }
}

/// Executable name: "claude" / "codex" / "agy".
pub fn cli_binary(cli: CliKind) -> &'static str {
    match cli {
        CliKind::Claude => "claude",
        CliKind::Codex => "codex",
        CliKind::Antigravity => "agy",
    }
}

/// The pairs the backend can transfer a conversation between (`from`, `to`).
pub const TRANSFER_PAIRS: [(CliKind, CliKind); 2] = [
    (CliKind::Claude, CliKind::Codex),
    (CliKind::Codex, CliKind::Claude),
];

/// The providers a `from` session can be transferred to (conversation carried over).
pub fn transfer_targets(from: CliKind) -> Vec<CliKind> {
    TRANSFER_PAIRS
        .iter()
        .filter(|(f, _)| *f == from)
        .map(|(_, to)| *to)
        .collect()
}

/// The providers a `from` worktree can only be switched to: every other provider that is
/// not a transfer target.
pub fn switch_targets(from: CliKind) -> Vec<CliKind> {
    let transfers = transfer_targets(from);
    CLI_KINDS
        .into_iter()
        .filter(|c| *c != from && !transfers.contains(c))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use CliKind::*;

    #[test]
    fn starts_with_only_claude_available() {
        assert_eq!(
            initial_availability(),
            ByCli {
                claude: true,
                codex: false,
                antigravity: false
            }
        );
    }

    #[test]
    fn keeps_claude_available_whatever_the_backend_reports() {
        assert_eq!(
            with_claude_available(ByCli {
                claude: false,
                codex: true,
                antigravity: false
            }),
            ByCli {
                claude: true,
                codex: true,
                antigravity: false
            }
        );
    }

    /// `set` replaces exactly the named provider's entry and leaves the others.
    #[test]
    fn set_replaces_only_that_providers_entry() {
        let mut later: ByCli<Option<String>> = ByCli::from_fn(|_| None);
        later.set(Codex, Some("0.41.0".into()));
        assert_eq!(later.get(Codex).as_deref(), Some("0.41.0"));
        assert_eq!(*later.get(Claude), None);
        assert_eq!(*later.get(Antigravity), None);
        later.set(Codex, Some("0.42.0".into()));
        assert_eq!(later.get(Codex).as_deref(), Some("0.42.0"));
    }

    /// `get_mut` edits exactly the named provider's entry in place.
    #[test]
    fn get_mut_edits_only_that_providers_entry() {
        let mut n = ByCli::from_fn(|_| 0);
        *n.get_mut(Antigravity) += 2;
        assert_eq!(
            n,
            ByCli {
                claude: 0,
                codex: 0,
                antigravity: 2
            }
        );
    }

    #[test]
    fn cli_kinds_is_claude_codex_antigravity_in_that_order() {
        assert_eq!(CLI_KINDS, [Claude, Codex, Antigravity]);
    }

    #[test]
    fn cli_title_maps_every_provider() {
        let titles: Vec<_> = CLI_KINDS.into_iter().map(cli_title).collect();
        assert_eq!(titles, ["Claude", "Codex", "Antigravity"]);
    }

    #[test]
    fn cli_binary_maps_every_provider() {
        let bins: Vec<_> = CLI_KINDS.into_iter().map(cli_binary).collect();
        assert_eq!(bins, ["claude", "codex", "agy"]);
    }

    #[test]
    fn transfer_targets_per_provider() {
        assert_eq!(transfer_targets(Claude), [Codex]);
        assert_eq!(transfer_targets(Codex), [Claude]);
        assert!(transfer_targets(Antigravity).is_empty());
    }

    #[test]
    fn switch_targets_per_provider() {
        assert_eq!(switch_targets(Claude), [Antigravity]);
        assert_eq!(switch_targets(Codex), [Antigravity]);
        assert_eq!(switch_targets(Antigravity), [Claude, Codex]);
    }

    #[test]
    fn transfer_pairs_is_the_only_source() {
        for (from, to) in TRANSFER_PAIRS {
            assert!(transfer_targets(from).contains(&to));
        }
        for from in CLI_KINDS {
            let mut covered = vec![from];
            covered.extend(transfer_targets(from));
            covered.extend(switch_targets(from));
            let n = covered.len();
            covered.sort();
            covered.dedup();
            assert_eq!(covered.len(), n);
            let mut all = CLI_KINDS.to_vec();
            all.sort();
            assert_eq!(covered, all);
        }
    }

    #[test]
    fn parse_cli_kind_accepts_provider_names_and_rejects_anything_else() {
        for c in CLI_KINDS {
            assert_eq!(parse_cli_kind(Some(c.as_str())), Some(c));
        }
        assert_eq!(parse_cli_kind(Some("gemini")), None);
        assert_eq!(parse_cli_kind(Some("")), None);
        assert_eq!(parse_cli_kind(None), None);
    }

    #[test]
    fn by_cli_builds_one_entry_per_provider() {
        let r = ByCli::from_fn(|c| c.as_str().len());
        assert_eq!(
            r,
            ByCli {
                claude: 6,
                codex: 5,
                antigravity: 11
            }
        );
        assert_eq!(*r.get(Antigravity), 11);
    }
}
