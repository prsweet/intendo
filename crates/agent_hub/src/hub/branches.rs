use agent_hub_client::{Call, Project, ProposePlan, Work};
use agent_worktrees::Missing;
use anyhow::{Result, ensure};

use super::{Answer, ClientId, Hub, Input};
use crate::core::Caller;

pub(crate) enum BeforePlan {
    Advise(Work),
    Propose(Caller, ProposePlan),
}

pub(crate) struct Checked {
    client: ClientId,
    call: u64,
    project: Project,
    next: BeforePlan,
    result: Result<(), Missing>,
}

impl Hub {
    pub(super) fn check_branches(
        &self,
        client: ClientId,
        call: u64,
        project: Project,
        next: BeforePlan,
    ) -> Result<Answer> {
        let inputs = self.inputs.clone();
        smol::spawn(async move {
            let result = agent_worktrees::check_branches(project.root()).await;
            let checked = Checked {
                client,
                call,
                project,
                next,
                result,
            };
            if inputs
                .send(Input::BranchesChecked(Box::new(checked)))
                .is_err()
            {
                log::debug!("the hub ended while checking whether branches can start");
            }
        })
        .detach();
        Ok(Answer::Later)
    }

    pub(super) fn branches_checked(&mut self, checked: Checked, now_ms: u64) {
        let Checked {
            client,
            call,
            project,
            next,
            result,
        } = checked;
        if !self.clients.contains_key(&client) {
            return;
        }
        let answer = match next {
            BeforePlan::Advise(mut work) => {
                if let Err(missing) = result {
                    work.text.push_str("\n\n");
                    work.text.push_str(&missing.to_string());
                }
                serde_json::to_value(work)
                    .map(Answer::Now)
                    .map_err(Into::into)
            }
            BeforePlan::Propose(caller, proposal) => {
                result.map_err(anyhow::Error::from).and_then(|()| {
                    // The agent can have moved or lost its role while Git answered.
                    self.core.may_call(&caller, ProposePlan::CALLERS)?;
                    let (_, current) = self.core.place_of(&caller, None)?;
                    ensure!(
                        current == project,
                        "The project changed while Git was checking it, so propose the plan again."
                    );
                    self.check_commands(
                        &caller,
                        proposal.branches.iter().flat_map(|branch| &branch.steps),
                    )?;
                    let plan = self.core.propose(&caller, proposal, now_ms)?;
                    Ok(Answer::Now(serde_json::to_value(plan)?))
                })
            }
        };
        self.finish_call(client, call, answer);
    }
}
