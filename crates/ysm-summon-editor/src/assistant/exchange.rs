//! Portable draft files connect external CLI/MCP sessions with the normal desktop review.
use super::{
    Chat, Design, Outcome, Target, Task, Update, design::Attachment, preview::Preview, review_proposal, task_run,
};
use crate::state::AppState;
use crate::worker::WorkerHandle;
use serde_json::json;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use ysm_agent::DraftFile;
use ysm_data::DataError;

pub(crate) fn read_draft(path: &Path) -> Result<DraftFile, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.take(4 * 1024 * 1024 + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() > 4 * 1024 * 1024 {
        return Err("Draft file exceeds 4 MiB.".into());
    }
    let draft: DraftFile = serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes))
        .map_err(|e| format!("Invalid draft JSON: {e}"))?;
    draft.validate()?;
    Ok(draft)
}

impl Chat {
    pub fn import_draft(&mut self, state: &AppState, generation: u64, worker: &WorkerHandle, path: PathBuf) {
        self.import_source(state, generation, worker, move || read_draft(&path));
    }

    pub fn import_parsed_draft(&mut self, state: &AppState, generation: u64, worker: &WorkerHandle, draft: DraftFile) {
        self.import_source(state, generation, worker, move || Ok(draft));
    }

    fn import_source(
        &mut self,
        state: &AppState,
        generation: u64,
        worker: &WorkerHandle,
        source: impl FnOnce() -> Result<DraftFile, String> + Send + 'static,
    ) {
        if self.busy() {
            return;
        }
        let Some(scope) = task_run::Scope::from_state(state) else {
            self.failed("Select the target summon and evolution first.".into());
            return;
        };
        let tree = state.active_tree_ref();
        let session = state.session.clone();
        let target = Target { generation, tree, before: Box::new(session.build_commit_request()) };
        self.cancel = Arc::default();
        let reader = worker.assistant_reader().cancellable(Arc::clone(&self.cancel));
        self.open = true;
        self.start(Task::Import, move |tx| {
            let draft = source()?;
            draft.validate()?;
            if draft.summon_id != scope.summon_id || draft.stage != tree.stage || draft.slot != tree.slot {
                return Err(format!(
                    "Select summon {}, evolution {}, tree {} to review this draft.",
                    draft.summon_id, draft.stage, draft.slot
                ));
            }
            let ops = draft.resolved_operations(&session)?;
            let definition = draft.clone();
            let original = session.clone();
            let inputs = reader.query(move |repo| {
                ysm_agent::load_draft(&original, tree, &definition, repo).map_err(DataError::Invalid)
            })?;
            let design = Design {
                title: draft.title,
                operations: ops,
                icon: draft.icon.map(serde_json::from_value).transpose().map_err(|e| e.to_string())?,
                assertions: draft.assertions,
            };
            design.validate()?;
            let preview = Preview::build(&session, tree, &inputs, &json!(design.operations), |query| {
                let query = query.clone();
                reader.query(move |repo| repo.skill_tooltip_data(&query))
            })?;
            let p = review_proposal(&session, target, Box::new(inputs), design.clone())?;
            tx.send(Update::Design(Box::new(Attachment { design, preview }))).map_err(|_| "Chat closed.")?;
            Ok(Outcome::Answer(Box::new(p)))
        });
    }

    pub fn export_draft(&mut self, state: &AppState, generation: u64, path: PathBuf) {
        let Some(p) = &self.proposal else {
            return;
        };
        let result = (|| -> Result<(), String> {
            if !p.target.matches(state, generation) {
                return Err("Selection or edits changed. Prepare a fresh review before exporting.".into());
            }
            let scope = task_run::Scope::from_state(state).ok_or("Select the target summon first.")?;
            let draft = task_run::draft_file(&p.design, &scope, &state.session)?;
            let parent = path.parent().ok_or("Choose an output directory.")?;
            let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
            serde_json::to_writer_pretty(&mut temp, &draft).map_err(|e| e.to_string())?;
            temp.write_all(b"\n").and_then(|()| temp.as_file().sync_all()).map_err(|e| e.to_string())?;
            temp.persist(path).map_err(|e| e.error.to_string())?;
            Ok(())
        })();
        match result {
            Ok(()) => self.note("editor", "Portable draft exported.".into()),
            Err(error) => self.failed(error),
        }
    }
}
