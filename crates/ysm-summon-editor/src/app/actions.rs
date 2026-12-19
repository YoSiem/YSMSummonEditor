//! Reduces [`Action`]s pushed by views and dialogs.

use eframe::egui;
use ysm_core::model::EntryField;
use ysm_core::random_group::RandomSkillGroup;
use ysm_core::session::TreeRef;

use super::EditorApp;
use super::save_flow::SaveOrigin;
use crate::action::{Action, PickerPurpose};
use crate::dialogs::message::{ButtonStyle, MessageKind};
use crate::dialogs::random_group::RandomGroupDialog;
use crate::dialogs::settings::SettingsDialog;
use crate::dialogs::skill_edit::SkillEditDialog;
use crate::dialogs::skill_picker::SkillPickerDialog;
use crate::dialogs::{Dialog, MessageDialog};
use crate::icons;
use crate::worker::{Command, SkillHoverRequest};

impl EditorApp {
    pub(super) fn handle_action(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::OpenAssistant => self.assistant.open = true,
            Action::ResumeAssistant => self.assistant.resume(&self.state, self.chain_generation, &self.worker),
            Action::ImportAssistant(path) => {
                self.open_draft(path);
            }
            Action::ExportAssistant(path) => self.assistant.export_draft(&self.state, self.chain_generation, path),
            Action::AskAssistant => self.assistant.send(&self.state, self.chain_generation, &self.worker),
            Action::PrepareAssistant => self.assistant.prepare(&self.state, self.chain_generation, &self.worker),
            Action::ApplyAssistant => {
                if self.assistant.apply(&mut self.state, self.chain_generation) {
                    self.state.hover_tooltips.clear();
                    self.rebuild_assets();
                }
            }
            Action::Command(command) => self.worker.send(command),
            Action::Toast(kind, text) => self.toasts.push(kind, text),
            Action::CopyText(text) => ctx.copy_text(text),

            // ---- summon list ----
            Action::Search => self.search_summons(),
            Action::FocusSearch => self.state.focus_search = true,
            Action::SelectSummon(summon) => {
                if self.state.session.has_changes() {
                    let dialog = MessageDialog::new(
                        MessageKind::Question,
                        "Unsaved changes",
                        format!(
                            "The current summon has staged changes. What should happen before opening {}?",
                            summon.summon_name
                        ),
                    )
                    .button(icons::SAVE, "Save", ButtonStyle::Primary, Some(Action::SaveAndSwitch(summon.clone())))
                    .button(icons::DISCARD, "Discard", ButtonStyle::Danger, Some(Action::SwitchSummon(summon)))
                    .button(icons::CLOSE, "Cancel", ButtonStyle::Plain, None);
                    self.push_dialog(Dialog::message(dialog));
                } else {
                    self.load_chain(summon);
                }
            }
            Action::SwitchSummon(summon) => self.load_chain(summon),
            Action::SaveAndSwitch(summon) => self.start_save(SaveOrigin::SummonSwitch(summon)),
            Action::Reload => {
                let Some(summon) = self.current_summon.clone() else {
                    self.search_summons();
                    return;
                };
                if self.state.session.has_changes() {
                    let dialog = MessageDialog::new(
                        MessageKind::Warning,
                        "Reload from database",
                        "Reloading discards every staged change of this summon.",
                    )
                    .button(
                        icons::REFRESH,
                        "Discard and reload",
                        ButtonStyle::Danger,
                        Some(Action::SwitchSummon(summon)),
                    )
                    .button(icons::CLOSE, "Cancel", ButtonStyle::Plain, None);
                    self.push_dialog(Dialog::message(dialog));
                } else {
                    self.load_chain(summon);
                }
            }

            // ---- toolbar ----
            Action::Save => self.start_save(SaveOrigin::Toolbar),
            Action::Undo => {
                if self.state.session.undo() {
                    self.state.hover_tooltips.clear();
                    self.set_status("Undone.");
                }
            }
            Action::Redo => {
                if self.state.session.redo() {
                    self.state.hover_tooltips.clear();
                    self.set_status("Redone.");
                }
            }
            Action::AskDiscardAll => {
                let count = self.state.session.change_count();
                let dialog = MessageDialog::new(
                    MessageKind::Warning,
                    "Discard staged changes",
                    format!("Discard all {count} staged change(s)? Trees, skills, stats and random groups return to their database state."),
                )
                .button(icons::DISCARD, "Discard all", ButtonStyle::Danger, Some(Action::DiscardAll))
                .button(icons::CLOSE, "Cancel", ButtonStyle::Plain, None);
                self.push_dialog(Dialog::message(dialog));
            }
            Action::DiscardAll => {
                self.state.hover_tooltips.clear();
                self.state.session.discard_all();
                self.set_status("Staged changes discarded.");
            }
            Action::OpenStats => {
                if let Some(chain) = self.state.session.chain() {
                    let summon_id = chain.stage3.summon_id;
                    let earlier_ids = if !self.state.demo
                        && self.state.settings.database.engine == ysm_data::DatabaseEngine::MariaDb
                    {
                        chain.ordered().iter().map(|form| form.summon_id).filter(|id| *id != summon_id).collect()
                    } else {
                        Vec::new()
                    };
                    self.worker.send(Command::LoadScaling { summon_id, earlier_ids });
                    self.set_status("Loading stat scaling…");
                }
            }
            Action::Reconnect => {
                if !matches!(self.save, super::save_flow::SaveFlow::Idle) {
                    return;
                }
                self.set_status("Reconnecting…");
                self.connect();
            }
            Action::OpenSettings => {
                let dialog = SettingsDialog::new(&self.state.settings, self.state.demo);
                self.push_dialog(Dialog::Settings(Box::new(dialog)));
            }
            Action::SetSaveToSql(to_sql) => {
                self.state.settings.save_to_sql_mode = to_sql;
                self.save_settings();
                self.set_status(if to_sql { "Save mode set to .sql (staged export)." } else { "Save mode set to DB." });
            }

            // ---- tree panel ----
            Action::SetStage(stage) => {
                self.state.active_stage = stage;
                self.state.selected_row = None;
                self.state.selected_effective = None;
            }
            Action::SetSlot(slot) => {
                self.state.active_slot = slot;
                self.state.selected_row = None;
            }
            Action::SelectRow(uid) => self.state.selected_row = uid,
            Action::SelectEffective(key) => self.state.selected_effective = key,
            Action::AddRow(tree) => {
                if let Some(uid) = self.state.session.add_row(tree, 0) {
                    self.state.selected_row = Some(uid);
                    self.set_status("Row added. Enter a skill ID or use Change Skill.");
                }
            }
            Action::OpenSkillPicker(purpose) => {
                self.push_dialog(Dialog::SkillPicker(Box::new(SkillPickerDialog::new(purpose))));
            }
            Action::SkillPicked { purpose, skill } => {
                let (skill_id, name) = (skill.skill_id, skill.skill_name.clone());
                self.state.session.ingest_skill_display([skill]);
                match purpose {
                    PickerPurpose::AddRow(tree) => {
                        if let Some(uid) = self.state.session.add_row(tree, skill_id) {
                            self.state.selected_row = Some(uid);
                            self.set_status(format!("Added {name} ({skill_id})."));
                        }
                    }
                    PickerPurpose::ChangeSkill(tree, uid) => {
                        if self.state.session.set_field(tree, uid, EntryField::SkillId, skill_id) {
                            self.set_status(format!("Skill changed to {name} ({skill_id})."));
                        }
                    }
                    PickerPurpose::BrowseSkills => self.handle_action(ctx, Action::EditSkill(skill_id)),
                    PickerPurpose::SkillTemplate => self.handle_action(ctx, Action::OpenNewSkill(skill_id)),
                }
            }
            Action::DuplicateRow(tree, uid) => {
                if let Some(copy) = self.state.session.duplicate_row(tree, uid) {
                    self.state.selected_row = Some(copy);
                    self.set_status("Row duplicated.");
                }
            }
            Action::AskDeleteRow(tree, uid) => self.ask_delete_row(tree, uid),
            Action::DeleteRow(tree, uid) => {
                if self.state.session.delete_row(tree, uid) {
                    self.set_status("Row deleted.");
                }
            }
            Action::SetField { tree, uid, field, value } => {
                if self.state.session.set_field(tree, uid, field, value) {
                    self.set_status(format!("{} set to {value}.", field.column()));
                }
            }
            Action::SetEffectiveLevels { stage, skill_id, lv, min, max } => {
                if self.state.session.set_effective_levels(stage, skill_id, lv, min, max) {
                    self.set_status("Matrix change staged.");
                }
            }
            Action::AskDeleteEffective { stage, skill_id, lv } => {
                let linked = self
                    .state
                    .session
                    .effective_rows(stage)
                    .iter()
                    .find(|row| (row.skill_id, row.lv) == (skill_id, lv))
                    .map_or(0, |row| row.linked);
                if linked == 0 {
                    return;
                }
                let dialog = MessageDialog::new(
                    MessageKind::Warning,
                    "Confirm delete",
                    format!(
                        "Delete {} ({skill_id}, Lv {lv}) from Evolution {stage}? This removes {linked} row(s).",
                        self.state.session.skill_name(skill_id)
                    ),
                )
                .button(
                    icons::DELETE,
                    "Delete",
                    ButtonStyle::Danger,
                    Some(Action::DeleteEffective { stage, skill_id, lv }),
                )
                .button(icons::CLOSE, "Cancel", ButtonStyle::Plain, None);
                self.push_dialog(Dialog::message(dialog));
            }
            Action::DeleteEffective { stage, skill_id, lv } => {
                let removed = self.state.session.delete_effective(stage, skill_id, lv);
                self.set_status(format!("Deleted {removed} row(s)."));
            }

            // ---- skills, groups, stats ----
            Action::EditSkill(skill_id) => {
                let session = &self.state.session;
                if let Some(record) = session.pending_skill_record(skill_id) {
                    let dialog = SkillEditDialog::new(record, None, session.skill_name(skill_id));
                    self.push_dialog(Dialog::SkillEdit(Box::new(dialog)));
                    return;
                }
                self.worker.send(Command::LoadSkillRecord { skill_id });
                self.set_status(format!("Loading skill {skill_id}…"));
            }
            Action::OpenNewSkill(skill_id) => {
                let session = &self.state.session;
                if let Some(template) = session.pending_skill_template(skill_id) {
                    let dialog = SkillEditDialog::new_skill(template, session.skill_name(skill_id));
                    self.push_dialog(Dialog::SkillEdit(Box::new(dialog)));
                    return;
                }
                self.worker.send(Command::LoadSkillTemplate { skill_id, draft: None });
                self.set_status(format!("Loading skill template {skill_id}…"));
            }
            Action::OpenNewSkillDraft(mut record, name) => {
                let skill_id = record.skill_id;
                if let Some(template) = self.state.session.pending_skill_template(skill_id) {
                    record.skill_id = template.skill_id;
                    let dialog = SkillEditDialog::new_skill(record, name);
                    self.push_dialog(Dialog::SkillEdit(Box::new(dialog)));
                } else {
                    let draft = Some(Box::new((record, name)));
                    self.worker.send(Command::LoadSkillTemplate { skill_id, draft });
                    self.set_status(format!("Loading skill template {skill_id}…"));
                }
            }
            Action::RequestSkillHover(key, display) => {
                if let Some(generation) = self.state.hover_tooltips.begin(key) {
                    let session = &self.state.session;
                    self.worker.send(Command::LoadSkillHover(Box::new(SkillHoverRequest {
                        key,
                        generation,
                        display,
                        draft: session.pending_skill_record(key.skill_id),
                        update: session.pending_skill(key.skill_id).cloned(),
                    })));
                }
            }
            Action::StageSkillInsert(insert) => {
                let skill_id = insert.skill_id;
                match self.state.session.stage_skill_insert(insert) {
                    Ok(()) => self.set_status(format!("New skill {skill_id} staged for save.")),
                    Err(error) => self.push_dialog(Dialog::message(MessageDialog::error(
                        "New skill",
                        "Could not stage the new skill.",
                        error,
                    ))),
                }
            }
            Action::StageSkillUpdate(update) => {
                let (skill_id, count) = (update.skill_id, update.changes.len());
                self.state.hover_tooltips.invalidate_skill(skill_id);
                self.state.session.stage_skill_update(update);
                self.set_status(if count == 0 {
                    format!("Skill {skill_id} has no staged changes.")
                } else {
                    format!("Skill {skill_id} staged for save ({count} column(s)).")
                });
            }
            Action::CreateGroup(tree, uid) => self.worker.send(Command::NextRandomGroupId { tree, uid }),
            Action::EditGroup(tree, uid) => {
                let session = &self.state.session;
                let Some(group_id) = session
                    .tree(tree)
                    .and_then(|t| t.row(uid))
                    .map(|row| row.entry.skill_group_id)
                    .filter(|id| *id > 0)
                else {
                    return;
                };
                let group =
                    session.overlay_group(group_id).cloned().unwrap_or_else(|| RandomSkillGroup::empty(group_id));
                let dialog = RandomGroupDialog::new(tree, uid, &group, false);
                self.push_dialog(Dialog::RandomGroup(Box::new(dialog)));
            }
            Action::AskDetachGroup(tree, uid) => {
                let Some(group_id) =
                    self.state.session.tree(tree).and_then(|t| t.row(uid)).map(|row| row.entry.skill_group_id)
                else {
                    return;
                };
                let dialog = MessageDialog::new(
                    MessageKind::Question,
                    "Detach random group",
                    format!("Detach random group {group_id} from this tree row? The group itself is not deleted."),
                )
                .button(icons::DETACH, "Detach", ButtonStyle::Primary, Some(Action::DetachGroup(tree, uid)))
                .button(icons::CLOSE, "Cancel", ButtonStyle::Plain, None);
                self.push_dialog(Dialog::message(dialog));
            }
            Action::DetachGroup(tree, uid) => {
                if self.state.session.detach_group(tree, uid) {
                    self.set_status("Random group detached from the selected row.");
                }
            }
            Action::ApplyRandomGroup { attach_to, group } => {
                let (group_id, use_code) = (group.group_id, group.use_code());
                if let Some((tree, uid)) = attach_to {
                    if !self.state.session.attach_group(tree, uid, group) {
                        return;
                    }
                } else {
                    self.state.session.stage_random_group(group);
                }
                self.set_status(format!("Random group {group_id} staged (UseCode: {use_code})."));
            }
            Action::ApplyScaling(result) => {
                self.state.session.apply_scaling_edit(result);
                self.set_status("Stat scaling changes staged.");
            }

            // ---- settings ----
            Action::ApplySettings(settings) => self.apply_settings(settings, false),
            Action::DiscardAndSwitchDatabase(settings) => self.apply_settings(settings, true),

            // ---- save flow ----
            Action::SaveAnswer(answer) => self.on_save_answer(answer),
            Action::SaveCancelled => self.on_save_cancelled(),
            Action::ReviewConfirmed => self.on_review_confirmed(),
            Action::CommitConfirmed => self.on_commit_confirmed(),

            // ---- closing the window ----
            Action::AskExit => {
                self.exit_prompt_open = true;
                let dialog = MessageDialog::new(
                    MessageKind::Warning,
                    "Unsaved changes",
                    format!("{} staged change(s) have not been saved. Exit anyway?", self.state.session.change_count()),
                )
                .button(icons::DISCARD, "Discard and exit", ButtonStyle::Danger, Some(Action::Exit))
                .button(icons::CLOSE, "Stay", ButtonStyle::Plain, Some(Action::CancelExit))
                .on_dismiss(Action::CancelExit);
                self.push_dialog(Dialog::message(dialog));
            }
            Action::CancelExit => self.exit_prompt_open = false,
            Action::Exit => {
                self.exit_confirmed = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn apply_settings(&mut self, mut settings: Box<ysm_data::AppSettings>, discard_confirmed: bool) {
        let old = &self.state.settings.database;
        let new = &settings.database;
        let reconnect = !self.state.demo && old != new;
        let switch = reconnect
            && (old.engine != new.engine
                || old.server != new.server
                || old.effective_port() != new.effective_port()
                || old.database != new.database
                || old.user_id != new.user_id);
        if reconnect && !matches!(self.save, super::save_flow::SaveFlow::Idle) {
            self.set_status("Finish or cancel the current save before changing the connection.");
            return;
        }
        if switch && self.state.session.has_changes() && !discard_confirmed {
            let dialog = MessageDialog::new(
                MessageKind::Warning,
                "Switch database?",
                format!(
                    "Switching away from {} will discard {} staged change(s). Keep editing to save them first.",
                    old.display_target(),
                    self.state.session.change_count()
                ),
            )
            .button(icons::CLOSE, "Keep editing", ButtonStyle::Plain, None)
            .button(
                icons::DISCARD,
                "Discard and switch",
                ButtonStyle::Danger,
                Some(Action::DiscardAndSwitchDatabase(settings)),
            );
            self.push_dialog(Dialog::message(dialog));
            return;
        }
        if switch {
            self.state.session.clear();
            self.current_summon = None;
            self.state.selected_summon = None;
            self.state.selected_row = None;
            self.state.selected_effective = None;
            self.state.chain_loading = false;
            self.state.summons.clear();
            self.state.server_description.clear();
            self.dialogs.clear();
            self.save_countdown = None;
        }
        settings.save_to_sql_mode = self.state.settings.save_to_sql_mode;
        self.state.settings = *settings;
        self.save_settings();
        self.set_status("Settings saved.");
        if reconnect {
            self.connect();
        }
        self.rebuild_assets();
    }

    fn ask_delete_row(&mut self, tree: TreeRef, uid: u64) {
        let session = &self.state.session;
        let Some(row) = session.tree(tree).and_then(|t| t.row(uid)) else {
            return;
        };
        let skill_id = row.entry.skill_id;
        // A freshly added empty row is not worth a confirmation.
        if row.is_new() && skill_id <= 0 {
            self.state.session.delete_row(tree, uid);
            return;
        }
        let dialog = MessageDialog::new(
            MessageKind::Warning,
            "Confirm delete",
            format!(
                "Delete {} ({skill_id}) from Evolution {}, Tree {}?",
                session.skill_name(skill_id),
                tree.stage,
                tree.slot
            ),
        )
        .button(icons::DELETE, "Delete", ButtonStyle::Danger, Some(Action::DeleteRow(tree, uid)))
        .button(icons::CLOSE, "Cancel", ButtonStyle::Plain, None);
        self.push_dialog(Dialog::message(dialog));
    }
}

#[cfg(test)]
mod database_switch_tests {
    use super::super::*;
    use ysm_data::{DbSettings, InMemoryRepository, SummonRepository, loader};

    #[test]
    fn database_switch_waits_for_discard_then_drops_the_previous_chain_and_selection() {
        let ctx = egui::Context::default();
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::new(dir.path().join("settings.json"));
        let settings = AppSettings {
            database: DbSettings {
                server: "host".into(),
                database: "A".into(),
                user_id: "editor".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut state = AppState::new(settings.clone(), false);
        let mut repo = InMemoryRepository::demo();
        let summon = repo.summon_by_id(1013).unwrap().unwrap();
        state.session.load(loader::load_chain(&mut repo, &summon).unwrap());
        state.selected_summon = Some(summon.summon_id);
        state.active_stage = 3;
        state.selected_row = state.session.add_row(state.active_tree_ref(), 42);
        state.summons.push(summon.clone());
        let staged = state.session.build_commit_request();
        assert!(!staged.is_empty());
        let (worker, commands) = WorkerHandle::without_thread();
        let mut app = EditorApp::with_state(&ctx, state, store, Toasts::default(), worker);
        app.current_summon = Some(summon);

        // A password update reconnects to A without discarding the edits needed for a save.
        let mut renewed = settings;
        renewed.database.password = "fixture".into();
        app.handle_action(&ctx, Action::ApplySettings(Box::new(renewed.clone())));
        assert!(matches!(commands.try_recv(), Ok(Command::Connect(db)) if db == renewed.database));
        assert_eq!(app.state.session.build_commit_request(), staged);
        let _ = commands.try_iter().count();

        let mut next = renewed;
        next.database.database = "B".into();
        let generation = app.chain_generation;
        app.handle_action(&ctx, Action::ApplySettings(Box::new(next.clone())));
        assert_eq!(app.state.settings.database.database, "A");
        assert_eq!(app.state.session.build_commit_request(), staged);
        assert_eq!(app.chain_generation, generation);
        assert!(commands.try_recv().is_err());
        assert_eq!(app.dialogs.len(), 1);

        app.handle_action(&ctx, Action::DiscardAndSwitchDatabase(Box::new(next)));
        assert!(matches!(commands.try_recv(), Ok(Command::Connect(db)) if db.database == "B"));
        assert!(!app.state.session.is_loaded());
        assert!(
            app.current_summon.is_none() && app.state.selected_summon.is_none() && app.state.selected_row.is_none()
        );
        assert!(app.state.summons.is_empty());
        assert!(app.chain_generation > generation);
        assert!(app.dialogs.is_empty());
    }
}
