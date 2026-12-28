use agent_hub_client::{
    OpenPoint, OpenPoints, PointAuthor, PointId, PointState, UserPoints, WaitsFor,
};
use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use super::{Caller, Core, Effect};

const OPEN_LIMIT: usize = 20;
const CLOSED_LIMIT: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPoint {
    pub(super) project: String,
    pub point: OpenPoint,
}

impl Core {
    pub(crate) fn open_points(
        &mut self,
        caller: &Caller,
        action: OpenPoints,
        now_ms: u64,
    ) -> Result<Vec<OpenPoint>> {
        let (project, ..) = self.history_place(caller)?;
        let author = PointAuthor::Chat(self.party_of(caller)?.name);
        self.points_in(project, author, action, now_ms)
    }

    pub(crate) fn user_points(&mut self, call: UserPoints, now_ms: u64) -> Result<Vec<OpenPoint>> {
        let project = self.projects.of(&call.directory);
        self.points_in(
            project.id().to_owned(),
            PointAuthor::User,
            call.action,
            now_ms,
        )
    }

    fn open_in(&self, project: &str) -> Vec<&OpenPoint> {
        let mut points: Vec<_> = self
            .points
            .values()
            .filter(|saved| saved.project == project)
            .map(|saved| &saved.point)
            .filter(|point| matches!(point.state, PointState::Open { .. }))
            .collect();
        points.sort_by_key(|point| (point.at_ms, point.id));
        points
    }

    pub(super) fn points_to_recall(&self, project: &str) -> Option<String> {
        let points = self.open_in(project);
        if points.is_empty() {
            return None;
        }
        let mut lines = vec!["Open points".to_string()];
        for point in points.iter().take(3) {
            lines.push(util::truncate_and_trailoff(&point.in_words(), 90));
        }
        if points.len() > 3 {
            lines.push(format!(
                "{} more. Call open_points with {{}}.",
                points.len() - 3
            ));
        }
        Some(lines.join("\n"))
    }

    fn points_in(
        &mut self,
        project: String,
        author: PointAuthor,
        action: OpenPoints,
        now_ms: u64,
    ) -> Result<Vec<OpenPoint>> {
        let point = match action {
            OpenPoints::List => return Ok(self.open_in(&project).into_iter().cloned().collect()),
            OpenPoints::Add { text, waits_for } => {
                let text = sentence(&text)?;
                let open = self.open_in(&project);
                let key = normalized(&text);
                if let Some(point) = open
                    .iter()
                    .copied()
                    .find(|point| normalized(&point.text) == key)
                {
                    return Ok(vec![point.clone()]);
                }
                ensure!(
                    open.len() < OPEN_LIMIT,
                    "There are already {OPEN_LIMIT} open points. Close some first."
                );
                ensure!(
                    self.last_point < i64::MAX as u64,
                    "There are no more point numbers."
                );
                self.last_point += 1;
                OpenPoint {
                    id: PointId(self.last_point),
                    text,
                    added_by: author,
                    at_ms: now_ms,
                    state: PointState::Open { waits_for },
                }
            }
            OpenPoints::Close {
                id,
                result,
                users_words,
            } => {
                let words = users_words.as_deref().and_then(super::work::users_words);
                let saved = self
                    .points
                    .get(&id)
                    .filter(|saved| saved.project == project)
                    .context("No such point in this project. List the open points first.")?;
                match saved.point.state {
                    PointState::Open {
                        waits_for: WaitsFor::User,
                    } if author != PointAuthor::User && words.is_none() => {
                        bail!(
                            "Only the user can close this point. If they answered in this chat, \
                            close it with their words in users_words."
                        )
                    }
                    PointState::Done { .. } => bail!("This point is already closed."),
                    PointState::Open { .. } => {}
                }
                let mut point = saved.point.clone();
                point.state = PointState::Done {
                    by: author,
                    at_ms: now_ms,
                    result: sentence(&result)?,
                    users_words: words.map(str::to_owned),
                };
                self.make_room_for_closed(&project);
                point
            }
        };
        let saved = SavedPoint {
            project,
            point: point.clone(),
        };
        self.effects.push(Effect::SavePoint(saved.clone()));
        self.points.insert(point.id, saved);
        Ok(vec![point])
    }

    fn make_room_for_closed(&mut self, project: &str) {
        let closed = self
            .points
            .values()
            .filter(|saved| saved.project == project)
            .filter_map(|saved| match saved.point.state {
                PointState::Done { at_ms, .. } => Some((at_ms, saved.point.id)),
                PointState::Open { .. } => None,
            });
        // The highest number is also the counter on restart, even if the clock went back.
        if closed.clone().count() >= CLOSED_LIMIT
            && let Some((_, id)) = closed.filter(|(_, id)| id.0 != self.last_point).min()
        {
            self.points.remove(&id);
            self.effects.push(Effect::ForgetPoint(id));
        }
    }
}

fn sentence(text: &str) -> Result<String> {
    let text = text.trim();
    ensure!(
        !text.is_empty() && !text.contains(['\r', '\n']) && text.chars().count() <= 240,
        "Write one line of up to 240 characters."
    );
    Ok(text.to_owned())
}

fn normalized(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}
