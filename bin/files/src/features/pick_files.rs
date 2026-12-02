//! File-chooser modes, filters and selection results.
mod model;
pub(crate) use model::{Filter, Options, Outcome, OutcomeSlot};

mod session;
pub(crate) use session::{
    AcceptPlan, ActivatedFile, ActivatedPath, Projection, SaveDecision, Session,
    inspect_activated_path, prepare_save_targets,
};
mod targets;

#[cfg(test)]
mod tests;
