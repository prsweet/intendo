//! The user connects the CLIs that they use, so that chats which Intendo did not start have
//! its tools too. What is written where, `intendo-agents` knows: it is the same with and
//! without a window.

#[cfg(all(test, unix))]
mod tests;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use agent_launch::{Connection, ConnectionState};
use anyhow::{Context as _, Result, bail};
use gpui::{
    AnyElement, App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, Render,
    Task, WeakEntity, Window, actions,
};
use picker::{Picker, PickerDelegate};
use ui::{
    Divider, ElevationIndex, KeyBinding, ListItem, ListItemSpacing, SpinnerLabel, prelude::*,
};
use util::ResultExt;
use util::command::{Stdio, new_command};
use util::paths::PathExt;
use workspace::{ModalView, Workspace};

actions!(
    agents,
    [
        /// Gives the agents that you start yourself the tools of Intendo.
        ConnectAgents,
    ]
);

pub fn init(cx: &mut App) {
    cx.observe_new(|workspace: &mut Workspace, _, _| {
        workspace.register_action(|workspace, _: &ConnectAgents, window, cx| {
            let program = agent_hub_store::tools_program();
            ConnectWindow::toggle(program, workspace, window, cx);
        });
    })
    .detach();
}

/// Shows these as if they had just been looked up, and `words` about the last change.
#[cfg(feature = "test-support")]
pub fn show_example(
    list: Vec<Connection>,
    words: Option<&'static str>,
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    ConnectWindow::toggle(
        Err(anyhow::anyhow!("it is an example")),
        workspace,
        window,
        cx,
    );
    if let Some(shown) = workspace.active_modal::<ConnectWindow>(cx) {
        shown.read(cx).picker.clone().update(cx, |picker, cx| {
            picker.delegate.list = list;
            picker.delegate.last = words.map(|words| Outcome::Done(words.into()));
            cx.notify();
        });
    }
}

struct ConnectWindow {
    picker: Entity<Picker<Clis>>,
}

impl ConnectWindow {
    fn toggle(
        program: Result<PathBuf>,
        workspace: &mut Workspace,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) {
        workspace.toggle_modal(window, cx, move |window, cx| {
            let clis = Clis {
                window: cx.entity().downgrade(),
                program: program.as_ref().ok().cloned(),
                list: Vec::new(),
                selected: 0,
                work: Work::Looking,
                last: None,
            };
            let picker = cx.new(|cx| {
                let mut picker = Picker::nonsearchable_uniform_list(clis, window, cx);
                match program {
                    Ok(program) => picker.delegate.run(program, None, window, cx),
                    Err(error) => {
                        picker.delegate.work = Work::Nothing;
                        picker.delegate.last = Some(Outcome::Failed(format!("{error:#}").into()));
                    }
                }
                picker
            });
            Self { picker }
        });
    }
}

impl Render for ConnectWindow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .key_context("ConnectAgents")
            .w(rems(34.))
            .child(self.picker.clone())
    }
}

impl Focusable for ConnectWindow {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.picker.focus_handle(cx)
    }
}

impl EventEmitter<DismissEvent> for ConnectWindow {}
impl ModalView for ConnectWindow {}

/// Those that are installed, and what can be done with them.
struct Clis {
    window: WeakEntity<ConnectWindow>,
    program: Option<PathBuf>,
    list: Vec<Connection>,
    selected: usize,
    work: Work,
    last: Option<Outcome>,
}

enum Work {
    Nothing,
    Looking,
    /// The CLI with this id.
    Changing(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Outcome {
    Done(SharedString),
    Failed(SharedString),
}

#[derive(Clone, Debug)]
struct Change {
    id: String,
    name: String,
    connects: bool,
}

impl Clis {
    fn selected(&self) -> Option<&Connection> {
        self.list.get(self.selected)
    }

    /// What Enter does now.
    fn change(&self) -> Option<Change> {
        let cli = self.selected()?;
        let connects = match cli.state {
            _ if !matches!(self.work, Work::Nothing) => return None,
            ConnectionState::Connected => false,
            ConnectionState::NotConnected | ConnectionState::OtherPath => true,
            ConnectionState::Unsupported => return None,
        };
        Some(Change {
            id: cli.id.clone(),
            name: cli.name.clone(),
            connects,
        })
    }

    /// Makes `change` if there is one, and looks how every CLI stands after it.
    fn run(
        &mut self,
        program: PathBuf,
        change: Option<Change>,
        window: &mut Window,
        cx: &mut Context<Picker<Self>>,
    ) {
        self.last = None;
        self.work = match &change {
            Some(change) => Work::Changing(change.id.clone()),
            None => Work::Looking,
        };
        cx.notify();
        // Closing the window must not leave the settings of the user half changed.
        cx.spawn_in(window, async move |picker, cx| {
            let work = cx.background_spawn(async move {
                let last = match change {
                    Some(change) => Some(outcome(&change, make(&program, &change).await)),
                    None => None,
                };
                (last, look(&program).await)
            });
            let (last, list) = work.await;
            picker
                .update(cx, |picker, cx| {
                    let clis = &mut picker.delegate;
                    clis.work = Work::Nothing;
                    clis.last = last;
                    match list {
                        Ok(list) => clis.list = list,
                        // What was to be changed counts for more, if that failed too.
                        Err(error) if !matches!(clis.last, Some(Outcome::Failed(_))) => {
                            clis.last = Some(Outcome::Failed(format!("{error:#}").into()));
                        }
                        Err(error) => log::error!("looking which CLIs are connected: {error:#}"),
                    }
                    cx.notify();
                })
                .log_err();
        })
        .detach();
    }
}

fn outcome(change: &Change, result: Result<()>) -> Outcome {
    let name = &change.name;
    match (result, change.connects) {
        (Ok(()), true) => Outcome::Done(
            format!("{name} is connected. A chat that is open now has to be opened again.").into(),
        ),
        (Ok(()), false) => {
            Outcome::Done(format!("{name} is disconnected, and its entry is gone.").into())
        }
        (Err(error), true) => {
            Outcome::Failed(format!("{name} was not connected. {error:#}").into())
        }
        (Err(error), false) => {
            Outcome::Failed(format!("{name} was not disconnected. {error:#}").into())
        }
    }
}

async fn make(program: &Path, change: &Change) -> Result<()> {
    let what = match change.connects {
        true => "connect",
        false => "disconnect",
    };
    say(program, [what, "--only", change.id.as_str()]).await?;
    Ok(())
}

async fn look(program: &Path) -> Result<Vec<Connection>> {
    let answer = say(program, ["status", "--json"]).await?;
    serde_json::from_str(&answer).context("reading which CLIs are connected")
}

async fn say(
    program: &Path,
    arguments: impl IntoIterator<Item = impl AsRef<OsStr>>,
) -> Result<String> {
    let output = new_command(program)
        .args(arguments)
        .stdin(Stdio::null())
        .output()
        .await
        .with_context(|| format!("starting {}", program.display()))?;
    if !output.status.success() {
        let words = String::from_utf8_lossy(&output.stderr);
        // It says first which CLI it was, for whoever asked about several.
        let words = words.split_once("failed: ").map_or(&*words, |(_, why)| why);
        bail!("{}", words.trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn state_in_words(state: ConnectionState) -> &'static str {
    match state {
        ConnectionState::Connected => "Connected",
        ConnectionState::NotConnected => "Not connected",
        ConnectionState::OtherPath => "Connected to another Intendo",
        ConnectionState::Unsupported => "Can't be connected",
    }
}

impl PickerDelegate for Clis {
    type ListItem = ListItem;

    fn name() -> &'static str {
        "connect agents"
    }

    fn placeholder_text(&self, _: &mut Window, _: &mut App) -> std::sync::Arc<str> {
        "".into()
    }

    fn no_matches_text(&self, _: &mut Window, _: &mut App) -> Option<SharedString> {
        Some(match (&self.work, &self.last) {
            (Work::Looking, _) => "Looking for the agents on this computer…".into(),
            (_, Some(Outcome::Failed(_))) => "Nothing can be connected now".into(),
            _ => "No agent found. Install one first, such as Claude Code or Codex.".into(),
        })
    }

    fn match_count(&self) -> usize {
        self.list.len()
    }

    fn selected_index(&self) -> usize {
        self.selected
    }

    fn set_selected_index(&mut self, index: usize, _: &mut Window, cx: &mut Context<Picker<Self>>) {
        self.selected = index;
        cx.notify();
    }

    fn update_matches(
        &mut self,
        _: String,
        _: &mut Window,
        _: &mut Context<Picker<Self>>,
    ) -> Task<()> {
        Task::ready(())
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<Picker<Self>>) {
        if let (Some(program), Some(change)) = (self.program.clone(), self.change()) {
            self.run(program, Some(change), window, cx);
        }
    }

    fn dismissed(&mut self, _: &mut Window, cx: &mut Context<Picker<Self>>) {
        self.window
            .update(cx, |_, cx| cx.emit(DismissEvent))
            .log_err();
    }

    fn render_header(&self, _: &mut Window, _: &mut Context<Picker<Self>>) -> Option<AnyElement> {
        let header = v_flex()
            .px_3()
            .pt_3()
            .pb_2()
            .gap_1()
            .child(Label::new("Connect your agents"))
            .child(
                Label::new(
                    "Chats that you start yourself can then look up what was done in a project, ask \
                     other agents, and plan with you. This adds one entry to the settings of the \
                     agent, and you can take it out again here.",
                )
                .size(LabelSize::Small)
                .color(Color::Muted),
            );
        Some(header.into_any_element())
    }

    fn render_match(
        &self,
        index: usize,
        is_selected: bool,
        _: &mut Window,
        _: &mut Context<Picker<Self>>,
    ) -> Option<Self::ListItem> {
        let cli = self.list.get(index)?;
        let is_changing = matches!(&self.work, Work::Changing(id) if *id == cli.id);
        let (icon, color) = match cli.state {
            ConnectionState::Connected => (IconName::Check, Color::Success),
            ConnectionState::OtherPath => (IconName::Warning, Color::Warning),
            ConnectionState::NotConnected | ConnectionState::Unsupported => {
                (IconName::Circle, Color::Muted)
            }
        };
        let file = cli.file.as_ref().map(|file| file.compact());
        let file = file.map(|file| file.to_string_lossy().into_owned());
        let state = match is_changing {
            true => h_flex()
                .gap_1()
                .child(SpinnerLabel::new().size(LabelSize::Small))
                .into_any_element(),
            false => Label::new(state_in_words(cli.state))
                .size(LabelSize::Small)
                .color(Color::Muted)
                .into_any_element(),
        };
        let row = h_flex()
            .min_w_0()
            .gap_2()
            .child(Icon::new(icon).size(IconSize::Small).color(color))
            .child(Label::new(cli.name.clone()).flex_none())
            .child(
                Label::new(file.unwrap_or_default())
                    .size(LabelSize::Small)
                    .color(Color::Muted)
                    .truncate(),
            );
        Some(
            ListItem::new(index)
                .inset(true)
                .spacing(ListItemSpacing::Sparse)
                .toggle_state(is_selected)
                .child(row)
                .end_slot(state),
        )
    }

    fn render_footer(&self, _: &mut Window, cx: &mut Context<Picker<Self>>) -> Option<AnyElement> {
        let why_not = self.selected().and_then(|cli| cli.reason.clone());
        let (words, color) = match &self.last {
            Some(Outcome::Done(words)) => (words.clone(), Color::Default),
            Some(Outcome::Failed(words)) => (words.clone(), Color::Error),
            None => (why_not.unwrap_or_default().into(), Color::Muted),
        };
        let change = self.change();
        let label = match &change {
            Some(change) if !change.connects => "Disconnect",
            _ => "Connect",
        };
        let is_filled = change.as_ref().is_some_and(|change| change.connects);
        let button = Button::new("connect", label)
            .when(is_filled, |button| {
                button
                    .style(ButtonStyle::Filled)
                    .layer(ElevationIndex::ModalSurface)
            })
            .disabled(change.is_none())
            .key_binding(KeyBinding::for_action(&menu::Confirm, cx))
            .on_click(|_, window, cx| {
                window.dispatch_action(Box::new(menu::Confirm), cx);
            });
        let footer = v_flex().child(Divider::horizontal()).child(
            h_flex()
                .p_2()
                .pl_3()
                .gap_3()
                .justify_between()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(Label::new(words).size(LabelSize::Small).color(color)),
                )
                .child(button),
        );
        Some(footer.into_any_element())
    }
}
