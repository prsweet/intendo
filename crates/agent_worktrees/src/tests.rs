mod merging;
mod pushing;
mod removing;
mod starting;
mod trying;
mod working;

use std::fs;
use std::time::Duration;

use smol::block_on;
use tempfile::TempDir;
use util::command::new_command;

use super::*;

/// A project of the user's, with names that need care.
struct Project {
    around: TempDir,
    repository: Repository,
}

fn owner(plan: u64, id: &str) -> BranchOwner {
    BranchOwner {
        plan: PlanId(plan),
        branch: BranchId(id.into()),
    }
}

impl Project {
    fn new() -> Self {
        let around = tempfile::tempdir().unwrap();
        let root = around.path().canonicalize().unwrap().join("my \"shop\"'s");
        fs::create_dir(&root).unwrap();
        init(&root);
        write(&root, "shared.txt", "one\ntwo\nthree\n");
        write(&root, ".gitignore", ".env\nignored/\n");
        save(&root, "First");
        let repository = block_on(Repository::open(root)).unwrap();
        Self { around, repository }
    }

    fn root(&self) -> &Path {
        self.repository.root()
    }

    fn path(&self, name: &str) -> PathBuf {
        self.around.path().canonicalize().unwrap().join(name)
    }

    fn worktrees(&self) -> PathBuf {
        self.path("work trees")
    }

    fn try_branch(&self, id: &str, from: &Base, builds_on: &[BranchPlace]) -> Result<BranchPlace> {
        let worktrees = self.worktrees();
        block_on(
            self.repository
                .start_branch(&worktrees, &owner(1, id), from, builds_on),
        )
    }

    fn branch(&self, id: &str) -> BranchPlace {
        self.try_branch(id, &Base::Project, &[]).unwrap()
    }

    fn step(&self, branch: &BranchPlace, id: &str) -> StepPlace {
        block_on(self.repository.start_step(branch, id, None)).unwrap()
    }

    fn commit(&self, folder: &Path, message: &str) -> bool {
        block_on(self.repository.commit(folder, message)).unwrap()
    }

    fn bring_in(&self, folder: &Path, git_branch: &str) -> BroughtIn {
        block_on(self.repository.bring_in(folder, git_branch)).unwrap()
    }

    fn accept(&self, branch: &BranchPlace, step: &StepPlace, message: &str) {
        block_on(self.repository.accept(branch, step, message, None)).unwrap();
    }

    fn merge(&self, branch: &BranchPlace) -> Result<Merged> {
        block_on(self.repository.merge(branch, "Merge it", None))
    }

    /// One step that writes a file, from its start until it is gone.
    fn do_step(&self, branch: &BranchPlace, id: &str, file: &str, contents: &str) {
        let step = self.step(branch, id);
        write(&step.folder, file, contents);
        self.commit(&step.folder, "Work");
        self.accept(branch, &step, &format!("The {id}"));
        block_on(self.repository.remove_step(branch, &step)).unwrap();
    }

    /// A branch in which one file was written.
    fn branch_with(&self, id: &str, file: &str, contents: &str) -> BranchPlace {
        let branch = self.branch(id);
        self.do_step(&branch, "work", file, contents);
        branch
    }

    fn git_branches(&self) -> String {
        let format = "--format=%(refname:lstrip=2)";
        git(self.root(), &["for-each-ref", format, "refs/heads"])
    }

    /// Waits until nothing is left among the folders of the branches, as they are deleted
    /// in the background.
    fn has_no_folders(&self) -> bool {
        let is_empty = || fs::read_dir(self.worktrees()).unwrap().next().is_none();
        (0..500).any(|_| {
            let is_empty = is_empty();
            if !is_empty {
                std::thread::sleep(Duration::from_millis(10));
            }
            is_empty
        })
    }

    fn is_clean(&self) -> bool {
        git(self.root(), &["status", "--porcelain"]).is_empty()
    }
}

fn try_git(folder: &Path, arguments: &[&str]) -> std::process::Output {
    block_on(
        new_command("git")
            .current_dir(folder)
            .args(["-c", "protocol.file.allow=always"])
            .args(arguments)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output(),
    )
    .unwrap()
}

fn git(folder: &Path, arguments: &[&str]) -> String {
    let output = try_git(folder, arguments);
    assert!(output.status.success(), "git {arguments:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn init(folder: &Path) {
    git(folder, &["init", "--quiet", "--initial-branch=main"]);
    git(folder, &["config", "user.name", "Me"]);
    git(folder, &["config", "user.email", "me@example.com"]);
}

fn write(folder: &Path, file: &str, contents: &str) {
    let path = folder.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn read(folder: &Path, file: &str) -> String {
    fs::read_to_string(folder.join(file)).unwrap()
}

fn save(folder: &Path, message: &str) {
    git(folder, &["add", "--all"]);
    git(folder, &["commit", "--quiet", "-m", message]);
}

fn head(folder: &Path) -> String {
    git(folder, &["rev-parse", "HEAD"])
}

/// The titles of the commits, the newest first, without those of joined branches.
fn titles(folder: &Path, git_branch: &str) -> Vec<String> {
    git(
        folder,
        &["log", "--first-parent", "--format=%s", git_branch],
    )
    .lines()
    .map(str::to_owned)
    .collect()
}

/// A hook of the user's that says it ran, and then succeeds or not.
fn hook(root: &Path, name: &str, succeeds: bool) -> PathBuf {
    let ran = root.join(".git").join(format!("{name}-ran"));
    let path = root.join(".git/hooks").join(name);
    let code = i32::from(!succeeds);
    write(
        root,
        &format!(".git/hooks/{name}"),
        &format!(
            "#!/bin/sh\necho ran > \"$(git rev-parse --git-common-dir)/{name}-ran\"\n\
             echo 'the hook says no' >&2\nexit {code}\n"
        ),
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    ran
}

fn refusal<T: std::fmt::Debug>(result: Result<T>) -> String {
    format!("{:#}", result.unwrap_err())
}

#[test]
fn the_version_of_git_is_read() {
    let version = |line| git_version(line);
    assert_eq!(version("git version 2.54.0 (Apple Git-157)"), Some((2, 54)));
    assert_eq!(version("git version 2.38.GIT"), Some((2, 38)));
    assert_eq!(version("something else"), None);
}

#[test]
fn a_plan_with_two_writers_ends_in_a_clean_project() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    let steps = ["api", "docs"].map(|id| project.step(&branch, id));
    for (step, line) in steps.iter().zip(["ONE", "Eins"]) {
        write(&step.folder, "shared.txt", &format!("{line}\ntwo\nthree\n"));
        assert!(project.commit(&step.folder, "Work"));
    }
    let [api, docs] = &steps;
    project.accept(&branch, api, "The API");
    let files = vec![PathBuf::from("shared.txt")];
    let conflict = BroughtIn::Conflict(files);
    assert_eq!(project.bring_in(&docs.folder, &branch.git_branch), conflict);
    write(&docs.folder, "shared.txt", "ONE Eins\ntwo\nthree\n");
    project.commit(&docs.folder, "Sorted out");
    project.accept(&branch, docs, "The docs");
    for step in &steps {
        block_on(project.repository.remove_step(&branch, step)).unwrap();
    }
    assert_eq!(
        titles(project.root(), &branch.git_branch),
        ["The docs", "The API", "First"]
    );
    assert!(matches!(project.merge(&branch).unwrap(), Merged::Done(_)));
    block_on(project.repository.remove_branch(&branch)).unwrap();

    assert_eq!(read(project.root(), "shared.txt"), "ONE Eins\ntwo\nthree\n");
    assert_eq!(titles(project.root(), "main"), ["Merge it", "First"]);
    assert_eq!(project.git_branches(), "main");
    assert!(project.is_clean());
    assert!(project.has_no_folders());
}

#[test]
fn many_branches_go_their_way_at_the_same_time() {
    let project = Project::new();
    let names = (1..=8).map(|number| format!("pr-{number}"));
    let branches = names.map(|name| project.branch(&name)).collect::<Vec<_>>();
    std::thread::scope(|scope| {
        for branch in &branches {
            let project = &project;
            scope.spawn(move || {
                let name = branch.git_branch.replace('/', "-");
                for number in 1..=3 {
                    let (id, file) = (format!("step-{number}"), format!("{name}-{number}.txt"));
                    project.do_step(branch, &id, &file, &name);
                }
                let title = ["The step-3", "The step-2", "The step-1", "First"];
                assert_eq!(titles(&branch.folder, "HEAD"), title);
            });
        }
    });
    for branch in &branches {
        assert!(matches!(project.merge(branch).unwrap(), Merged::Done(_)));
        block_on(project.repository.remove_branch(branch)).unwrap();
    }
    assert_eq!(project.git_branches(), "main");
    assert_eq!(fs::read_dir(project.root()).unwrap().count(), 3 + 8 * 3);
    assert!(project.is_clean());
    assert!(project.has_no_folders());
}

#[test]
fn everything_goes_on_after_the_project_was_renamed() {
    let project = Project::new();
    let branch = project.branch("pr-1");
    let step = project.step(&branch, "api");
    write(&step.folder, "new.txt", "new");
    let renamed = project.path("store");
    fs::rename(project.root(), &renamed).unwrap();

    let repository = block_on(Repository::open(renamed.clone())).unwrap();
    assert!(block_on(repository.commit(&step.folder, "Work")).unwrap());
    block_on(repository.accept(&branch, &step, "The API", None)).unwrap();
    block_on(repository.remove_step(&branch, &step)).unwrap();
    assert!(matches!(
        block_on(repository.merge(&branch, "Merge it", None)).unwrap(),
        Merged::Done(_)
    ));
    block_on(repository.remove_branch(&branch)).unwrap();
    assert_eq!(read(&renamed, "new.txt"), "new");
}
