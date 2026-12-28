//! Linked workspaces — the host's allow-list of directories outside the
//! session's own workspace.
//!
//! A project can span repositories (a kernel, its extensions, the app that
//! consumes them). The file tools reach exactly one root by construction, so
//! the host grants more: a link widens *path reachability* and nothing else.
//! Relative paths, the memory partition and the git headline
//! stay the workspace's, because a second meaning for "here" would make every
//! tool answer depend on which root happened to match.
//!
//! [`validate`] checks directory structure for an explicit grant. [`normalize`]
//! keeps nested grants distinct so the most specific access level applies.

use std::path::{Path, PathBuf};

use agent_capabilities::{LinkedRoot, RootAccess};

/// Return the directory named by the grant. A parent of the workspace can
/// expose siblings. Relative tool paths still resolve against the workspace,
/// whose own access takes precedence over any wider linked root.
pub fn validate(path: &Path, workspace_root: &Path) -> Result<PathBuf, String> {
    let Some(canon) = canonical(path) else {
        return Err(format!("{} 不是一个可用的目录", path.display()));
    };
    if canon.parent().is_none() {
        return Err("不能关联文件系统根目录".into());
    }
    let ws = canonical(workspace_root).unwrap_or_else(|| workspace_root.to_path_buf());
    if canon.starts_with(&ws) {
        return Err(format!("{} 已经在当前工作区内", canon.display()));
    }
    Ok(canon)
}

/// Canonical and deduplicated. A duplicate path keeps the wider access; a
/// path nested inside another is KEPT, because the two may disagree about
/// access and the narrower grant is the one the user meant: `~/.config`
/// read-only plus `~/.config/nvim` read-write must not turn into "all of
/// `~/.config` is writable". Path scope resolves to the most specific root
/// (`WorkspaceCtx::scope_of`), so keeping both entries is what makes that
/// rule reachable — dropping the inner one would silently widen it.
pub fn normalize(roots: impl IntoIterator<Item = LinkedRoot>) -> Vec<LinkedRoot> {
    let mut out: Vec<LinkedRoot> = Vec::new();
    for r in roots {
        let Some(canon) = canonical(&r.path) else {
            continue;
        };
        match out.iter_mut().find(|k| k.path == canon) {
            // Same directory granted twice: the wider access wins, so the
            // order the two layers were read in cannot decide permissions.
            Some(existing) => {
                if r.access == RootAccess::ReadWrite {
                    existing.access = RootAccess::ReadWrite;
                }
            }
            None => out.push(LinkedRoot {
                path: canon,
                access: r.access,
            }),
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// Do two stored paths name the same directory? Canonical when both exist
/// (so `/a/../b` and `/b` match), lexical when one is gone — unlink and
/// access changes must still work for a directory that was moved away or
/// unmounted, otherwise the grant outlives the user's decision.
pub fn same_path(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => lexical(a) == lexical(b),
    }
}

/// `path` with `.` and `..` folded textually, for the missing-directory case.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// The nearest directory above `path` that looks like a project root — what a
/// grant should name. The scan lives in `agent-capabilities`, beside the
/// refusal that suggests it.
pub fn suggest_root(path: &Path) -> Option<PathBuf> {
    agent_capabilities::suggest_root(path)
}

/// A directory is explicit. A file can suggest the project it belongs to.
pub fn grant_target(path: &Path) -> PathBuf {
    if path.is_dir() {
        return path.to_path_buf();
    }
    if let Some(root) = agent_capabilities::suggest_root(path) {
        return root;
    }
    path.parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| path.to_path_buf())
}

/// The access a stored label names. Anything unknown is read-only: a value
/// written by a future version must not silently grant writes.
pub fn access_from_label(label: &str) -> RootAccess {
    RootAccess::from_str(label)
}

fn canonical(path: &Path) -> Option<PathBuf> {
    let canon = path.canonicalize().ok()?;
    canon.is_dir().then_some(canon)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        root: tempfile::TempDir,
        ws: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let ws = root.path().canonicalize().unwrap().join("app");
            std::fs::create_dir_all(&ws).unwrap();
            Self { root, ws }
        }

        fn dir(&self, name: &str) -> PathBuf {
            let p = self.root.path().canonicalize().unwrap().join(name);
            std::fs::create_dir_all(&p).unwrap();
            p
        }
    }

    #[test]
    fn a_sibling_project_links() {
        let f = Fixture::new();
        let kernel = f.dir("kernel");
        assert_eq!(validate(&kernel, &f.ws).unwrap(), kernel);
    }

    #[test]
    fn the_workspace_and_its_children_are_not_links() {
        let f = Fixture::new();
        let sub = f.ws.join("crates");
        std::fs::create_dir_all(&sub).unwrap();
        assert!(validate(&f.ws, &f.ws).is_err());
        assert!(validate(&sub, &f.ws).is_err());
    }

    #[test]
    fn an_explicit_grant_can_include_the_workspace_and_its_siblings() {
        let f = Fixture::new();
        let base = f.root.path().canonicalize().unwrap();
        assert_eq!(validate(&base, &f.ws).unwrap(), base);
    }

    #[test]
    fn a_filesystem_root_and_a_file_are_not_linkable_directories() {
        let f = Fixture::new();
        let root = f.ws.ancestors().last().unwrap();
        assert!(validate(root, &f.ws).is_err());
        let file = f.dir("settings").join("config.toml");
        std::fs::write(&file, "").unwrap();
        assert!(validate(&file, &f.ws).is_err());
    }

    #[test]
    fn a_missing_directory_is_refused() {
        let f = Fixture::new();
        let gone = f.root.path().join("nope");
        assert!(validate(&gone, &f.ws).is_err());
    }

    #[test]
    fn normalize_keeps_a_nested_root_and_widens_only_exact_duplicates() {
        let f = Fixture::new();
        let outer = f.dir("outer");
        let inner = outer.join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        let other = f.dir("other");
        let roots = normalize(vec![
            LinkedRoot {
                path: inner.clone(),
                access: RootAccess::ReadWrite,
            },
            LinkedRoot {
                path: outer.clone(),
                access: RootAccess::Read,
            },
            LinkedRoot {
                path: other.clone(),
                access: RootAccess::ReadWrite,
            },
            LinkedRoot {
                path: other.clone(),
                access: RootAccess::Read,
            },
        ]);
        // Both survive, each with the access it was granted: the outer stays
        // read-only, so a read-write child cannot widen its parent.
        assert_eq!(
            roots,
            [
                LinkedRoot {
                    path: other,
                    access: RootAccess::ReadWrite
                },
                LinkedRoot {
                    path: outer,
                    access: RootAccess::Read
                },
                LinkedRoot {
                    path: inner,
                    access: RootAccess::ReadWrite
                },
            ]
        );
    }

    #[test]
    fn same_path_matches_canonical_names_and_deleted_directories() {
        let f = Fixture::new();
        let dir = f.dir("gone-soon");
        assert!(same_path(&dir, &dir.join(".")));
        let tricky = f.root.path().canonicalize().unwrap().join("gone-soon");
        assert!(same_path(&dir, &tricky.join("..").join("gone-soon")));
        std::fs::remove_dir_all(&dir).unwrap();
        // The directory is gone — the lexical comparison still recognises the
        // stored grant, so nothing keeps reaching it.
        assert!(same_path(&dir, &dir));
        assert!(!same_path(&dir, &f.dir("elsewhere")));
    }

    #[test]
    fn normalize_skips_directories_that_vanished() {
        let f = Fixture::new();
        let keep = f.dir("keep");
        let roots = normalize(vec![
            LinkedRoot {
                path: f.root.path().join("gone"),
                access: RootAccess::Read,
            },
            LinkedRoot {
                path: keep.clone(),
                access: RootAccess::Read,
            },
        ]);
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].path, keep);
    }

    #[test]
    fn suggest_root_finds_the_nearest_project_marker() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        let proj = base.join("kernel");
        let deep = proj.join("crates/core/src");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(proj.join("Cargo.toml"), "").unwrap();
        assert_eq!(suggest_root(&deep.join("lib.rs")).unwrap(), proj);
        assert!(suggest_root(Path::new("/")).is_none());
    }
}
