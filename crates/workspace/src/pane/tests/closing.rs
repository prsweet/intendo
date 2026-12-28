// INTENDO: TestItem has no file on disk and cannot expose edits during a write.
use super::*;
use fs::Fs as _;
use language::Buffer;
use std::{iter, sync::Arc};

struct FileTab {
    focus: FocusHandle,
    buffer: Entity<Buffer>,
    /// Shown along with it, as among search results.
    draft: Option<Entity<Buffer>>,
}

impl EventEmitter<()> for FileTab {}

impl Focusable for FileTab {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for FileTab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        gpui::Empty
    }
}

impl Item for FileTab {
    type Event = ();

    fn tab_content_text(&self, _: usize, _: &App) -> gpui::SharedString {
        "file".into()
    }

    fn for_each_project_item(
        &self,
        cx: &App,
        visit: &mut dyn FnMut(EntityId, &dyn project::ProjectItem),
    ) {
        for buffer in iter::once(&self.buffer).chain(&self.draft) {
            visit(buffer.entity_id(), buffer.read(cx));
        }
    }

    fn buffer_kind(&self, _: &App) -> ItemBufferKind {
        if self.draft.is_some() {
            ItemBufferKind::Multibuffer
        } else {
            ItemBufferKind::Singleton
        }
    }

    fn is_dirty(&self, cx: &App) -> bool {
        iter::once(&self.buffer)
            .chain(&self.draft)
            .any(|buffer| buffer.read(cx).is_dirty())
    }

    fn has_conflict(&self, cx: &App) -> bool {
        self.buffer.read(cx).has_conflict()
    }

    fn has_deleted_file(&self, cx: &App) -> bool {
        self.buffer
            .read(cx)
            .file()
            .is_some_and(|file| file.disk_state().is_deleted())
    }

    fn can_save(&self, cx: &App) -> bool {
        self.buffer.read(cx).file().is_some()
    }

    fn can_save_as(&self, _: &App) -> bool {
        true
    }

    fn save(
        &mut self,
        _: SaveOptions,
        project: Entity<Project>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        project.update(cx, |project, cx| {
            project.save_buffer(self.buffer.clone(), cx)
        })
    }

    fn save_as(
        &mut self,
        project: Entity<Project>,
        path: ProjectPath,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        project.update(cx, |project, cx| {
            project.save_buffer_as(self.buffer.clone(), path, cx)
        })
    }
}

const FILE: &str = util::path!("/root/main.rs");

async fn open_file(cx: &mut TestAppContext) -> (Arc<FakeFs>, Entity<Project>, Entity<Buffer>) {
    open_file_at(FILE, cx).await
}

async fn open_file_at(
    path: &str,
    cx: &mut TestAppContext,
) -> (Arc<FakeFs>, Entity<Project>, Entity<Buffer>) {
    let fs = FakeFs::new(cx.executor());
    fs.insert_tree(
        util::path!("/root"),
        serde_json::json!({"main.rs": "original", ".git": {"COMMIT_EDITMSG": "original"}}),
    )
    .await;
    let project = Project::test(fs.clone(), [util::path!("/root").as_ref()], cx).await;
    let buffer = project
        .update(cx, |project, cx| project.open_local_buffer(path, cx))
        .await
        .unwrap();
    buffer.update(cx, |buffer, cx| buffer.set_text("edited", cx));
    (fs, project, buffer)
}

fn add_tab(
    pane: &Entity<Pane>,
    buffer: &Entity<Buffer>,
    cx: &mut VisualTestContext,
) -> Entity<FileTab> {
    pane.update_in(cx, |pane, window, cx| {
        let tab = cx.new(|cx| FileTab {
            focus: cx.focus_handle(),
            buffer: buffer.clone(),
            draft: None,
        });
        pane.add_item(Box::new(tab.clone()), true, true, None, window, cx);
        tab
    })
}

#[gpui::test]
async fn save_as_replaces_open_edits_only_after_consent_and_success(cx: &mut TestAppContext) {
    init_test(cx);
    let (fs, project, buffer) = open_file(cx).await;
    let draft = project.update(cx, |project, cx| {
        project.create_local_buffer("", None, true, cx)
    });
    draft.update(cx, |buffer, cx| buffer.set_text("draft", cx));
    let (workspace, cx) =
        cx.add_window_view(|window, cx| Workspace::test_new(project.clone(), window, cx));
    let target = workspace.read_with(cx, |workspace, _| workspace.active_pane().clone());
    let old_tab = add_tab(&target, &buffer, cx);
    let path = cx.update(|_, cx| old_tab.project_path(cx).unwrap());
    let source = workspace.update_in(cx, |workspace, window, cx| {
        workspace.split_pane(target.clone(), SplitDirection::Right, window, cx)
    });
    let new_tab = add_tab(&source, &draft, cx);
    cx.executor().run_until_parked();

    let save_as = |cx: &mut VisualTestContext| {
        let task = workspace.update_in(cx, |workspace, window, cx| {
            workspace.save_active_item(SaveIntent::SaveAs, window, cx)
        });
        cx.executor().run_until_parked();
        cx.simulate_new_path_selection(|_| Some(FILE.into()));
        cx.executor().run_until_parked();
        assert_eq!(
            cx.pending_prompt().unwrap().0,
            "main.rs is open and has unsaved changes. Saving here replaces them."
        );
        task
    };
    let both_open = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            assert!(target.read(cx).index_for_item(&old_tab).is_some());
            assert!(source.read(cx).index_for_item(&new_tab).is_some());
            assert_eq!(buffer.read(cx).text(), "edited");
            assert_eq!(draft.read(cx).text(), "draft");
            assert!(buffer.read(cx).is_dirty() && draft.read(cx).is_dirty());
            assert_eq!(
                project.read(cx).get_open_buffer(&path, cx).as_ref(),
                Some(&buffer)
            );
        })
    };
    let cancelled = save_as(cx);
    cx.simulate_prompt_answer("Cancel");
    cancelled.await.unwrap();
    both_open(cx);
    assert_eq!(fs.load(FILE.as_ref()).await.unwrap(), "original");

    let failed = save_as(cx);
    let release = fs.pause_next_save();
    cx.simulate_prompt_answer("Replace");
    cx.executor().run_until_parked();
    both_open(cx);
    release.send(Err(anyhow::anyhow!("disk full"))).unwrap();
    assert!(failed.await.unwrap_err().to_string().contains("disk full"));
    both_open(cx);
    assert_eq!(fs.load(FILE.as_ref()).await.unwrap(), "original");

    let replaced = save_as(cx);
    cx.simulate_prompt_answer("Replace");
    replaced.await.unwrap();
    cx.update(|_, cx| {
        assert!(target.read(cx).index_for_item(&old_tab).is_none());
        assert!(source.read(cx).index_for_item(&new_tab).is_some());
        assert_eq!(
            project.read(cx).get_open_buffer(&path, cx).as_ref(),
            Some(&draft)
        );
    });
    assert_eq!(fs.load(FILE.as_ref()).await.unwrap(), "draft");
}

#[gpui::test]
async fn closing_checks_changes_and_deletions_before_the_watcher_reports_them(
    cx: &mut TestAppContext,
) {
    init_test(cx);
    for autosave in [
        AutosaveSetting::Off,
        AutosaveSetting::AfterDelay {
            milliseconds: 500.into(),
        },
    ] {
        cx.update_global(|store: &mut SettingsStore, cx| {
            store.update_user_settings(cx, |settings| settings.workspace.autosave = Some(autosave));
        });
        for deleted in [false, true] {
            let (fs, project, buffer) = open_file(cx).await;
            let (workspace, cx) =
                cx.add_window_view(|window, cx| Workspace::test_new(project, window, cx));
            let pane = workspace.read_with(cx, |workspace, _| workspace.active_pane().clone());
            let tab = add_tab(&pane, &buffer, cx);
            cx.executor().run_until_parked();
            fs.pause_events();
            let message = if deleted {
                fs.remove_file(FILE.as_ref(), Default::default())
                    .await
                    .unwrap();
                "This file has been deleted on disk"
            } else {
                fs.insert_file(FILE, b"external".to_vec()).await;
                "This file has changed on disk"
            };
            let writes = fs.write_count_for_path(FILE);
            let close = pane.update_in(cx, |pane, window, cx| {
                pane.close_item_by_id(tab.item_id(), SaveIntent::Close, window, cx)
            });
            cx.executor().run_until_parked();
            assert!(cx.pending_prompt().unwrap().0.starts_with(message));
            cx.simulate_prompt_answer("Cancel");
            close.await.unwrap();
            assert_eq!(fs.write_count_for_path(FILE), writes);
            assert!(pane.read_with(cx, |pane, _| pane.index_for_item(&tab).is_some()));
            assert_eq!(buffer.read_with(cx, |buffer, _| buffer.text()), "edited");
            fs.unpause_events_and_flush();
        }
    }
}

#[gpui::test]
async fn closing_keeps_edits_made_during_the_write(cx: &mut TestAppContext) {
    init_test(cx);
    cx.update_global(|store: &mut SettingsStore, cx| {
        store.update_user_settings(cx, |settings| {
            settings.workspace.autosave = Some(AutosaveSetting::AfterDelay {
                milliseconds: 500.into(),
            });
        });
    });
    let (fs, project, buffer) = open_file(cx).await;
    let (workspace, cx) = cx.add_window_view(|window, cx| Workspace::test_new(project, window, cx));
    let pane = workspace.read_with(cx, |workspace, _| workspace.active_pane().clone());
    let tab = add_tab(&pane, &buffer, cx);
    let release = fs.pause_next_save();
    let close = pane.update_in(cx, |pane, window, cx| {
        pane.close_item_by_id(tab.item_id(), SaveIntent::Close, window, cx)
    });
    cx.executor().run_until_parked();
    buffer.update(cx, |buffer, cx| buffer.set_text("typed later", cx));
    release.send(Ok(())).unwrap();
    close.await.unwrap();
    assert!(!cx.has_pending_prompt());
    assert_eq!(fs.load(FILE.as_ref()).await.unwrap(), "edited");
    cx.update(|_, cx| {
        assert!(pane.read(cx).index_for_item(&tab).is_some());
        assert_eq!(buffer.read(cx).text(), "typed later");
        assert!(buffer.read(cx).is_dirty());
    });
}

#[gpui::test]
async fn discarding_a_pinned_draft_leaves_the_other_one_pinned(cx: &mut TestAppContext) {
    init_test(cx);
    let project = Project::test(FakeFs::new(cx.executor()), [], cx).await;
    let (workspace, cx) = cx.add_window_view(|window, cx| Workspace::test_new(project, window, cx));
    let pane = workspace.read_with(cx, |workspace, _| workspace.active_pane().clone());
    let first = add_labeled_item(&pane, "first", true, cx);
    let second = add_labeled_item(&pane, "second", true, cx);
    let close = pane.update_in(cx, |pane, window, cx| {
        pane.pin_tab_at(0, window, cx);
        pane.pin_tab_at(1, window, cx);
        assert_eq!(pane.pinned_count(), 2);
        pane.close_item_by_id(first.item_id(), SaveIntent::Close, window, cx)
    });
    cx.executor().run_until_parked();
    cx.simulate_prompt_answer("Don't Save");
    close.await.unwrap();
    pane.read_with(cx, |pane, _| {
        assert_eq!(pane.items().count(), 1);
        assert_eq!(pane.index_for_item(second.as_ref()), Some(0));
        assert_eq!(pane.pinned_count(), 1);
    });
}

#[gpui::test]
async fn a_file_that_the_project_leaves_out_can_still_be_saved(cx: &mut TestAppContext) {
    init_test(cx);
    let path = util::path!("/root/.git/COMMIT_EDITMSG");
    let (fs, project, buffer) = open_file_at(path, cx).await;
    let (workspace, cx) = cx.add_window_view(|window, cx| Workspace::test_new(project, window, cx));
    let pane = workspace.read_with(cx, |workspace, _| workspace.active_pane().clone());
    let tab = add_tab(&pane, &buffer, cx);
    let save = workspace.update_in(cx, |workspace, window, cx| {
        workspace.save_active_item(SaveIntent::Save, window, cx)
    });
    save.await.unwrap();
    assert_eq!(fs.load(path.as_ref()).await.unwrap(), "edited");

    buffer.update(cx, |buffer, cx| buffer.set_text("edited again", cx));
    let close = pane.update_in(cx, |pane, window, cx| {
        pane.close_item_by_id(tab.item_id(), SaveIntent::Close, window, cx)
    });
    cx.executor().run_until_parked();
    if cx.has_pending_prompt() {
        cx.simulate_prompt_answer("Save");
    }
    close.await.unwrap();
    assert_eq!(fs.load(path.as_ref()).await.unwrap(), "edited again");
    assert_eq!(pane.read_with(cx, |pane, _| pane.items_len()), 0);
}

#[gpui::test]
async fn saving_a_deleted_file_brings_it_back_without_a_question(cx: &mut TestAppContext) {
    init_test(cx);
    let (fs, project, buffer) = open_file(cx).await;
    let (workspace, cx) = cx.add_window_view(|window, cx| Workspace::test_new(project, window, cx));
    let pane = workspace.read_with(cx, |workspace, _| workspace.active_pane().clone());
    add_tab(&pane, &buffer, cx);
    fs.remove_file(FILE.as_ref(), Default::default())
        .await
        .unwrap();
    cx.executor().run_until_parked();
    let save = workspace.update_in(cx, |workspace, window, cx| {
        workspace.save_active_item(SaveIntent::Save, window, cx)
    });
    cx.executor().run_until_parked();
    assert!(!cx.has_pending_prompt());
    save.await.unwrap();
    assert_eq!(fs.load(FILE.as_ref()).await.unwrap(), "edited");
}

#[gpui::test]
async fn results_with_an_unnamed_file_among_them_can_be_closed(cx: &mut TestAppContext) {
    init_test(cx);
    let (fs, project, buffer) = open_file(cx).await;
    let draft = project.update(cx, |project, cx| {
        project.create_local_buffer("", None, true, cx)
    });
    draft.update(cx, |buffer, cx| buffer.set_text("draft", cx));
    let (workspace, cx) = cx.add_window_view(|window, cx| Workspace::test_new(project, window, cx));
    let pane = workspace.read_with(cx, |workspace, _| workspace.active_pane().clone());
    let tab = add_tab(&pane, &buffer, cx);
    tab.update(cx, |tab, _| tab.draft = Some(draft));
    let close = pane.update_in(cx, |pane, window, cx| {
        pane.close_item_by_id(tab.item_id(), SaveIntent::Close, window, cx)
    });
    cx.executor().run_until_parked();
    if cx.has_pending_prompt() {
        cx.simulate_prompt_answer("Save");
    }
    close.await.unwrap();
    assert_eq!(fs.load(FILE.as_ref()).await.unwrap(), "edited");
    assert_eq!(pane.read_with(cx, |pane, _| pane.items_len()), 0);
}
