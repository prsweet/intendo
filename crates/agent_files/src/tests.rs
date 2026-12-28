use std::fs;

use agent_hub_client::{NewAgent, StepDraft, StepId, StepKind};
use smol::block_on;
use tempfile::TempDir;
use util::command::new_command;

use super::*;

struct Place {
    folder: TempDir,
    home: Home,
}

impl Place {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let home = Home::at(folder.path().join("home of \"me\""));
        Self { folder, home }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().canonicalize().unwrap().join(name)
    }

    fn plain_project(&self, name: &str) -> PathBuf {
        let root = self.path(name);
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn git_project(&self, name: &str) -> PathBuf {
        let root = self.plain_project(name);
        git(&root, &["init", "--quiet"]);
        root
    }

    fn files(&self, root: &Path) -> ProjectFiles {
        self.home.project(root).unwrap()
    }

    /// The name of the project's folder, once something is kept in it.
    fn kept_as(&self, root: &Path) -> String {
        let files = self.files(root);
        files
            .remember(
                Memory::Agent("reviewer"),
                &Fact::found_out("Tests are slow"),
            )
            .unwrap();
        name_of(files.folder())
    }

    fn write(&self, path: &str, contents: &str) -> PathBuf {
        let path = self.home.folder().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, contents).unwrap();
        path
    }

    fn problem(&self, contents: &str) -> String {
        self.write("agents/reviewer/agent.md", contents);
        let found = self.files(&self.plain_project("any")).agents().unwrap();
        assert_eq!(found.items, []);
        found.problems[0].problem.clone()
    }
}

fn git(folder: &Path, arguments: &[&str]) -> String {
    let output = block_on(
        new_command("git")
            .current_dir(folder)
            .args(["-c", "user.name=Me", "-c", "user.email=me@example.com"])
            .args(arguments)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output(),
    )
    .unwrap();
    assert!(output.status.success(), "git {arguments:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn name_of(path: &Path) -> String {
    path.file_name().unwrap().to_str().unwrap().to_owned()
}

fn reviewer() -> AgentFile {
    AgentFile {
        name: "reviewer".into(),
        description: "Reviews: \"a change\" #1".into(),
        program: Program::Cli {
            id: "claude".into(),
            model: Some("opus".into()),
            effort: None,
        },
        instructions: "You look for what breaks.\n\n---\n\nBe kind.".into(),
        for_all_projects: true,
    }
}

fn team() -> SavedTeam {
    let saved = |name: &str, model: Option<&str>| AgentChoice::Saved {
        name: name.into(),
        model: model.map(str::to_owned),
        effort: None,
        why: None,
    };
    let step = |id: &str, kind, after: &[&str]| StepDraft {
        id: StepId(id.into()),
        title: format!("The {id}"),
        task: "Do it.\nAll of it: \"now\"".into(),
        advice: None,
        who: saved("writer", Some("opus")),
        kind,
        after: after.iter().map(|id| StepId((*id).into())).collect(),
    };
    SavedTeam {
        name: "pull-request".into(),
        purpose: "For a pull request".into(),
        manager: Some(saved("lead", None)),
        steps: vec![
            step(
                "api",
                StepKind::Write {
                    check: Some("cargo test".into()),
                },
                &[],
            ),
            step(
                "look",
                StepKind::Review {
                    reviews: StepId("api".into()),
                },
                &["api"],
            ),
            step("docs", StepKind::Read, &[]),
        ],
        limit: 2,
        for_all_projects: false,
    }
}

#[test]
fn the_home_folder_can_be_moved() {
    let user = Some(PathBuf::from("/users/me"));
    let home = |chosen: Option<&str>| {
        let home = Home::from(chosen.map(OsString::from), user.clone()).unwrap();
        home.folder().to_path_buf()
    };
    assert_eq!(home(None), Path::new("/users/me/.intendo"));
    assert_eq!(home(Some("")), Path::new("/users/me/.intendo"));
    assert_eq!(home(Some("/other")), Path::new("/other"));
    assert!(Home::from(None, None).is_err());
}

#[test]
fn looking_writes_nothing() {
    let place = Place::new();
    let root = place.git_project("shop");
    let files = place.files(&root);
    assert_eq!(files.agents().unwrap().items, []);
    assert_eq!(files.teams().unwrap().items, []);
    assert_eq!(files.agent("reviewer").unwrap(), None);
    assert_eq!(files.memory(Memory::Agent("reviewer")).unwrap(), "");
    assert_eq!(files.manager_notes().unwrap(), "");
    assert_eq!(files.setup().unwrap(), None);
    assert!(!place.home.folder().exists());
    assert!(!git(&root, &["config", "--local", "--list"]).contains("intendo"));
}

#[test]
fn an_agent_comes_back_as_it_was_saved() {
    let place = Place::new();
    let files = place.files(&place.plain_project("shop"));
    let own = AgentFile {
        name: "builder".into(),
        program: Program::Command("aider --yes \"now\"".into()),
        instructions: String::new(),
        for_all_projects: false,
        ..reviewer()
    };
    for agent in [&own, &reviewer()] {
        let path = files.save_agent(agent, false).unwrap();
        assert_eq!(files.agent_path(&agent.name).unwrap(), Some(path));
        assert_eq!(files.agent(&agent.name).unwrap().as_ref(), Some(agent));
    }
    let found = files.agents().unwrap();
    assert_eq!(found.items, [own, reviewer()]);
    assert_eq!(found.problems, []);
}

#[test]
fn a_projects_own_agent_comes_before_the_one_for_all() {
    let place = Place::new();
    let shop = place.files(&place.plain_project("shop"));
    let own = AgentFile {
        description: "Only here".into(),
        for_all_projects: false,
        ..reviewer()
    };
    let for_all = shop.save_agent(&reviewer(), false).unwrap();
    let here = shop.save_agent(&own, false).unwrap();
    let other = place.files(&place.plain_project("other"));
    assert_eq!(shop.agents().unwrap().items, [own]);
    assert_eq!(shop.agent_path("reviewer").unwrap(), Some(here.clone()));
    assert_eq!(other.agents().unwrap().items, [reviewer()]);
    assert_eq!(other.agent_path("reviewer").unwrap(), Some(for_all));

    // Another agent must not take its place only because it can't be read.
    fs::write(&here, "nothing").unwrap();
    let found = shop.agents().unwrap();
    assert_eq!((found.items.len(), found.problems.len()), (0, 1));
    assert_eq!(found.problems[0].path, here);
    assert!(shop.agent("reviewer").is_err());

    shop.remove_agent("reviewer").unwrap();
    assert_eq!(shop.agents().unwrap().items, [reviewer()]);
}

#[test]
fn a_file_is_only_written_over_if_asked_to() {
    let place = Place::new();
    let files = place.files(&place.plain_project("shop"));
    files.save_agent(&reviewer(), false).unwrap();
    let other = AgentFile {
        description: "Another".into(),
        ..reviewer()
    };
    let refusal = files.save_agent(&other, false).unwrap_err().to_string();
    assert_eq!(refusal, "there is one called `reviewer` already");
    assert_eq!(files.agent("reviewer").unwrap(), Some(reviewer()));
    files.save_agent(&other, true).unwrap();
    assert_eq!(files.agent("reviewer").unwrap(), Some(other));

    // One that can't be read may hold anything.
    let broken = place.write("agents/reviewer/agent.md", "my own words");
    assert!(files.save_agent(&reviewer(), true).is_err());
    assert_eq!(fs::read_to_string(broken).unwrap(), "my own words");
}

#[test]
fn an_agent_that_is_now_for_all_projects_is_moved() {
    let place = Place::new();
    let files = place.files(&place.plain_project("shop"));
    let own = AgentFile {
        for_all_projects: false,
        ..reviewer()
    };
    let before = files.save_agent(&own, false).unwrap();
    assert!(files.save_agent(&reviewer(), false).is_err());
    let after = files.save_agent(&reviewer(), true).unwrap();
    assert!(!before.exists());
    assert_eq!(files.agent_path("reviewer").unwrap(), Some(after));
    assert_eq!(files.agent("reviewer").unwrap(), Some(reviewer()));
}

#[test]
fn a_change_keeps_what_the_user_wrote() {
    let place = Place::new();
    let files = place.files(&place.plain_project("shop"));
    let written = "---\n# mine\ndescription: 'Reviews'   # short\ncli: claude\n\
                   # the good one\nmodel: opus\n---\n\n  Look closely.  \n\n";
    let path = place.write("agents/reviewer/agent.md", written);
    let mut agent = files.agent("reviewer").unwrap().unwrap();
    let modified = || fs::metadata(&path).unwrap().modified().unwrap();
    let before = modified();
    files.save_agent(&agent, true).unwrap();
    assert_eq!(modified(), before);
    assert_eq!(fs::read_to_string(&path).unwrap(), written);

    agent.program = Program::Cli {
        id: "claude".into(),
        model: Some("sonnet".into()),
        effort: Some("high".into()),
    };
    files.save_agent(&agent, true).unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "---\n# mine\ndescription: 'Reviews'   # short\ncli: claude\n\
         # the good one\nmodel: sonnet\neffort: high\n---\n\n  Look closely.  \n\n"
    );

    agent.instructions = "Look again.".into();
    agent.program = Program::Command("mine --fast".into());
    files.save_agent(&agent, true).unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "---\n# mine\ndescription: 'Reviews'   # short\n# the good one\ncommand: mine --fast\n\
         ---\nLook again.\n"
    );
}

#[test]
fn a_change_is_right_however_the_fields_are_written() {
    let place = Place::new();
    let files = place.files(&place.plain_project("shop"));
    for written in [
        "---\n{description: Reviews, cli: claude, model: opus}\n---\nLook\n",
        "---\r\n\"description\": |\r\n  One\r\n\r\n  two\r\ncli: claude\r\n---\r\nLook\r\n",
        "\u{feff}---\ncli:\n  claude\nmodel:\neffort: high\n---\nLook",
    ] {
        place.write("agents/reviewer/agent.md", written);
        let mut agent = files.agent("reviewer").unwrap().unwrap();
        agent.program = Program::Cli {
            id: "codex".into(),
            model: Some("5.5".into()),
            effort: None,
        };
        files.save_agent(&agent, true).unwrap();
        assert_eq!(files.agent("reviewer").unwrap(), Some(agent), "{written:?}");
    }
}

#[cfg(unix)]
#[test]
fn a_file_that_is_a_link_stays_one() {
    let place = Place::new();
    let files = place.files(&place.plain_project("shop"));
    let path = files.save_agent(&reviewer(), false).unwrap();
    let elsewhere = place.path("dotfiles.md");
    fs::rename(&path, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
    let changed = AgentFile {
        instructions: "Other".into(),
        ..reviewer()
    };
    files.save_agent(&changed, true).unwrap();
    assert!(path.is_symlink());
    assert!(fs::read_to_string(elsewhere).unwrap().ends_with("Other\n"));
}

#[test]
fn a_problem_says_what_is_wrong_and_what_is_allowed() {
    let place = Place::new();
    for (contents, parts) in [
        ("You review", &["start with a line `---`"][..]),
        ("---\ncli: claude\n", &["never end"]),
        (
            "---\ncli: claude\nmodle: opus\n---\n",
            &["`modle`", "`model`", "line 3"],
        ),
        (
            "---\ncli: claude\nmodel: [opus]\n---\n",
            &["string", "line 3"],
        ),
        ("---\n---\n", &["`cli: claude`", "`command`"]),
        ("---\ncli: ''\n---\n", &["empty"]),
        ("---\ncli: claude\ncommand: x\n---\n", &["only one"]),
        (
            "---\ncommand: x\nmodel: opus\n---\n",
            &["only go with `cli`"],
        ),
        (
            "---\nname: other\ncli: claude\n---\n",
            &["`other`", "`reviewer`"],
        ),
    ] {
        let problem = place.problem(contents);
        for part in parts {
            assert!(problem.contains(part), "{part} is not in: {problem}");
        }
    }
}

#[test]
fn a_name_can_not_leave_its_folder_or_differ_only_in_capitals() {
    let place = Place::new();
    let files = place.files(&place.plain_project("shop"));
    let named = |name: &str| AgentFile {
        name: name.into(),
        ..reviewer()
    };
    let path = files
        .save_agent(&named("../../PR Reviewer"), false)
        .unwrap();
    let agents = place.home.folder().join("agents");
    assert_eq!(path, agents.join("pr-reviewer").join("agent.md"));
    assert!(files.save_agent(&named("pr_reviewer"), false).is_err());
    assert!(files.agent("PR reviewer").unwrap().is_some());
    for name in ["", "..", "/", "प्रूफ"] {
        assert!(files.save_agent(&named(name), false).is_err());
        assert_eq!(files.agent(name).unwrap(), None);
        assert_eq!(files.agent_path(name).unwrap(), None);
        assert!(
            files
                .remember(Memory::Agent(name), &Fact::found_out("x"))
                .is_err()
        );
    }

    place.write("agents/My Agent/agent.md", "---\ncli: claude\n---\n");
    let problems = files.agents().unwrap().problems;
    assert_eq!(problems.len(), 1);
    assert!(problems[0].problem.contains("call it `my-agent`"));
}

#[test]
fn an_agent_remembers_each_fact_once_and_only_in_its_project() {
    let place = Place::new();
    let shop = place.files(&place.git_project("shop"));
    shop.save_agent(&reviewer(), false).unwrap();
    let path = shop.memory_path(Memory::Agent("reviewer")).unwrap();
    for fact in [
        "Tests are\nslow",
        "- Tests are slow",
        "-5 is allowed",
        "-5 is allowed",
    ] {
        shop.remember(Memory::Agent("reviewer"), &Fact::on(fact))
            .unwrap();
    }
    assert_eq!(
        shop.memory(Memory::Agent("reviewer")).unwrap(),
        "- Tests are slow\n- -5 is allowed"
    );
    assert!(
        shop.remember(Memory::Agent("reviewer"), &Fact::found_out(" \n"))
            .is_err()
    );

    fs::write(&path, "# My notes\n\nUse `just`").unwrap();
    shop.remember(Memory::Agent("reviewer"), &Fact::found_out("Use `just`"))
        .unwrap();
    shop.remember(Memory::Agent("reviewer"), &Fact::found_out("Ask first"))
        .unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "# My notes\n\nUse `just`\n- Ask first\n"
    );
    let other = place.files(&place.git_project("other"));
    assert_eq!(other.memory(Memory::Agent("reviewer")).unwrap(), "");

    shop.remove_agent("reviewer").unwrap();
    assert!(!path.parent().unwrap().exists());
    assert!(!place.home.folder().join("agents/reviewer").exists());
    let refusal = shop.remove_agent("reviewer").unwrap_err().to_string();
    assert_eq!(refusal, "there is no agent called `reviewer`");
}

#[test]
fn removing_an_agent_leaves_the_users_other_files() {
    let place = Place::new();
    let files = place.files(&place.plain_project("shop"));
    files.save_agent(&reviewer(), false).unwrap();
    let mine = place.write("agents/reviewer/.examples", "mine");
    files.remove_agent("reviewer").unwrap();
    assert!(mine.exists());
    assert_eq!(files.agents().unwrap().items, []);
}

#[test]
fn only_the_end_of_a_long_memory_is_read() {
    let place = Place::new();
    let files = place.files(&place.plain_project("shop"));
    for number in 0..MEMORY_LINES + 5 {
        files
            .remember(
                Memory::Agent("reviewer"),
                &Fact::found_out(&format!("fact {number}")),
            )
            .unwrap();
    }
    let memory = files.memory(Memory::Agent("reviewer")).unwrap();
    assert_eq!(memory.lines().count(), MEMORY_LINES);
    assert!(memory.starts_with("- fact 5\n"));
}

#[test]
fn what_is_learned_about_the_project_is_not_one_agents_own() {
    let place = Place::new();
    let files = place.files(&place.plain_project("shop"));
    files.save_agent(&reviewer(), false).unwrap();
    files
        .remember(Memory::Project, &Fact::found_out("Tests are slow"))
        .unwrap();
    files
        .remember(
            Memory::Agent("reviewer"),
            &Fact::found_out("Look at the theme too"),
        )
        .unwrap();
    assert_eq!(files.memory(Memory::Project).unwrap(), "- Tests are slow");
    files.remove_agent("reviewer").unwrap();
    assert_eq!(files.memory(Memory::Project).unwrap(), "- Tests are slow");
}

#[test]
fn a_decision_of_the_user_takes_the_place_of_the_same_fact() {
    let place = Place::new();
    let files = place.files(&place.plain_project("shop"));
    let keep = |fact: Fact| files.remember(Memory::Project, &fact).unwrap();
    let decided = |day: &str| Fact::decided("No new packages", day.into(), "none");
    keep(Fact::found_out("No new packages"));
    keep(Fact::found_out("Tests are slow"));
    keep(decided("2026-12-27"));
    keep(Fact::found_out("No new packages"));
    keep(decided("2026-12-28"));
    let kept = "- Tests are slow\n- No new packages (decided by the user, 2026-12-27: \"none\")";
    assert_eq!(files.memory(Memory::Project).unwrap(), kept);
    files
        .change_memory(Memory::Project, Some("No new packages"), None)
        .unwrap();
    assert_eq!(files.memory(Memory::Project).unwrap(), "- Tests are slow");
}

#[test]
fn replacing_a_fact_preserves_comments_and_the_order_of_other_lines() {
    let place = Place::new();
    let files = place.files(&place.plain_project("shop"));
    let path = files.project_memory_to_edit().unwrap();
    let before = "- First\r\n<!--\n- Old\n-->\n- Old\n- Last";
    fs::write(&path, before).unwrap();
    let change =
        |quoted, fact: &Fact| files.change_memory(Memory::Project, Some(quoted), Some(fact));
    let new = Fact::decided("New", "2026-12-28".into(), "Choose new");
    assert!(change("Missing", &new).is_err());
    assert!(change("Old", &Fact::found_out(" ")).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), before);
    change("Old", &new).unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        format!("- First\r\n<!--\n- Old\n-->\n- Last\n- {new}\n")
    );
    change("New", &Fact::found_out("First")).unwrap();
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        "- First\r\n<!--\n- Old\n-->\n- Last\n"
    );
}

#[test]
fn concurrent_writers_keep_both_facts() {
    let place = Place::new();
    let root = place.plain_project("shop");
    let writers = [place.files(&root), place.files(&root)];
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for (writer, text) in writers.iter().zip(["First", "Second"]) {
            let start = &start;
            scope.spawn(move || {
                start.wait();
                writer
                    .remember(Memory::Project, &Fact::found_out(text))
                    .unwrap();
            });
        }
    });
    let memory = place.files(&root).memory(Memory::Project).unwrap();
    let mut lines = memory.lines().collect::<Vec<_>>();
    lines.sort();
    assert_eq!(lines, ["- First", "- Second"]);
}

#[cfg(unix)]
#[test]
fn a_failed_replacement_leaves_the_old_decision_in_place() {
    use std::os::unix::fs::PermissionsExt as _;

    let place = Place::new();
    let files = place.files(&place.plain_project("shop"));
    let old = Fact::decided("Old", "2026-12-28".into(), "Keep it");
    files.remember(Memory::Project, &old).unwrap();
    let permissions = fs::metadata(files.folder()).unwrap().permissions();
    fs::set_permissions(files.folder(), fs::Permissions::from_mode(0o555)).unwrap();
    let result = files.change_memory(Memory::Project, Some("Old"), Some(&Fact::found_out("New")));
    fs::set_permissions(files.folder(), permissions).unwrap();
    assert!(result.unwrap_err().to_string().contains("writing"));
    assert_eq!(files.memory(Memory::Project).unwrap(), format!("- {old}"));
}

#[test]
fn only_project_memory_has_history_including_hand_edits_and_deletion() {
    let place = Place::new();
    let files = place.files(&place.plain_project("shop"));
    assert!(!files.save_memory_history().unwrap());
    assert!(!files.folder().exists());
    let branch = files.worktrees().unwrap().join("feature/branch");
    fs::create_dir_all(&branch).unwrap();
    fs::write(branch.join("memory.md"), "private branch").unwrap();
    files
        .remember(Memory::Agent("reviewer"), &Fact::found_out("private"))
        .unwrap();
    files
        .remember(Memory::Project, &Fact::found_out("Keep it simple"))
        .unwrap();
    assert!(files.save_memory_history().unwrap());
    assert!(!files.folder().join(".git").exists());
    assert!(!files.save_memory_history().unwrap());
    let history = |args: &[&str]| {
        let mut all = vec!["--git-dir=.history", "--work-tree=."];
        all.extend_from_slice(args);
        git(files.folder(), &all)
    };
    assert_eq!(
        history(&["log", "-1", "--format=%an <%ae> %s"]),
        "Intendo <memory@intendo.invalid> Keep it simple"
    );
    assert_eq!(
        history(&["ls-tree", "-r", "--name-only", "HEAD"]),
        "memory.md"
    );
    let path = files.memory_path(Memory::Project).unwrap();
    fs::write(&path, "- Keep it simple\n- A hand edit\n").unwrap();
    history(&["add", "--", "project.toml"]);
    assert!(files.save_memory_history().unwrap());
    assert_eq!(history(&["log", "-1", "--format=%s"]), "A hand edit");
    assert_eq!(
        history(&["ls-tree", "-r", "--name-only", "HEAD"]),
        "memory.md"
    );
    assert_eq!(
        history(&["show", "HEAD:memory.md"]),
        "- Keep it simple\n- A hand edit"
    );
    fs::remove_file(&path).unwrap();
    assert!(files.save_memory_history().unwrap());
    assert!(!files.save_memory_history().unwrap());
    assert!(!path.exists());
    assert_eq!(history(&["ls-tree", "-r", "--name-only", "HEAD"]), "");
    assert_eq!(history(&["show", "HEAD~2:memory.md"]), "- Keep it simple");
}

#[test]
fn the_recap_compares_committed_memory_at_the_cutoff_with_what_still_holds() {
    let place = Place::new();
    let files = place.files(&place.plain_project("shop"));
    assert!(files.memory_since(0).unwrap().is_empty());
    let path = files.project_memory_to_edit().unwrap();
    let commit = |seconds: u64, contents: &str| {
        fs::write(&path, contents).unwrap();
        assert!(files.save_memory_history().unwrap());
        let output = block_on(
            new_command("git")
                .current_dir(files.folder())
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap())
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_COMMITTER_DATE", format!("@{seconds} +0000"))
                .args(["--git-dir=.history", "--work-tree=."])
                .args([
                    "-c",
                    "user.name=Intendo",
                    "-c",
                    "user.email=memory@intendo.invalid",
                ])
                .args([
                    "-c",
                    "core.hooksPath=/dev/null",
                    "commit",
                    "--amend",
                    "--no-edit",
                ])
                .output(),
        )
        .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    let start = 1_700_000_000;
    commit(start, "- Old\n- Same\n- Promote\n");
    assert!(files.memory_since(start * 1_000).unwrap().is_empty());
    assert_eq!(files.memory_since(start * 1_000 - 1).unwrap().len(), 3);
    commit(
        start + 1,
        "- Intermediate\n- Same\n- Promote\n- First addition\n",
    );
    let decision = Fact::decided("Promote", "2026-12-28".into(), "Make it so");
    commit(
        start + 2,
        &format!("- New\n<!-- private -->\n- Same\n- {decision}\n- First addition\n"),
    );
    fs::write(&path, "- Uncommitted\n").unwrap();
    assert_eq!(
        files.memory_since(start * 1_000).unwrap(),
        [
            decision,
            Fact::found_out("New"),
            Fact::found_out("First addition")
        ]
    );
    fs::remove_file(&path).unwrap();
    assert!(files.save_memory_history().unwrap());
    assert!(files.memory_since(0).unwrap().is_empty());
    assert!(!path.exists());
}

#[test]
fn unchanged_memory_leaves_everything_in_history_untouched() {
    fn record(folder: &Path, times: &mut BTreeMap<PathBuf, std::time::SystemTime>) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let metadata = path.metadata().unwrap();
            if metadata.is_dir() {
                record(&path, times);
            }
            times.insert(path, metadata.modified().unwrap());
        }
    }

    let place = Place::new();
    let files = place.files(&place.plain_project("shop"));
    files
        .remember(Memory::Project, &Fact::found_out("Keep this"))
        .unwrap();
    assert!(files.save_memory_history().unwrap());
    let history = files.folder().join(".history");
    File::options()
        .write(true)
        .open(history.join("index"))
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH)
        .unwrap();
    let mut before = BTreeMap::new();
    record(&history, &mut before);
    assert!(!files.save_memory_history().unwrap());
    let mut after = BTreeMap::new();
    record(&history, &mut after);
    assert_eq!(before, after);
}

#[test]
fn two_hubs_record_the_same_edit_only_once() {
    let place = Place::new();
    let root = place.plain_project("shop");
    let files = place.files(&root);
    files
        .remember(Memory::Project, &Fact::found_out("First"))
        .unwrap();
    files.save_memory_history().unwrap();
    let other = place.files(&root);
    files
        .remember(Memory::Project, &Fact::found_out("Second"))
        .unwrap();
    let start = std::sync::Barrier::new(2);
    let results = std::thread::scope(|scope| {
        let writers = [&files, &other].map(|writer| {
            let start = &start;
            scope.spawn(move || {
                start.wait();
                writer.save_memory_history()
            })
        });
        writers.map(|writer| writer.join().unwrap())
    });
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(result, Ok(true)))
            .count(),
        1,
        "{results:?}"
    );
    assert!(!files.save_memory_history().unwrap());
    assert_eq!(
        git(
            files.folder(),
            &[
                "--git-dir=.history",
                "--work-tree=.",
                "rev-list",
                "--count",
                "HEAD"
            ]
        ),
        "2"
    );
}

#[test]
fn a_leftover_git_lock_does_not_stop_the_next_decision() {
    let place = Place::new();
    let files = place.files(&place.plain_project("shop"));
    files
        .remember(Memory::Project, &Fact::found_out("First"))
        .unwrap();
    files.save_memory_history().unwrap();
    let lock = files.folder().join(".history/index.lock");
    fs::write(&lock, "").unwrap();
    files
        .remember(Memory::Project, &Fact::found_out("Second"))
        .unwrap();
    assert!(files.save_memory_history().is_err());
    assert_eq!(files.memory(Memory::Project).unwrap(), "- First\n- Second");
    fs::remove_file(lock).unwrap();
    assert!(files.save_memory_history().unwrap());
}

#[test]
fn missing_git_leaves_the_memory_file_alone() {
    // Only the child can change PATH while other tests use Git.
    if std::env::var_os("PATH").is_some_and(|path| path.is_empty()) {
        let place = Place::new();
        let files = place.files(&place.plain_project("shop"));
        files
            .remember(Memory::Project, &Fact::found_out("Keep this"))
            .unwrap();
        assert!(files.save_memory_history().is_err());
        assert_eq!(files.memory(Memory::Project).unwrap(), "- Keep this");
        return;
    }
    let child = block_on(
        new_command(std::env::current_exe().unwrap())
            .env("PATH", "")
            .args(["--exact", "tests::missing_git_leaves_the_memory_file_alone"])
            .output(),
    )
    .unwrap();
    assert!(child.status.success(), "{child:?}");
}

#[test]
fn an_example_in_a_comment_is_no_fact() {
    let place = Place::new();
    let files = place.files(&place.plain_project("shop"));
    let path = files.project_memory_to_edit().unwrap();
    let explained = "<!-- Such as:\n- Tests are slow\n-->\n";
    fs::write(&path, explained).unwrap();
    let kept = || fs::read_to_string(&path).unwrap();
    let fact = Fact::found_out("Tests are slow");
    files.remember(Memory::Project, &fact).unwrap();
    assert_eq!(kept(), format!("{explained}- Tests are slow\n"));
    let decided = Fact::decided("Tests are slow", "today".into(), "so be it");
    files.remember(Memory::Project, &decided).unwrap();
    assert_eq!(kept(), format!("{explained}- {decided}\n"));
    files
        .change_memory(Memory::Project, Some("Tests are slow"), None)
        .unwrap();
    assert_eq!(kept(), explained);
}

#[test]
fn what_explains_an_empty_file_is_only_for_the_user() {
    let place = Place::new();
    let files = place.files(&place.plain_project("shop"));
    let path = files.project_memory_to_edit().unwrap();
    assert_eq!(path, files.folder().join("memory.md"));
    assert!(
        fs::read_to_string(&path)
            .unwrap()
            .contains("one fact on a line")
    );
    assert_eq!(files.memory(Memory::Project).unwrap(), "");

    files
        .remember(Memory::Project, &Fact::found_out("Tests are slow"))
        .unwrap();
    assert_eq!(files.memory(Memory::Project).unwrap(), "- Tests are slow");

    files
        .remember(Memory::Project, &Fact::found_out("Mail is off"))
        .unwrap();
    files
        .change_memory(Memory::Project, Some("Tests are"), None)
        .unwrap();
    assert_eq!(files.memory(Memory::Project).unwrap(), "- Mail is off");
    assert!(
        files
            .change_memory(Memory::Project, Some("Tests are"), None)
            .is_err()
    );
    assert!(
        fs::read_to_string(&path)
            .unwrap()
            .contains("one fact on a line")
    );

    fs::write(&path, "- Mine\n").unwrap();
    files.project_memory_to_edit().unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "- Mine\n");
}

#[test]
fn a_team_comes_back_as_it_was_saved() {
    let place = Place::new();
    let files = place.files(&place.plain_project("shop"));
    let path = files.save_team(&team(), false).unwrap();
    assert_eq!(files.team_path("pull-request").unwrap(), Some(path.clone()));
    assert_eq!(files.teams().unwrap().items, [team()]);
    assert!(files.save_team(&team(), false).is_err());

    let notes = fs::read_to_string(&path).unwrap() + "\nWhy it is like this.\n";
    fs::write(&path, &notes).unwrap();
    let smaller = SavedTeam { limit: 1, ..team() };
    files.save_team(&smaller, true).unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        notes.replace("limit: 2", "limit: 1")
    );
    files.remove_team("pull-request").unwrap();
    assert_eq!(files.team_path("pull-request").unwrap(), None);
    assert!(files.remove_team("pull-request").is_err());
}

#[test]
fn a_team_can_be_written_by_hand() {
    let place = Place::new();
    let files = place.files(&place.plain_project("shop"));
    let step = "---\nsteps:\n- id: look\n  title: Look\n  task: Look\n  who: {name: writer}\n";
    place.write("teams/small.md", &format!("{step}  does: read\n---\n"));
    let small = files.teams().unwrap().items.remove(0);
    assert_eq!((small.limit, small.manager), (3, None));
    assert_eq!(small.steps[0].kind, StepKind::Read);

    for (rest, part) in [
        ("  does: review\n", "name the step that it `reviews`"),
        ("  does: read\n  check: x\n", "only goes with `does: write`"),
        (
            "  does: write\n  reviews: x\n",
            "only goes with `does: review`",
        ),
        ("  does: dance\n", "`write`"),
        ("  does: read\nlimit: 0\n", "1 at least"),
    ] {
        place.write("teams/small.md", &format!("{step}{rest}---\n"));
        let problem = files.teams().unwrap().problems[0].problem.clone();
        assert!(problem.contains(part), "{part} is not in: {problem}");
    }
}

#[test]
fn a_team_names_its_new_agents_once_they_are_saved() {
    let place = Place::new();
    let files = place.files(&place.plain_project("shop"));
    let with_new = SavedTeam {
        manager: Some(AgentChoice::New(NewAgent {
            name: "reviewer".into(),
            cli: "claude".into(),
            model: Some("opus".into()),
            effort: None,
            instructions: "Look".into(),
            why: "Nobody else".into(),
        })),
        ..team()
    };
    assert!(files.save_team(&with_new, false).is_err());
    files.save_agent(&reviewer(), false).unwrap();
    files.save_team(&with_new, false).unwrap();
    assert_eq!(
        files.teams().unwrap().items[0].manager,
        Some(AgentChoice::saved("reviewer"))
    );
}

#[test]
fn a_git_project_keeps_its_files_when_it_is_moved() {
    let place = Place::new();
    let before = place.git_project("shop");
    assert_eq!(place.kept_as(&before), "shop");
    let settings = place.files(&before).folder().join("project.toml");
    let written = fs::read_to_string(&settings).unwrap() + "setup = \"npm ci\" # slow\n";
    fs::write(&settings, &written).unwrap();

    let after = place.path("it's a \"store\"");
    fs::rename(&before, &after).unwrap();
    let files = place.files(&after);
    assert_eq!(name_of(files.folder()), "shop");
    assert_eq!(
        files.memory(Memory::Agent("reviewer")).unwrap(),
        "- Tests are slow"
    );
    assert_eq!(files.setup().unwrap().as_deref(), Some("npm ci"));
    files.save_run(" npm start ").unwrap();
    let run = files.run().unwrap();
    assert_eq!(run.saved.as_deref(), Some("npm start"));
    let changed = fs::read_to_string(&settings).unwrap();
    assert!(changed.contains("setup = \"npm ci\" # slow\n"));
    assert!(!changed.contains(before.to_str().unwrap()));

    // The place is free for another project now.
    assert_eq!(place.kept_as(&place.git_project("shop")), "shop-2");
    assert_eq!(place.kept_as(&after), "shop");
}

#[test]
fn a_copy_of_a_project_gets_files_of_its_own() {
    let place = Place::new();
    let shop = place.git_project("shop");
    assert_eq!(place.kept_as(&shop), "shop");
    let copy = place.path("copy/shop");
    fs::create_dir_all(copy.join(".git")).unwrap();
    git(&copy, &["init", "--quiet"]);
    fs::copy(shop.join(".git/config"), copy.join(".git/config")).unwrap();

    assert_eq!(
        place
            .files(&copy)
            .memory(Memory::Agent("reviewer"))
            .unwrap(),
        ""
    );
    assert_eq!(place.kept_as(&copy), "shop-2");
    assert_eq!(place.kept_as(&shop), "shop");
    assert_eq!(place.kept_as(&copy), "shop-2");
}

#[test]
fn worktrees_of_a_repository_share_its_files() {
    let place = Place::new();
    let shop = place.git_project("shop");
    git(
        &shop,
        &["commit", "--quiet", "--allow-empty", "-m", "First"],
    );
    let linked = place.path("linked");
    git(
        &shop,
        &["worktree", "add", "--quiet", linked.to_str().unwrap()],
    );
    assert_eq!(place.kept_as(&linked), "shop");
    assert_eq!(place.files(&shop), place.files(&linked));
}

#[test]
fn projects_without_git_are_known_by_their_path() {
    let place = Place::new();
    let one = place.plain_project("one/notes");
    let two = place.plain_project("two/Notes");
    assert_eq!(place.kept_as(&one), "notes");
    assert_eq!(place.kept_as(&two), "notes-2");
    assert_eq!(place.kept_as(&one), "notes");

    // It stays the same project when it becomes a repository.
    git(&two, &["init", "--quiet"]);
    assert_eq!(place.kept_as(&two), "notes-2");
    assert_eq!(git(&two, &["config", "intendo.project"]), "notes-2");
}

#[test]
fn a_project_can_not_name_a_folder_outside() {
    let place = Place::new();
    let root = place.git_project("shop");
    git(&root, &["config", "intendo.project", "../../elsewhere"]);
    assert_eq!(place.kept_as(&root), "shop");
}

#[test]
fn two_projects_of_one_name_have_their_own_notes() {
    let place = Place::new();
    let roots = ["one/shop", "two/shop"].map(|name| place.plain_project(name));
    for root in &roots {
        let path = place.files(root).manager_notes_to_edit().unwrap();
        fs::write(path, root.to_str().unwrap()).unwrap();
    }
    for root in &roots {
        let notes = place.files(root).manager_notes().unwrap();
        assert_eq!(notes, root.to_str().unwrap());
    }
}

#[test]
fn a_folder_that_another_project_got_meanwhile_is_left_alone() {
    let place = Place::new();
    let late = place.files(&place.plain_project("one/shop"));
    let first = place.plain_project("two/shop");
    assert_eq!(place.kept_as(&first), "shop");
    assert!(
        late.remember(Memory::Agent("reviewer"), &Fact::found_out("Mine"))
            .is_err()
    );
    assert_eq!(
        place
            .files(&first)
            .memory(Memory::Agent("reviewer"))
            .unwrap(),
        "- Tests are slow"
    );
}

#[test]
fn worktrees_go_where_the_user_wants_them() {
    let place = Place::new();
    let files = place.files(&place.plain_project("shop"));
    assert_eq!(files.worktrees().unwrap(), files.folder().join("worktrees"));
    let config = |line: &str| {
        place.write("config.toml", line);
        files.worktrees()
    };
    assert_eq!(
        config("worktrees = \"/other place\"").unwrap(),
        Path::new("/other place/shop")
    );
    assert_eq!(
        config("worktrees = \"~/work\"").unwrap(),
        std::env::home_dir().unwrap().join("work/shop")
    );
    assert_eq!(config("").unwrap(), files.folder().join("worktrees"));
    assert!(config("worktrees = \"work\"").is_err());
    assert!(config("worktree = \"/work\"").is_err());
}

#[test]
fn herdrs_templates_are_brought_over_once() {
    let place = Place::new();
    let shop = place.git_project("shop");
    let templates = place.path("templates");
    fs::create_dir_all(&templates).unwrap();
    let template = |name: &str, contents: &str| fs::write(templates.join(name), contents).unwrap();
    template(
        "orc.md",
        "---\ndescription: Plans: all of it\ncommand: claude --model opus\n---\nYou plan.\n",
    );
    template(
        "my_tool.md",
        "---\ncommand: claude --model opus --verbose\n---\n",
    );
    template("My-Tool.md", "---\ncommand: codex\n---\n");
    template(
        "here.md",
        &format!(
            "---\ncommand: codex\nintendo-project: {}\n---\nOnly here\n",
            shop.display()
        ),
    );
    template("broken.md", "command: claude");
    place.home.bring_over(&templates).unwrap();

    let files = place.files(&shop);
    let agent = |name: &str| files.agent(name).unwrap().unwrap();
    let cli = |id: &str, model: Option<&str>| Program::Cli {
        id: id.into(),
        model: model.map(str::to_owned),
        effort: None,
    };
    assert_eq!(
        agent("orc"),
        AgentFile {
            name: "orc".into(),
            description: "Plans: all of it".into(),
            program: cli("claude", Some("opus")),
            instructions: "You plan.".into(),
            for_all_projects: true,
        }
    );
    assert_eq!(agent("my-tool").program, cli("codex", None));
    assert_eq!(
        agent("my-tool-2").program,
        Program::Command("claude --model opus --verbose".into())
    );
    assert!(!agent("here").for_all_projects);
    assert_eq!(files.agents().unwrap().items.len(), 4);
    let other = place.files(&place.plain_project("other"));
    assert_eq!(other.agent("here").unwrap(), None);
    assert!(templates.join("orc.md").exists());

    files.remove_agent("orc").unwrap();
    place.home.bring_over(&templates).unwrap();
    assert_eq!(files.agent("orc").unwrap(), None);
}

#[test]
fn nothing_to_bring_over_is_done_too() {
    let place = Place::new();
    let templates = place.path("none");
    place.home.bring_over(&templates).unwrap();
    place.home.bring_over(&templates).unwrap();
    assert_eq!(fs::read_dir(place.home.folder()).unwrap().count(), 1);
}

#[test]
fn a_project_is_claimed_by_many_at_once() {
    let place = Place::new();
    let root = place.git_project("shop");
    let files = place.files(&root);
    std::thread::scope(|scope| {
        let claims = (0..12)
            .map(|_| scope.spawn(|| files.worktrees()))
            .collect::<Vec<_>>();
        for claim in claims {
            claim.join().unwrap().unwrap();
        }
    });
}

#[test]
fn rules_weigh_as_much_as_all_that_they_include() {
    let place = Place::new();
    let root = place.plain_project("shop");
    assert_eq!(place.files(&root).rules(), None);
    assert_eq!(place.files(&root).rule_files(), Vec::<PathBuf>::new());

    let write = |path: &str, text: &str| {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    let words = "word ".repeat(600);
    write("AGENTS.md", &words);
    // Two files that include each other, one that is not there, and what only looks alike.
    write(
        "CLAUDE.md",
        "@AGENTS.md See @docs/style.md. @missing.md @docs",
    );
    write("docs/style.md", &format!("@../CLAUDE.md\n{words}"));
    let rules = place.files(&root).rules().unwrap();
    assert_eq!(rules.file, Path::new("CLAUDE.md"));
    assert!((2_000..2_100).contains(&rules.tokens), "{}", rules.tokens);
    assert!(!rules.are_heavy());
    let names = place.files(&root).rule_files();
    assert!(names.contains(&root.join("docs/style.md")), "{names:?}");

    write("AGENTS.md", &words.repeat(12));
    let rules = place.files(&root).rules().unwrap();
    assert!(rules.are_heavy());
}
