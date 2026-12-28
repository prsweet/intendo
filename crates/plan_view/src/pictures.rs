//! Draws every example without a window on the screen, to look at. The test does it
//! only when `PLAN_PICTURES` names a folder.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_hub_store::AgentHubStore;
use assets::Assets;
use gpui::{HeadlessAppContext, MouseDownEvent, MouseUpEvent, PlatformInput, point, px, size};
use image::RgbaImage;
use theme::Appearance;

use super::*;
use crate::branch_actions::Decides;

struct Picture {
    name: &'static str,
    example: Example,
    width: f32,
    prepare: fn(&mut PlanView, &mut Context<PlanView>),
    click: Option<(f32, f32)>,
}

fn open(view: &mut PlanView, branch: &str, step: Option<&str>, cx: &mut Context<PlanView>) {
    let place = Place {
        branch: BranchId(branch.into()),
        step: step.map(|step| agent_hub_client::StepId(step.into())),
    };
    view.selected = Some(Spot::At(place.clone()));
    view.open_detail(place, cx);
}

fn pictures() -> Vec<Picture> {
    let picture = |name, example, prepare| Picture {
        name,
        example,
        width: 1500.,
        prepare,
        click: None,
    };
    vec![
        picture("proposed", Example::Proposed, |view, cx| {
            view.set_has_uncommitted_changes(true, cx)
        }),
        picture("new_agent", Example::Proposed, |view, cx| {
            open(view, "cart", Some("address"), cx)
        }),
        picture("running", Example::Running, |_, _| {}),
        picture("board", Example::Running, |view, _| {
            view.shows = Layouts::Board
        }),
        picture("changing", Example::Changing, |_, _| {}),
        picture("ready", Example::Ready, |view, cx| {
            open(view, "sessions", None, cx)
        }),
        picture("to_read", Example::ToRead, |view, cx| {
            open(view, "sessions", None, cx)
        }),
        picture("not_merged", Example::NotMerged, |view, cx| {
            open(view, "sessions", None, cx)
        }),
        picture("merged", Example::Merged, |view, cx| {
            open(view, "sessions", None, cx)
        }),
        picture("step", Example::Running, |view, cx| {
            open(view, "sessions", Some("docs"), cx)
        }),
        picture("step_done", Example::Ready, |view, cx| {
            open(view, "sessions", Some("visit"), cx)
        }),
        picture("failed", Example::Failed, |view, cx| {
            open(view, "cart", Some("cart"), cx)
        }),
        picture("empty", Example::Empty, |_, _| {}),
        picture("staffing", Example::Proposed, |view, cx| {
            open(view, "search", None, cx)
        }),
        picture("discard", Example::Running, |view, cx| {
            open(view, "sessions", None, cx);
            let actions = view.detail.as_ref().map(|detail| detail.actions.clone());
            if let Some(Ok(actions)) = actions.map(|actions| actions.downcast::<BranchActions>()) {
                actions.update(cx, |actions, cx| {
                    actions.ask_or_decide(0, Decides::Discard, cx)
                });
            }
        }),
        picture("zoomed_out", Example::Changing, |view, _| {
            for _ in 0..3 {
                view.chart.zoom_out(&view.layout, px(16.));
            }
        }),
        picture("biggest_fit", Example::Biggest, |view, _| {
            view.chart.zoom_to_fit(&view.layout, px(16.))
        }),
        picture("long_names", Example::LongNames, |_, _| {}),
        Picture {
            name: "narrow",
            example: Example::Running,
            width: 900.,
            prepare: |_, _| {},
            click: None,
        },
        Picture {
            name: "picker",
            example: Example::Proposed,
            width: 1500.,
            prepare: |_, _| {},
            // The agent of the first step.
            click: Some((400., 211.)),
        },
    ]
}

#[test]
fn draws_every_example() {
    let Some(folder) = std::env::var_os("PLAN_PICTURES").map(PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&folder).unwrap();
    for (appearance, suffix) in [(Appearance::Dark, "dark"), (Appearance::Light, "light")] {
        for picture in pictures() {
            let image = draw(&picture, appearance);
            let name = format!("{}_{suffix}.png", picture.name);
            image.save(folder.join(name)).unwrap();
        }
    }
}

fn draw(picture: &Picture, appearance: Appearance) -> RgbaImage {
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_text_system(),
        Arc::new(Assets),
        gpui_platform::current_headless_renderer,
    );
    cx.update(|cx| {
        Assets.load_fonts(cx).unwrap();
        settings::init(cx);
        release_channel::init(semver::Version::new(0, 0, 0), cx);
        theme_settings::init(theme::LoadThemes::All(Box::new(Assets)), cx);
        editor::init(cx);
        *theme::SystemAppearance::global_mut(cx) = theme::SystemAppearance(appearance);
        theme_settings::reload_theme(cx);
        AgentHubStore::init_test(cx);
    });
    let window = cx
        .open_window(size(px(picture.width), px(860.)), |window, cx| {
            let store = AgentHubStore::try_global(cx).unwrap();
            let project = store.update(cx, |store, cx| store.project(Path::new("/shop"), cx));
            project.update(cx, |project, cx| {
                project.set_state(Some(example_project(picture.example)), cx)
            });
            cx.new(|cx| {
                let mut view = PlanView::new(project, window, cx);
                (picture.prepare)(&mut view, cx);
                view
            })
        })
        .unwrap();
    cx.run_until_parked();
    if let Some((x, y)) = picture.click {
        cx.update_window(window.into(), |_, window, cx| {
            let position = point(px(x), px(y));
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    position,
                    click_count: 1,
                    ..Default::default()
                }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    position,
                    click_count: 1,
                    ..Default::default()
                }),
                cx,
            );
        })
        .unwrap();
        for _ in 0..3 {
            cx.update_window(window.into(), |_, window, cx| {
                window.simulate_next_frame(cx)
            })
            .unwrap();
            cx.run_until_parked();
        }
    }
    let screenshot = cx.capture_screenshot(window.into()).unwrap();
    let size = screenshot.size();
    RgbaImage::from_raw_bgra(
        size.width.into(),
        size.height.into(),
        screenshot.into_bytes(),
    )
    .unwrap()
}
