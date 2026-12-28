use std::collections::BTreeSet;

use agent_hub_client::{History, HistoryAnswer, Outcome, Request, RequestId};

use super::words;

pub(crate) fn answer_files(request: &Request) -> impl Iterator<Item = &str> {
    let places = match &request.outcome {
        Outcome::Answered { places, .. } => places.as_slice(),
        _ => &[],
    };
    places.iter().map(|place| {
        place
            .split_once(':')
            .map_or(place.as_str(), |(file, _)| file)
    })
}

pub(crate) fn matches_answer(request: &Request, question: &History) -> bool {
    let Outcome::Answered { text, .. } = &request.outcome else {
        return false;
    };
    match question {
        History::File { file } | History::Line { file, .. } => {
            answer_files(request).any(|path| path == file.as_str())
        }
        History::Search { query } => {
            let query = query.trim();
            if answer_files(request).any(|path| path == query) {
                return true;
            }
            let query = query.to_lowercase();
            let words = format!("{} {text}", request.task).to_lowercase();
            query.split_whitespace().all(|word| words.contains(word))
        }
        History::Recent {} => true,
        History::Detail { .. } => false,
    }
}

pub(crate) fn append_answers(
    result: &mut HistoryAnswer,
    question: &History,
    answers: &[Request],
    newer: &BTreeSet<RequestId>,
) {
    let full = matches!(question, History::Detail { .. });
    if answers.is_empty() {
        if full || matches!(question, History::File { .. }) {
            result.text = "No matching answer in this project.".into();
        }
        return;
    }
    let mut lines = Vec::new();
    if !result.text.is_empty() {
        lines.push(std::mem::take(&mut result.text));
    }
    for answer in answers {
        let Outcome::Answered { text, .. } = &answer.outcome else {
            continue;
        };
        let day = answer
            .finished_ms
            .map_or_else(|| "unknown day".to_owned(), words::day);
        let changed = if newer.contains(&answer.id) {
            " · newer commit to a cited file"
        } else {
            ""
        };
        let heading = format!(
            "answer-{} · {} → {} · {day}{changed}",
            answer.id, answer.to.name, answer.from.name
        );
        if full {
            lines.push(format!("{heading}\n{}", answer.report()));
        } else {
            let start = text
                .split_whitespace()
                .take(80)
                .collect::<Vec<_>>()
                .join(" ");
            lines.push(format!("{heading} · {}", words::clip(&start, 100)));
        }
    }
    result.text = lines.join("\n");
}
