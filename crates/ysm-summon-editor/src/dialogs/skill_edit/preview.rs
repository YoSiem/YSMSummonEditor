use eframe::egui::{self, Color32, DragValue, Frame, RichText, ScrollArea, Stroke, TextureId, Ui};
use ysm_core::skill_tooltip::{
    SkillTooltipInput, SkillTooltipResources, SkillTooltipState, TooltipMissingInput, build_skill_tooltip,
};
use ysm_core::value::SkillRecord;
use ysm_data::skill_tooltips::{SkillTooltipData, SkillTooltipQuery};

use super::super::next_generation;
use super::state_reference::StateReference;
use crate::action::Action;
use crate::textures::TextureStore;
use crate::theme::{self, color, space};
use crate::widgets::{self, game_tooltip};
use crate::worker::{Command, Event};

pub(super) struct Preview {
    level: i32,
    enhance: i32,
    physical_attack: f64,
    magic_attack: f64,
    max_mp: i32,
    current_mp: i32,
    detail: bool,
    next_level: bool,
    key: Option<SkillTooltipQuery>,
    pending: Option<u64>,
    index_loaded: bool,
    sent: SkillTooltipQuery,
    error: Option<String>,
    data: SkillTooltipData,
    missing: Vec<TooltipMissingInput>,
    state_reference: StateReference,
}

impl Default for Preview {
    fn default() -> Self {
        Self {
            level: 1,
            enhance: 0,
            physical_attack: 1000.0,
            magic_attack: 1000.0,
            max_mp: 1000,
            current_mp: 1000,
            detail: true,
            next_level: false,
            key: None,
            pending: None,
            index_loaded: false,
            sent: Default::default(),
            error: None,
            data: Default::default(),
            missing: Vec::new(),
            state_reference: Default::default(),
        }
    }
}

impl Preview {
    pub(super) fn state_names(&self) -> &[(i32, String)] {
        &self.data.state_names
    }

    pub(super) fn request(&mut self, record: &SkillRecord, actions: &mut Vec<Action>) {
        let key = SkillTooltipQuery::for_record(record);
        let changed = self.key.as_ref() != Some(&key);
        if self.pending.is_some() {
            return;
        }
        let mut query = if changed { key.clone() } else { self.sent.clone() };
        if !changed && (self.error.is_some() || !query.add_missing(&self.missing)) {
            return;
        }
        let generation = next_generation();
        query.include_state_index = !self.index_loaded;
        self.pending = Some(generation);
        self.key = Some(key);
        self.sent = query.clone();
        self.error = None;
        if changed {
            self.missing.clear();
        }
        actions.push(Action::Command(Command::LoadSkillTooltip { generation, query: Box::new(query) }));
    }

    pub(super) fn on_event(&mut self, event: &Event) {
        let Event::SkillTooltipLoaded { generation, result } = event else { return };
        if self.pending != Some(*generation) {
            return;
        }
        self.pending = None;
        match result {
            Ok(data) => {
                self.data.strings.clone_from(&data.strings);
                self.data.states.clone_from(&data.states);
                self.data.item_name.clone_from(&data.item_name);
                self.data.enchant_skill.clone_from(&data.enchant_skill);
                self.data.formula_name_ids.clone_from(&data.formula_name_ids);
                if self.sent.include_state_index {
                    self.data.state_names.clone_from(&data.state_names);
                    self.index_loaded = true;
                }
            }
            Err(failure) => self.error = Some(failure.message.clone()),
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        record: &SkillRecord,
        fallback_name: &str,
        texture: TextureId,
        textures: &mut TextureStore,
        height: f32,
        fallback_template: Option<&str>,
    ) {
        let width = ui.available_width();
        ui.set_width(width);
        ui.set_height(height);
        ScrollArea::vertical().id_salt("skill-tooltip-preview").max_height(height).auto_shrink([false, false]).show(
            ui,
            |ui| {
                ui.horizontal(|ui| {
                    widgets::section_title(ui, "In-game preview");
                    if record.skill_id > 0 {
                        ui.label(widgets::caption(format!("#{0}", record.skill_id)));
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    preview_value(ui, "Skill level", &mut self.level, 1..=255);
                    preview_value(ui, "Card enhancement +", &mut self.enhance, 0..=255);
                });
                egui::CollapsingHeader::new("Simulated character stats").show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        preview_value(ui, "P. Atk", &mut self.physical_attack, 0.0..=100_000_000.0);
                        preview_value(ui, "M. Atk", &mut self.magic_attack, 0.0..=100_000_000.0);
                    });
                    ui.horizontal_wrapped(|ui| {
                        preview_value(ui, "Max MP", &mut self.max_mp, 0..=100_000_000);
                        preview_value(ui, "Current MP", &mut self.current_mp, 0..=self.max_mp);
                    });
                    ui.checkbox(&mut self.detail, "Detailed view");
                    ui.checkbox(&mut self.next_level, "Compare the next level");
                });
                ui.add_space(space::XS);

                let key = SkillTooltipQuery::for_record(record);
                let ready = self.pending.is_none() && self.key.as_ref() == Some(&key);
                let strings = |id: i32| self.data.strings.get(&id).map(String::as_str);
                let name = if ready { strings(key.name_id).unwrap_or(fallback_name) } else { fallback_name };
                let state = |id| self.data.states.get(&id).map(|(name, fields)| SkillTooltipState { name, fields });
                let name_id = |kind, id| self.data.formula_name_ids.get(&(kind, id)).copied();
                let template = if ready { strings(key.template_id).or(fallback_template) } else { None };
                let mut markup = String::new();
                if ready && self.error.is_none() {
                    let view = build_skill_tooltip(
                        SkillTooltipInput {
                            name,
                            template: template.unwrap_or_default(),
                            fields: record,
                            level: self.level,
                            enhance: self.enhance,
                            physical_attack: self.physical_attack,
                            magic_attack: self.magic_attack,
                            max_mp: self.max_mp,
                            current_mp: self.current_mp.min(self.max_mp),
                            detail: self.detail,
                            next_level: self.next_level,
                        },
                        SkillTooltipResources {
                            strings: &strings,
                            states: &state,
                            item_name: self.data.item_name.as_deref(),
                            enchant_skill: self.data.enchant_skill.as_ref(),
                            name_id: Some(&name_id),
                        },
                    );
                    markup = view.markup;
                    if view.missing_inputs != self.missing {
                        self.missing = view.missing_inputs;
                        ui.ctx().request_repaint();
                    }
                }
                Frame::new()
                    .fill(Color32::from_rgb(12, 13, 18))
                    .stroke(Stroke::new(1.0, color::BORDER_STRONG))
                    .corner_radius(theme::CARD_RADIUS)
                    .inner_margin(space::LG)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_top(|ui| {
                            widgets::game_icon(ui, texture, theme::ICON_SIZE);
                            ui.vertical(|ui| {
                                if !markup.trim().is_empty() {
                                    game_tooltip::render(ui, &markup, ui.available_width(), textures);
                                    return;
                                }
                                ui.label(RichText::new(game_tooltip::plain_skill_name(name)).strong());
                                if !ready {
                                    ui.label(widgets::muted("Loading tooltip resources…"));
                                } else if let Some(error) = &self.error {
                                    ui.label(RichText::new("Could not load tooltip resources").color(color::WARNING))
                                        .on_hover_text(error);
                                } else {
                                    ui.label(widgets::muted("This skill has no tooltip template."));
                                }
                            });
                        });
                    });
                if ready && self.error.is_none() && !self.missing.is_empty() {
                    let descriptions =
                        self.missing.iter().map(|input| format!("{input:?}")).collect::<Vec<_>>().join("\n");
                    ui.label(widgets::caption("Some game tooltip inputs are unavailable.")).on_hover_text(descriptions);
                }
                if ready && self.error.is_none() {
                    let id =
                        record.field("state_id").and_then(|field| field.value.to_string().parse().ok()).unwrap_or(0);
                    self.state_reference.show(ui, record, state(id), self.level, self.enhance);
                } else {
                    self.state_reference.show(ui, record, None, self.level, self.enhance);
                }
            },
        );
    }
}

fn preview_value<T: egui::emath::Numeric>(ui: &mut Ui, label: &str, value: &mut T, range: std::ops::RangeInclusive<T>) {
    ui.label(widgets::caption(label));
    ui.add(DragValue::new(value).range(range));
}
