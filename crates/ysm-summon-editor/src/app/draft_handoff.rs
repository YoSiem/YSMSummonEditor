//! Open a portable draft from an empty editor. The normal assistant import owns review and staging.
use std::path::PathBuf;

use super::EditorApp;
use crate::dialogs::{Dialog, MessageDialog};
use crate::state::ConnectionStatus;
use crate::worker::{Command, Outcome};
use ysm_agent::DraftFile;
use ysm_core::session::ChainBundle;

impl EditorApp {
    pub(crate) fn startup_draft(&mut self, option: Result<Option<PathBuf>, String>) {
        match option {
            Ok(Some(path)) => self.open_draft(path),
            Err(error) => self.draft_error(error),
            Ok(None) => {}
        }
    }

    pub(super) fn open_draft(&mut self, path: PathBuf) {
        if self.assistant.busy() {
            self.draft_error("Wait for the active assistant request to finish.");
            return;
        }
        if self.state.session.is_loaded() || self.state.session.has_changes() {
            // The existing import checks the exact selection and keeps all staged work.
            self.assistant.import_draft(&self.state, self.chain_generation, &self.worker, path);
            return;
        }
        if !self.state.connection.is_ready() && self.state.connection != ConnectionStatus::Connecting {
            self.draft_error("Connect to the target database in Settings or open a demo draft with --demo.");
            return;
        }
        self.chain_generation += 1;
        self.state.chain_loading = true;
        self.set_status("Locating the draft's summon and evolution…");
        self.worker.send(Command::LoadDraftTarget { path, generation: self.chain_generation });
    }

    pub(super) fn draft_target_loaded(&mut self, generation: u64, result: Outcome<Box<(DraftFile, ChainBundle)>>) {
        if generation != self.chain_generation {
            return;
        }
        self.state.chain_loading = false;
        let loaded = match result {
            Ok(loaded) => loaded,
            Err(error) => {
                self.draft_error(error.to_string());
                return;
            }
        };
        let (draft, chain) = *loaded;
        let Some(summon) = chain.chain.stage(draft.stage).filter(|s| s.summon_id == draft.summon_id).cloned() else {
            self.draft_error(format!(
                "Summon #{} does not occupy evolution {} in this database.",
                draft.summon_id, draft.stage
            ));
            return;
        };
        if self.state.session.is_loaded() || self.state.session.has_changes() || self.assistant.busy() {
            self.draft_error("The editor selection or pending work changed. Import the draft again.");
            return;
        }
        self.state.session.load(chain);
        self.state.hover_tooltips.clear();
        self.state.selected_summon = Some(summon.summon_id);
        self.current_summon = Some(summon);
        self.state.active_stage = draft.stage;
        self.state.active_slot = draft.slot;
        self.state.selected_row = None;
        self.state.selected_effective = None;
        self.set_status("Draft target loaded for review.");
        self.assistant.import_parsed_draft(&self.state, generation, &self.worker, draft);
    }

    fn draft_error(&mut self, details: impl Into<String>) {
        self.set_status("Could not open the draft.");
        self.push_dialog(Dialog::message(MessageDialog::error(
            "Open draft",
            "The draft could not be opened for review.",
            details.into(),
        )));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::AppState;
    use crate::widgets::toast::Toasts;
    use crate::worker::WorkerHandle;
    use eframe::egui;
    use serde_json::json;
    use std::time::{Duration, Instant};
    use ysm_core::session::{EditSession, TreeRef};
    use ysm_data::{AppSettings, InMemoryRepository, SettingsStore, SummonRepository, loader};

    fn editor(ctx: &egui::Context, dir: &std::path::Path) -> EditorApp {
        crate::theme::apply(ctx);
        let state = AppState::new(AppSettings::default(), true);
        let mut app = EditorApp::with_state(
            ctx,
            state,
            SettingsStore::new(dir.join("settings.json")),
            Toasts::default(),
            WorkerHandle::spawn(ctx.clone()),
        );
        app.connect();
        app
    }

    fn finish(app: &mut EditorApp, ctx: &egui::Context) {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            while let Some(event) = app.worker.try_recv() {
                app.handle_event(event);
            }
            let mut frame = ctx.run_ui(Default::default(), |ui| {
                app.assistant.show(ui.ctx(), &app.state, &mut app.textures, &mut Vec::new())
            });
            frame.textures_delta.clear();
            if !app.state.chain_loading && !app.assistant.busy() && app.state.connection != ConnectionStatus::Connecting
            {
                return;
            }
            assert!(Instant::now() < deadline, "Draft handoff timed out.");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn gui_handoff_opens_bound_bom_draft_on_the_exact_form_without_staging() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Żar A.ysm.json");
        let mut db = InMemoryRepository::demo();
        let summon = db.summon_by_id(1011).unwrap().unwrap();
        let mut source = EditSession::new();
        source.load(loader::load_chain(&mut db, &summon).unwrap());
        let t = TreeRef::new(1, 3);
        let uid = source.tree(t).unwrap().rows[0].uid;
        let original:DraftFile=serde_json::from_value(json!({"version":1,"summon_id":1011,"stage":1,"slot":3,"title":"Draft handoff","operations":[{"op":"edit_row","uid":uid,"fields":{"lv":36}}]})).unwrap();
        let draft = original.bound(&source).unwrap();
        let mut bytes = vec![0xef, 0xbb, 0xbf];
        bytes.extend(serde_json::to_vec(&draft).unwrap());
        std::fs::write(&path, bytes).unwrap();
        let ctx = egui::Context::default();
        let mut app = editor(&ctx, dir.path());
        app.startup_draft(Ok(Some(path)));
        finish(&mut app, &ctx);
        assert_eq!(app.state.selected_summon, Some(1011));
        assert_eq!(app.state.active_tree_ref(), t);
        assert!(app.state.session.build_commit_request().is_empty());
        assert!(app.assistant.open && app.dialogs.is_empty());
        // Only a materialized review can be exported. Reopening preserves its durable row selector.
        let out = dir.path().join("roundtrip.ysm.json");
        app.assistant.export_draft(&app.state, app.chain_generation, out.clone());
        let reviewed = crate::assistant::read_draft(&out).unwrap();
        assert_eq!(reviewed.operations, draft.operations);
        assert!(reviewed.operations[0].get("uid").is_none());
    }

    #[test]
    fn gui_handoff_reports_missing_target_wrong_stage_and_invalid_json() {
        let ctx = egui::Context::default();
        let dir = tempfile::tempdir().unwrap();
        let mut app = editor(&ctx, dir.path());
        let path = dir.path().join("bad.json");
        for data in ["{".into(),json!({"version":1,"summon_id":999999,"stage":1,"slot":1,"title":"Missing target","operations":[{"op":"assign_skill","skill_id":40005}]}).to_string(),
            json!({"version":1,"summon_id":1011,"stage":3,"slot":1,"title":"Wrong evolution","operations":[{"op":"assign_skill","skill_id":40005}]}).to_string()]{
            std::fs::write(&path,data).unwrap();
            app.open_draft(path.clone());finish(&mut app,&ctx);
            assert!(!app.state.session.is_loaded());assert!(app.dialogs.pop().is_some());
        }
        app.state.connection = ConnectionStatus::NotConfigured;
        app.open_draft(path);
        assert!(!app.state.chain_loading && !app.dialogs.is_empty());
    }

    #[test]
    fn startup_args_accept_spaces_either_flag_order_and_reject_missing_paths() {
        let args = |s: &[&str]| crate::startup_options(s.iter().map(std::ffi::OsString::from));
        let path = Some(PathBuf::from("folder name/Ω.json"));
        assert_eq!(args(&["--draft", "folder name/Ω.json", "--demo"]), (true, Ok(path.clone())));
        assert_eq!(args(&["--demo", "--draft", "folder name/Ω.json"]), (true, Ok(path)));
        assert_eq!(args(&[]), (false, Ok(None)));
        assert!(args(&["--draft", "--demo"]).1.is_err());
        assert!(args(&["--draft", "one", "--draft", "two"]).1.is_err());
    }
}
