//! Which project a folder belongs to: its git repository, worktrees included,
//! or the folder itself outside of git.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

const MAX_PROJECT_SLUG_LEN: usize = 32;

/// Where agents work together. They only see others in the same one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    root: PathBuf,
    id: String,
}

impl Project {
    pub fn of(directory: &Path) -> Project {
        let canonical = canonicalize_best_effort(directory);
        let (root, identity_path) =
            find_git_project(&canonical).unwrap_or_else(|| (canonical.clone(), canonical.clone()));
        let root = canonicalize_best_effort(&root);
        let identity_path = canonicalize_best_effort(&identity_path);
        let id = make_project_id(&root, &identity_path);
        Project { root, id }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn contains(&self, path: &Path) -> bool {
        Project::of(path).id == self.id
    }
}

fn find_git_project(start: &Path) -> Option<(PathBuf, PathBuf)> {
    let mut current = if start.is_file() {
        start.parent()?
    } else {
        start
    };

    loop {
        let dot_git = current.join(".git");
        if let Ok(metadata) = std::fs::metadata(&dot_git) {
            if metadata.is_dir() {
                return Some((current.to_path_buf(), dot_git));
            }
            if metadata.is_file() {
                let text = std::fs::read_to_string(&dot_git).ok()?;
                let raw_gitdir = text.trim().strip_prefix("gitdir:")?.trim();
                let gitdir_path = Path::new(raw_gitdir);
                let git_dir = if gitdir_path.is_absolute() {
                    gitdir_path.to_path_buf()
                } else {
                    current.join(gitdir_path)
                };
                let common_dir = read_common_dir(&git_dir).unwrap_or(git_dir);
                let common_dir = canonicalize_best_effort(&common_dir);
                let root = if common_dir.file_name() == Some(OsStr::new(".git")) {
                    common_dir
                        .parent()
                        .map_or_else(|| current.to_path_buf(), Path::to_path_buf)
                } else {
                    current.to_path_buf()
                };
                return Some((root, common_dir));
            }
        }
        current = current.parent()?;
    }
}

fn read_common_dir(git_dir: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(git_dir.join("commondir")).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = Path::new(trimmed);
    Some(if path.is_absolute() {
        path.to_path_buf()
    } else {
        git_dir.join(path)
    })
}

fn canonicalize_best_effort(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn make_project_id(root: &Path, identity_path: &Path) -> String {
    let slug = root
        .file_name()
        .and_then(|name| name.to_str())
        .map(slugify_project_name)
        .filter(|slug| !slug.is_empty())
        .unwrap_or_else(|| "project".to_owned());
    let hash = fnv1a_64(path_bytes(identity_path));
    format!("{slug}-{hash:016x}")
}

fn slugify_project_name(name: &str) -> String {
    let mut slug = String::with_capacity(name.len().min(MAX_PROJECT_SLUG_LEN));
    let mut pending_dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            if pending_dash && !slug.is_empty() {
                if slug.len() >= MAX_PROJECT_SLUG_LEN {
                    break;
                }
                slug.push('-');
            }
            if slug.len() >= MAX_PROJECT_SLUG_LEN {
                break;
            }
            slug.push(ch.to_ascii_lowercase());
            pending_dash = false;
        } else if !slug.is_empty() {
            pending_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    slug
}

pub(crate) fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3u64);
    }
    hash
}

#[cfg(unix)]
fn path_bytes(path: &Path) -> &[u8] {
    use std::os::unix::ffi::OsStrExt as _;
    path.as_os_str().as_bytes()
}

#[cfg(not(unix))]
fn path_bytes(path: &Path) -> &[u8] {
    path.as_os_str().as_encoded_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_resolves_git_worktrees_and_plain_folders_without_spawning_git() {
        let temp = tempfile::tempdir().expect("tempdir");
        let main = temp.path().join("my-repo");
        let sub = main.join("src").join("nested");
        let linked = temp.path().join("my-repo-wt");
        let other = temp.path().join("other-folder");
        let other_sub = other.join("child");

        std::fs::create_dir_all(main.join(".git").join("worktrees").join("wt"))
            .expect("mkdir gitdir");
        std::fs::create_dir_all(&sub).expect("mkdir sub");
        std::fs::create_dir_all(&linked).expect("mkdir linked");
        std::fs::create_dir_all(&other_sub).expect("mkdir other sub");

        let wt_gitdir = main.join(".git").join("worktrees").join("wt");
        std::fs::write(
            linked.join(".git"),
            format!("gitdir: {}\n", wt_gitdir.display()),
        )
        .expect("write .git file");
        std::fs::write(wt_gitdir.join("commondir"), "../..\n").expect("write commondir");

        let main_project = Project::of(&main);
        let sub_project = Project::of(&sub);
        let linked_project = Project::of(&linked);
        let other_project = Project::of(&other);

        assert_eq!(main_project.id(), sub_project.id());
        assert_eq!(main_project.id(), linked_project.id());
        assert_eq!(
            linked_project.root(),
            main.canonicalize().expect("canon main")
        );
        assert!(main_project.contains(&linked));
        assert!(main_project.contains(&sub));
        assert!(!main_project.contains(&other));
        assert!(!other_project.contains(&other_sub));
        assert!(main_project.id().starts_with("my-repo-"));
        assert_eq!(main_project.id().len(), "my-repo-".len() + 16);

        // Two distinct repos with the same leaf name must get distinct ids.
        let copy_a = temp.path().join("a").join("app");
        let copy_b = temp.path().join("b").join("app");
        std::fs::create_dir_all(copy_a.join(".git")).expect("mkdir copy_a");
        std::fs::create_dir_all(copy_b.join(".git")).expect("mkdir copy_b");
        assert_ne!(Project::of(&copy_a).id(), Project::of(&copy_b).id());
    }
}
