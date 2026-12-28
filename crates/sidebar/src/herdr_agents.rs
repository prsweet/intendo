//! INTENDO: what runs in Herdr, listed with the project it belongs to: first the
//! project manager and the branches, as the hub knows them, then the user's own
//! agents, each with the helpers that it started below it.

mod outdated;
mod rows;
mod tree;

use agent_hub_client::{BranchId, NameAgent, PROJECT_LABEL, PlanId, Project, Standing};
use agent_hub_store::{AgentHubStore, ProjectAgents, branch_of_terminal, given_name};
use agent_launch::AgentCli;
use agent_ui::{agents_are_terminals, is_agent};
use gpui::Subscription;
use hc_terminal::{HcTerminals, TerminalRecord, still_title};

use super::*;

pub(super) use rows::extend_terminal_menu;

#[derive(Clone)]
pub(super) struct HerdrRow {
    pub(super) opens: Opens,
    text: RowText,
    /// `None` for an agent that waits for its next task.
    standing: Option<Standing>,
    /// How many agents it is under.
    depth: usize,
    /// Of the project it is listed with. Otherwise it opens in the active one.
    workspace: Option<Entity<Workspace>>,
    /// The first of those that belong to no project here.
    starts_section: bool,
    branch_count: usize,
    /// The last of the team, with the user's own agents below it.
    ends_team: bool,
}

/// What a click on a row shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Opens {
    ProjectManager,
    Branch(PlanId, BranchId),
    /// Whoever tries it out, or the project manager while nobody does.
    TryOut {
        id: PlanId,
        runner: Option<String>,
    },
    Agent {
        address: String,
    },
}

/// Who it is, and below that what it does.
#[derive(Clone, Default)]
struct RowText {
    name: SharedString,
    detail: Option<SharedString>,
    name_highlights: Vec<usize>,
    detail_highlights: Vec<usize>,
}

impl RowText {
    fn new(name: impl Into<SharedString>, detail: Option<impl Into<SharedString>>) -> Self {
        Self {
            name: name.into(),
            detail: detail.map(Into::into),
            ..Self::default()
        }
    }

    /// With what matches marked, or `None` if nothing does.
    fn matching(mut self, query: &str) -> Option<Self> {
        if query.is_empty() {
            return Some(self);
        }
        let name = fuzzy_match_positions(query, &self.name);
        let detail = self
            .detail
            .as_deref()
            .and_then(|detail| fuzzy_match_positions(query, detail));
        if name.is_none() && detail.is_none() {
            return None;
        }
        self.name_highlights = name.unwrap_or_default();
        self.detail_highlights = detail.unwrap_or_default();
        Some(self)
    }
}

impl HerdrRow {
    pub(super) fn shape(&self) -> EntryShape {
        EntryShape::Herdr {
            opens: self.opens.clone(),
            starts_section: self.starts_section,
            starts_branches: self.branch_count > 0,
            ends_team: self.ends_team,
            has_detail: self.text.detail.is_some(),
        }
    }

    #[cfg(test)]
    pub(super) fn for_test(&self) -> String {
        format!("{}{}", "  ".repeat(self.depth + 1), self.text.name)
    }
}

/// The open projects and what the hub knows about them.
#[derive(Default)]
pub(super) struct FollowedProjects {
    projects: Vec<FollowedProject>,
    /// The project of every folder that an agent is in. Finding out reads files, so
    /// it is remembered.
    ids: HashMap<PathBuf, String>,
}

struct FollowedProject {
    key: ProjectGroupKey,
    directory: PathBuf,
    id: String,
    agents: Entity<ProjectAgents>,
    _subscription: Subscription,
}

impl Sidebar {
    /// Follows the projects that are open now and the folders that agents are in.
    pub(super) fn follow_projects(&mut self, cx: &mut Context<Self>) {
        let store = AgentHubStore::try_global(cx).filter(|_| agents_are_terminals(cx));
        let (Some(store), Some(multi_workspace)) = (store, self.multi_workspace.upgrade()) else {
            self.followed_projects = FollowedProjects::default();
            return;
        };
        let keys = multi_workspace.read(cx).project_group_keys();
        let followed = &mut self.followed_projects;
        followed.projects.retain(|known| keys.contains(&known.key));
        for key in keys {
            if key.host().is_some() || followed.projects.iter().any(|known| known.key == key) {
                continue;
            }
            let Some(directory) = key.path_list().paths().first().cloned() else {
                continue;
            };
            let agents = store.update(cx, |store, cx| store.project(&directory, cx));
            followed.projects.push(FollowedProject {
                id: Project::of(&directory).id().to_owned(),
                _subscription: cx.observe(&agents, |this, _, cx| this.update_entries(cx)),
                key,
                directory,
                agents,
            });
        }
        if let Some(terminals) = HcTerminals::try_global(cx) {
            for directory in terminals.read(cx).records().filter_map(directory) {
                if !followed.ids.contains_key(directory) {
                    let id = Project::of(directory).id().to_owned();
                    followed.ids.insert(directory.to_owned(), id);
                }
            }
        }
    }
}

impl Sidebar {
    fn chat_in(&self, terminal_id: TerminalId, cx: &App) -> Option<TerminalRecord> {
        let terminals = HcTerminals::try_global(cx)?.read(cx);
        terminals.record(&terminal_id.to_key_string()).cloned()
    }

    /// Whoever leads the project can name a chat too, so the window may know an older name.
    pub(super) fn name_of_chat(&self, terminal_id: TerminalId, cx: &App) -> Option<SharedString> {
        let record = self.chat_in(terminal_id, cx)?;
        given_name(&record).map(|name| name.to_owned().into())
    }

    /// Tells the hub what the user calls a chat now, so that the other agents know it.
    pub(super) fn name_chat(
        &self,
        terminal_id: TerminalId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let record = self.chat_in(terminal_id, cx);
        let Some(record) = record.filter(|record| agent_cli(record).is_some()) else {
            return;
        };
        let name = self.rename_editor.read(cx).text(cx).trim().to_owned();
        let is_known = match given_name(&record) {
            Some(known) => name == known,
            None => name.is_empty() || name == text_of(&record).name.as_ref(),
        };
        let Some(workspace) = self.active_workspace(cx).filter(|_| !is_known) else {
            return;
        };
        let call = NameAgent {
            agent: record.address,
            name,
            part: None,
            leaves: false,
        };
        agent_hub_store::call(call, cx).detach_and_notify_err(workspace.downgrade(), window, cx);
    }
}

impl FollowedProjects {
    /// The closest project that `directory` is in, or else the one with the same
    /// repository, as for a worktree somewhere else.
    fn project_of(&self, directory: &Path) -> Option<&ProjectGroupKey> {
        let around = self
            .projects
            .iter()
            .filter(|project| directory.starts_with(&project.directory))
            .max_by_key(|project| project.directory.components().count());
        let id = self.ids.get(directory);
        around
            .or_else(|| self.projects.iter().find(|project| Some(&project.id) == id))
            .map(|project| &project.key)
    }

    /// Those who are part of a plan, and the user's terminals on the page of a branch.
    /// They are listed as the tree and not one by one.
    fn in_tree<'a>(&'a self, terminals: &'a HcTerminals, cx: &'a App) -> HashSet<&'a str> {
        let agents = self
            .projects
            .iter()
            .flat_map(|project| project.agents.read(cx).agents())
            .filter(|agent| agent.seat.is_some())
            .map(|agent| agent.address.as_str());
        let in_branches = terminals
            .records()
            .filter(|record| {
                branch_of_terminal(record)
                    .is_some_and(|(plan, branch)| self.lists_branch(plan, &branch, cx))
            })
            .map(|record| record.address.as_str());
        agents.chain(in_branches).collect()
    }

    fn lists_branch(&self, plan: PlanId, branch: &BranchId, cx: &App) -> bool {
        self.projects
            .iter()
            .filter_map(|project| project.agents.read(cx).state())
            .flat_map(tree::branches)
            .any(|(listed_plan, listed)| listed_plan.id == plan && listed.id == *branch)
    }

    fn tree(&self, key: &ProjectGroupKey, cx: &App) -> Vec<tree::TreeRow> {
        self.projects
            .iter()
            .find(|project| project.key == *key)
            .and_then(|project| project.agents.read(cx).state())
            .map(tree::rows)
            .unwrap_or_default()
    }
}

fn standing_of(record: &TerminalRecord) -> Option<Standing> {
    match record.status.as_deref()? {
        "blocked" => Some(Standing::NeedsYou),
        "error" => Some(Standing::Failed),
        "working" => Some(Standing::Working),
        "done" => Some(Standing::Done),
        _ => None,
    }
}

fn needs_user(record: &TerminalRecord) -> bool {
    standing_of(record) == Some(Standing::NeedsYou)
}

fn agent_cli(record: &TerminalRecord) -> Option<&'static AgentCli> {
    let foreground = record.foreground.as_ref()?;
    // A CLI written in a script language runs as `node /path/to/codex`.
    [Some(&foreground.name), foreground.argv.get(1)]
        .into_iter()
        .flatten()
        .find_map(|command| agent_launch::agent_for_command(command))
}

fn text_of(record: &TerminalRecord) -> RowText {
    let title = Some(still_title(&record.title)).filter(|title| !title.is_empty());
    let program = record.foreground.as_ref().map(|it| it.name.as_str());
    let own_name = record.name.as_deref().map(str::trim);
    let name = given_name(record)
        .or(own_name.filter(|name| !name.is_empty()))
        .or_else(|| agent_cli(record).map(|cli| cli.name))
        .or(program.filter(|name| !name.is_empty()))
        .or(title)
        .unwrap_or(&record.address);
    RowText::new(name.to_owned(), detail_of(name, title, record))
}

/// What it does in its own words, and on which machine if not on this one.
fn detail_of(name: &str, title: Option<&str>, record: &TerminalRecord) -> Option<String> {
    let machine = record.address.split_once('/').map(|(machine, _)| machine);
    let parts = [title.filter(|title| *title != name), machine];
    let parts = parts.into_iter().flatten().collect::<Vec<_>>();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// Where it runs, or the project that the user took it into.
fn directory(record: &TerminalRecord) -> Option<&Path> {
    if record.address.contains('/') {
        // A folder of another machine.
        return None;
    }
    if let Some(root) = record.labels.get(PROJECT_LABEL) {
        return Some(Path::new(root));
    }
    let foreground = record.foreground.as_ref();
    foreground
        .map(|foreground| foreground.cwd.as_str())
        .filter(|directory| !directory.is_empty())
        .or(Some(record.cwd.as_str()).filter(|directory| !directory.is_empty()))
        .map(Path::new)
}

/// The user's own agents.
struct OwnAgents<'a> {
    by_address: HashMap<&'a str, &'a TerminalRecord>,
    /// Programs started from an agent, by its address.
    helpers: HashMap<&'a str, Vec<&'a TerminalRecord>>,
    /// Agents started from no other agent.
    roots: Vec<&'a TerminalRecord>,
}

impl<'a> OwnAgents<'a> {
    fn new(records: impl Iterator<Item = &'a TerminalRecord>) -> Self {
        let mut this = Self {
            by_address: records
                .map(|record| (record.address.as_str(), record))
                .collect(),
            helpers: HashMap::new(),
            roots: Vec::new(),
        };
        let mut outside = this
            .by_address
            .values()
            .copied()
            // One with a key is listed as a terminal, here or in its own window.
            .filter(|record| HcTerminals::key_of(record).is_none())
            .collect::<Vec<_>>();
        outside.sort_by_key(|record| (!needs_user(record), record.created_ms, &record.address));
        for record in outside {
            match this.starter(record) {
                Some(address) => this.helpers.entry(address).or_default().push(record),
                None if is_agent(record) => this.roots.push(record),
                None => {}
            }
        }
        this
    }

    /// The nearest agent it was started from. Shells in between don't count, as
    /// they are only where somebody typed the command.
    fn starter(&self, record: &'a TerminalRecord) -> Option<&'a str> {
        let mut parent = record.parent.as_deref();
        // Bounded, as a loop of parents would never end.
        for _ in 0..self.by_address.len() {
            let found = *self.by_address.get(parent?)?;
            if is_agent(found) || HcTerminals::key_of(found).is_some() {
                return Some(&found.address);
            }
            parent = found.parent.as_deref();
        }
        None
    }

    /// The helpers of the agent at `address` and theirs, each with its depth.
    fn helpers_below(&self, address: &str, depth: usize) -> Vec<(&'a TerminalRecord, usize)> {
        let mut found = Vec::new();
        for helper in self.helpers.get(address).into_iter().flatten().copied() {
            found.push((helper, depth));
            found.extend(self.helpers_below(&helper.address, depth + 1));
        }
        found
    }
}

/// Whether somebody works in a project and how many wait for the user, for its
/// header.
#[derive(Default)]
struct Tally {
    is_working: bool,
    waiting: usize,
}

impl Tally {
    fn count(&mut self, standing: Option<Standing>) {
        match standing {
            Some(Standing::NeedsYou) => self.waiting += 1,
            Some(Standing::Working | Standing::Checking | Standing::InReview) => {
                self.is_working = true;
            }
            _ => {}
        }
    }
}

/// Adds what runs in Herdr to the list of threads and terminals.
pub(super) fn add_herdr_rows(
    entries: Vec<ListEntry>,
    multi_workspace: &MultiWorkspace,
    followed: &FollowedProjects,
    query: &str,
    cx: &App,
) -> Vec<ListEntry> {
    let Some(terminals) = HcTerminals::try_global(cx).filter(|_| agents_are_terminals(cx)) else {
        return entries;
    };
    let terminals = terminals.read(cx);
    let in_tree = followed.in_tree(terminals, cx);
    let addresses = terminals
        .records()
        .filter_map(|record| Some((HcTerminals::key_of(record)?, record.address.as_str())))
        .collect::<HashMap<_, _>>();
    let mut agents = OwnAgents::new(
        terminals
            .records()
            .filter(|record| !in_tree.contains(record.address.as_str())),
    );
    let is_search = !query.is_empty();
    if is_search {
        // What was found is shown wherever it would be nested.
        let helpers = std::mem::take(&mut agents.helpers);
        agents.roots.extend(helpers.into_values().flatten());
        agents
            .roots
            .sort_by_key(|record| (!needs_user(record), record.created_ms, &record.address));
    }

    let mut by_project: HashMap<&ProjectGroupKey, Vec<&TerminalRecord>> = HashMap::new();
    let mut elsewhere = Vec::new();
    for record in &agents.roots {
        match directory(record).and_then(|directory| followed.project_of(directory)) {
            Some(project) => by_project.entry(project).or_default().push(*record),
            None => elsewhere.push(*record),
        }
    }

    let row = |record: &TerminalRecord, depth, workspace: Option<&Entity<Workspace>>| {
        Some(HerdrRow {
            opens: Opens::Agent {
                address: record.address.clone(),
            },
            text: text_of(record).matching(query)?,
            standing: standing_of(record),
            depth,
            workspace: workspace.cloned(),
            starts_section: false,
            branch_count: 0,
            ends_team: false,
        })
    };
    let with_helpers = |record: &TerminalRecord, workspace: Option<&Entity<Workspace>>| {
        let helpers = agents.helpers_below(&record.address, 1);
        let helpers = helpers
            .into_iter()
            .filter_map(|(helper, depth)| row(helper, depth, workspace));
        row(record, 0, workspace)
            .into_iter()
            .chain(helpers)
            .collect::<Vec<_>>()
    };

    let mut listed = Vec::with_capacity(entries.len());
    let mut entries = entries.into_iter().peekable();
    while let Some(mut entry) = entries.next() {
        let ListEntry::ProjectHeader {
            key,
            has_threads,
            has_running_threads,
            waiting_thread_count,
            ..
        } = &mut entry
        else {
            listed.push(entry);
            continue;
        };
        let workspace = multi_workspace.workspaces_for_project_group(key, cx).next();
        let is_collapsed = multi_workspace
            .group_state_by_key(key)
            .is_some_and(|state| !state.expanded);

        let tree = followed.tree(key, cx).into_iter().filter_map(|row| {
            Some(HerdrRow {
                opens: row.opens,
                text: row.text.matching(query)?,
                standing: row.standing,
                depth: row.depth,
                workspace: workspace.cloned(),
                starts_section: false,
                branch_count: 0,
                ends_team: false,
            })
        });
        let mut tree = tree.collect::<Vec<_>>();
        let mut branches = tree
            .iter_mut()
            .filter(|row| matches!(row.opens, Opens::Branch(..)));
        if let Some(first) = branches.next() {
            first.branch_count = 1 + branches.count();
        }
        let own = by_project.remove(key).unwrap_or_default();
        let (waiting, others): (Vec<_>, Vec<_>) =
            own.into_iter().partition(|record| needs_user(record));
        let rows_of = |records: Vec<&TerminalRecord>| {
            let rows = records.into_iter();
            let rows = rows.flat_map(|record| with_helpers(record, workspace));
            rows.collect::<Vec<_>>()
        };
        let (waiting, others) = (rows_of(waiting), rows_of(others));

        let mut children = Vec::new();
        while let Some(child) =
            entries.next_if(|next| !matches!(next, ListEntry::ProjectHeader { .. }))
        {
            let address = address_of(&child, &addresses);
            if address.is_none_or(|address| !in_tree.contains(address)) {
                let helpers = address.map(|address| agents.helpers_below(address, 1));
                let helpers = helpers.unwrap_or_default().into_iter();
                let helpers = helpers.filter_map(|(helper, depth)| row(helper, depth, workspace));
                children.push((child, helpers.collect::<Vec<_>>()));
            }
        }

        let has_own = !waiting.is_empty() || !others.is_empty() || !children.is_empty();
        if let Some(last) = tree.last_mut() {
            last.ends_team = has_own;
        }

        let mut tally = Tally::default();
        let below = children.iter().flat_map(|(_, helpers)| helpers);
        for row in tree.iter().chain(&waiting).chain(&others).chain(below) {
            tally.count(row.standing);
        }
        *has_threads |= !tree.is_empty() || !waiting.is_empty() || !others.is_empty();
        *has_running_threads |= tally.is_working;
        *waiting_thread_count += tally.waiting;

        listed.push(entry);
        let is_shown = !is_collapsed || is_search;
        let shown = |rows: Vec<HerdrRow>| {
            let rows = rows.into_iter().filter(move |_| is_shown);
            rows.map(ListEntry::Herdr)
        };
        let (waiting_children, other_children): (Vec<_>, Vec<_>) = children
            .into_iter()
            .partition(|(child, _)| is_waiting(child, cx));
        let with_rows = |(child, helpers): (ListEntry, Vec<HerdrRow>)| {
            std::iter::once(child).chain(helpers.into_iter().map(ListEntry::Herdr))
        };
        listed.extend(shown(tree));
        listed.extend(waiting_children.into_iter().flat_map(with_rows));
        listed.extend(shown(waiting));
        listed.extend(other_children.into_iter().flat_map(with_rows));
        listed.extend(shown(others));
    }

    let mut elsewhere = elsewhere
        .into_iter()
        .flat_map(|record| with_helpers(record, None))
        .collect::<Vec<_>>();
    if let Some(first) = elsewhere.first_mut() {
        first.starts_section = true;
    }
    listed.extend(elsewhere.into_iter().map(ListEntry::Herdr));
    listed
}

fn address_of<'a>(entry: &ListEntry, addresses: &HashMap<&'a str, &'a str>) -> Option<&'a str> {
    let ListEntry::Terminal(terminal) = entry else {
        return None;
    };
    let key = terminal.metadata.terminal_id.to_key_string();
    addresses.get(key.as_str()).copied()
}

fn is_waiting(entry: &ListEntry, cx: &App) -> bool {
    let status = match entry {
        ListEntry::Thread(thread) => thread.status,
        ListEntry::Terminal(terminal) => {
            agent_ui::terminal_agent_status(terminal.metadata.terminal_id, cx)
        }
        ListEntry::Herdr(_) | ListEntry::ProjectHeader { .. } => return false,
    };
    status == AgentThreadStatus::WaitingForConfirmation
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_says_who_it_is_and_what_it_does() {
        let text = |name: Option<&str>, address: &str, title: &str| {
            let text = text_of(&TerminalRecord {
                address: address.to_owned(),
                name: name.map(str::to_owned),
                title: title.to_owned(),
                ..Default::default()
            });
            (text.name.to_string(), text.detail.map(String::from))
        };
        assert_eq!(
            text(Some("reviewer"), "box/t1", "⠋ Reviewing auth.rs"),
            ("reviewer".into(), Some("Reviewing auth.rs · box".into()))
        );
        assert_eq!(
            text(None, "t2", "⠸ Fixing login"),
            ("Fixing login".into(), None),
            "the same thing is not said twice"
        );
        assert_eq!(text(Some(" "), "t3", ""), ("t3".into(), None));
    }

    #[test]
    fn whoever_needs_the_user_comes_first() {
        let make = |address: &str, created_ms: u64, status: &str| TerminalRecord {
            address: address.to_owned(),
            state: "live".to_owned(),
            created_ms,
            status: Some(status.to_owned()),
            ..Default::default()
        };
        let all = [
            make("t1", 1, "working"),
            make("t2", 10, "blocked"),
            make("t3", 5, "done"),
        ];
        let agents = OwnAgents::new(all.iter());
        let addresses = agents.roots.iter().map(|record| record.address.as_str());
        assert_eq!(addresses.collect::<Vec<_>>(), ["t2", "t1", "t3"]);
    }
}
