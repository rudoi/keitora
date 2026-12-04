//! The folders the mock's onboarding knows: what a folder picker can return in a mock run,
//! with the git worktrees each one holds. Placeholder paths only; the mock never reads the
//! disk.

/// A folder the mock can onboard (or refuse).
#[derive(Clone, Copy, Debug)]
pub struct MockFolder {
    pub root: &'static str,
    /// It holds a `.git`.
    pub git: bool,
    /// Its git worktrees besides the main one: (name, branch, path).
    pub worktrees: &'static [(&'static str, &'static str, &'static str)],
}

/// A repository with two extra worktrees.
pub const NEW_PROJ: &str = "D:/repos/new-proj";
/// A repository with none.
pub const EMPTY_PROJ: &str = "D:/repos/empty-proj";
/// A folder that isn't a git repository.
pub const PLAIN_DIR: &str = "D:/scratch";
/// The project a legacy `task-config.json` import registers.
pub const LEGACY_PROJ: &str = "D:/repos/legacy-proj";

pub const FOLDERS: &[MockFolder] = &[
    MockFolder {
        root: NEW_PROJ,
        git: true,
        worktrees: &[
            ("alpha", "feature/alpha", "D:/repos/new-proj-wt/alpha"),
            ("bravo", "fix/bravo", "D:/repos/new-proj-wt/bravo"),
        ],
    },
    MockFolder {
        root: EMPTY_PROJ,
        git: true,
        worktrees: &[],
    },
    MockFolder {
        root: LEGACY_PROJ,
        git: true,
        worktrees: &[],
    },
    MockFolder {
        root: PLAIN_DIR,
        git: false,
        worktrees: &[],
    },
];

/// `path` with forward slashes and no trailing one, for comparing roots.
pub fn normalize(path: &str) -> String {
    let p = path.replace('\\', "/");
    p.trim_end_matches('/').to_string()
}

/// The known folder at `path`.
pub fn folder(path: &str) -> Option<&'static MockFolder> {
    let p = normalize(path);
    FOLDERS.iter().find(|f| f.root == p)
}

/// A folder's name: the last path segment.
pub fn basename(path: &str) -> String {
    normalize(path)
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roots_compare_without_slash_style_or_a_trailing_slash() {
        assert_eq!(folder("D:\\repos\\new-proj\\").unwrap().root, NEW_PROJ);
        assert!(folder("D:/repos/nowhere").is_none());
        assert_eq!(basename("D:/repos/new-proj/"), "new-proj");
    }
}
