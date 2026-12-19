//! Picks a skill by name or ID, to add a tree row or change a row's skill.

use eframe::egui;

use super::DialogContext;
use super::skill_search::{SearchInteraction, SkillSearch};
use crate::action::{Action, PickerPurpose};
use crate::icons;
use crate::theme::color;
use crate::widgets::{self, modal};
use crate::worker::Event;

const LIST_HEIGHT: f32 = 432.0;

pub struct SkillPickerDialog {
    purpose: PickerPurpose,
    search: SkillSearch,
}

impl SkillPickerDialog {
    pub fn new(purpose: PickerPurpose) -> Self {
        Self { purpose, search: SkillSearch::new(purpose != PickerPurpose::SkillTemplate) }
    }

    pub fn on_event(&mut self, event: &Event) {
        self.search.on_event(event);
    }

    pub fn show(&mut self, ctx: &egui::Context, id: egui::Id, env: &mut DialogContext<'_>) -> bool {
        let (title, submit_label, hint) = match self.purpose {
            PickerPurpose::AddRow(_) => ("Add Skill", "Select", "Double-click a skill or press Enter to pick it."),
            PickerPurpose::ChangeSkill(..) => {
                ("Change Skill", "Select", "Double-click a skill or press Enter to pick it.")
            }
            PickerPurpose::BrowseSkills => ("Skills", "Edit Skill", "Find a skill by name or ID."),
            PickerPurpose::SkillTemplate => {
                ("Choose a starting skill", "Continue to effects", "Copies settings into the draft.")
            }
        };
        let mut picked = None;
        let mut cancelled = false;
        let mut create = false;

        let outcome = modal::show(ctx, id, icons::ADD_SKILL, color::ACCENT_BRIGHT, title, 520.0, |ui| {
            widgets::control_row(
                ui,
                |ui| {
                    if self.purpose == PickerPurpose::BrowseSkills {
                        create = widgets::button(ui, icons::ADD_SKILL, "Create skill…").clicked();
                    }
                },
                |ui| self.search.status(ui),
            );
            if let SearchInteraction::Activated(skill) = self.search.show(ui, env, LIST_HEIGHT, None) {
                picked = Some(skill);
            }

            modal::footer(ui, |ui| {
                if widgets::button(ui, icons::CLOSE, "Cancel").clicked() {
                    cancelled = true;
                }
                let selected = self.search.selected_skill().cloned();
                if widgets::primary_button_enabled(ui, selected.is_some(), icons::CHECK, submit_label).clicked() {
                    picked = selected;
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.label(widgets::caption(hint));
                });
            });
        });

        if let Some(skill) = picked {
            env.actions.push(Action::SkillPicked { purpose: self.purpose, skill });
            return false;
        }
        if create {
            env.actions.push(Action::OpenSkillPicker(PickerPurpose::SkillTemplate));
            return false;
        }
        !(cancelled || outcome.dismissed)
    }
}
