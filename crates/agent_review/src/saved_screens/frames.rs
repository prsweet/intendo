use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_hub_client::{BranchScreen, TerminalScreen};
use anyhow::{Context as _, Result, ensure};
use collections::HashMap;
use futures::{FutureExt as _, future::Shared};
use gpui::{RenderImage, Task};
use ui::prelude::*;
use util::ResultExt as _;

use super::{Screens, by_time};
use crate::screen::{Screen, font};

#[derive(Clone)]
pub(super) struct Frame {
    pub(super) saved: BranchScreen,
    pub(super) command: SharedString,
    pub(super) image: Arc<RenderImage>,
    pub(super) screen: Arc<Screen>,
    pub(super) columns: u16,
    pub(super) rows: u16,
}

type Drawing = Shared<Task<Result<Frame, Arc<anyhow::Error>>>>;

#[derive(Default)]
pub(super) struct Frames {
    cache: HashMap<PathBuf, Drawing>,
    switching: Option<Task<()>>,
    requested: Option<PathBuf>,
    pub(super) shown: Option<Result<Frame, Arc<anyhow::Error>>>,
}

fn read(file: &Path) -> Result<TerminalScreen> {
    let mut bytes = Vec::new();
    std::fs::File::open(file)?
        .take(TerminalScreen::MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .context("reading the saved screen")?;
    ensure!(
        bytes.len() <= TerminalScreen::MAX_BYTES,
        "the screen is too large"
    );
    let screen: TerminalScreen = serde_json::from_slice(&bytes)?;
    ensure!(screen.fits(), "the screen is incomplete");
    Ok(screen)
}

fn draw(saved: BranchScreen, window: &mut Window, cx: &mut App) -> Drawing {
    let file = saved.file.clone();
    let reading = cx.background_spawn(async move { read(&file) });
    window
        .spawn(cx, async move |cx| {
            let recorded = reading.await?;
            let (screen, font, renderer) = cx.update(|window, cx| {
                (
                    Arc::new(Screen::replay(&recorded, window, cx)),
                    font(cx),
                    cx.svg_renderer(),
                )
            })?;
            let drawing = screen.clone();
            let image = cx
                .background_spawn(async move { drawing.image(&font, &renderer, None) })
                .await?;
            Ok(Frame {
                saved,
                command: recorded.command.into(),
                image,
                screen,
                columns: recorded.columns,
                rows: recorded.rows,
            })
        })
        .shared()
}

impl Frames {
    pub(super) fn clear_picture(&mut self, cx: &mut App) {
        if let Some(Ok(frame)) = self.shown.take() {
            cx.drop_image(frame.image, None);
        }
    }

    pub(super) fn stay_here(&mut self) {
        if let Some(Ok(frame)) = &self.shown {
            self.switching = None;
            self.requested = Some(frame.saved.file.clone());
        }
    }

    pub(super) fn saved(&self) -> Option<&BranchScreen> {
        Some(&self.shown.as_ref()?.as_ref().ok()?.saved)
    }

    pub(super) fn shown_file(&self) -> Option<&Path> {
        self.saved()
            .map(|it| it.file.as_path())
            .or(self.requested.as_deref())
    }
}

impl Screens {
    pub(super) fn redraw(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.frames.cache.clear();
        if let Some(file) = self.frames.requested.clone() {
            self.load(file, window, cx);
        }
    }

    pub(super) fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(branch) = self.branch(cx) else {
            return;
        };
        let Some(newest) = branch.screens.iter().max_by_key(|screen| screen.done_ms) else {
            self.newest = None;
            self.stop_marking(cx);
            self.frames.clear_picture(cx);
            self.frames = Frames::default();
            self.large = false;
            cx.notify();
            return;
        };
        let updated = self.newest.as_ref() != Some(&newest.file);
        let follow = self.frames.requested == self.newest && self.marking.is_none() && !self.large;
        self.newest = Some(newest.file.clone());
        let present = |file: Option<&Path>| {
            branch
                .screens
                .iter()
                .any(|it| Some(it.file.as_path()) == file)
        };
        let reload = !present(self.frames.requested.as_deref()) || (updated && follow);
        let newest = newest.file.clone();
        if !present(self.frames.shown_file()) {
            self.frames.clear_picture(cx);
        }
        if reload {
            self.load(newest, window, cx);
        } else {
            self.prepare_neighbours(window, cx);
            cx.notify();
        }
    }

    pub(super) fn prepare_neighbours(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(saved) = self.frames.saved() else {
            return;
        };
        let Some(branch) = self.branch(cx) else {
            return;
        };
        let screens = by_time(branch);
        let Some(index) = screens.iter().position(|it| it.file == saved.file) else {
            return;
        };
        let near = screens
            .iter()
            .enumerate()
            .filter(|(i, _)| index.abs_diff(*i) <= 1)
            .map(|(_, saved)| (*saved).clone())
            .collect::<Vec<_>>();
        self.frames
            .cache
            .retain(|path, _| near.iter().any(|saved| saved.file == *path));
        for saved in near {
            self.frames
                .cache
                .entry(saved.file.clone())
                .or_insert_with(|| draw(saved, window, cx));
        }
    }

    fn load(&mut self, file: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_marking(cx);
        self.error = None;
        let Some(saved) = self
            .branch(cx)
            .and_then(|branch| branch.screens.iter().find(|it| it.file == file))
            .cloned()
        else {
            return;
        };
        self.frames.requested = Some(file.clone());
        let drawing = self
            .frames
            .cache
            .entry(file)
            .or_insert_with(|| draw(saved, window, cx))
            .clone();
        // The requested file advances on every key, but the whole visible frame changes together.
        self.frames.switching = Some(cx.spawn(async move |this, cx| {
            let frame = drawing.await;
            this.update(cx, |this, cx| {
                this.frames.clear_picture(cx);
                this.frames.shown = Some(frame);
                cx.notify();
            })
            .log_err();
        }));
    }

    pub(super) fn move_by(&mut self, offset: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.marking.is_some() {
            return;
        }
        let Some(branch) = self.branch(cx) else {
            return;
        };
        let screens = by_time(branch);
        let index = screens
            .iter()
            .position(|it| self.frames.requested.as_ref() == Some(&it.file));
        if let Some(index) = index.and_then(|index| index.checked_add_signed(offset))
            && let Some(saved) = screens.get(index)
        {
            self.load(saved.file.clone(), window, cx);
        }
        window.focus(&self.focus, cx);
    }
}
