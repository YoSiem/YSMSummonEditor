//! Guided effect editing and advanced access to one `SkillResource` row.

mod guide;
mod preview;
mod state_reference;

use eframe::egui::{self, Align, Layout, RichText, Ui};
use egui_extras::{Column, TableBuilder};
use ysm_core::commit::{FieldChange, SkillInsert, SkillUpdate};
use ysm_core::value::{FieldKind, FieldValue, SkillField, SkillRecord, is_business_field};

use super::{DialogContext, next_generation};
use crate::action::Action;
use crate::icons;
use crate::theme::{self, color, space};
use crate::widgets::{self, ColumnAlign, RowBand, Segment, header_cell, modal};
use crate::worker::{Command, Event};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Effect,
    Values,
    Setup,
    All,
    Review,
}

struct FieldRow {
    name: String,
    kind: FieldKind,
    db_value: FieldValue,
    /// The database value as text; a row is dirty when `text` differs from it.
    db_text: String,
    text: String,
    opened_text: String,
    read_only: bool,
    business: bool,
    error: Option<String>,
}

impl FieldRow {
    fn is_dirty(&self) -> bool {
        self.text != self.db_text
    }

    fn validate(&mut self) {
        self.error =
            if self.is_dirty() { FieldValue::parse(self.kind, &self.text).err().map(|e| e.to_string()) } else { None };
    }

    fn set(&mut self, text: String) {
        self.text = if FieldValue::parse(self.kind, &text).is_ok_and(|value| value == self.db_value) {
            self.db_text.clone()
        } else {
            text
        };
        self.validate();
    }

    fn current_value(&self) -> FieldValue {
        if self.is_dirty() {
            FieldValue::parse(self.kind, &self.text).unwrap_or_else(|_| self.db_value.clone())
        } else {
            self.db_value.clone()
        }
    }
}

pub struct SkillEditDialog {
    skill_id: i32,
    skill_name: String,
    rows: Vec<FieldRow>,
    tab: Tab,
    last_page: Option<Tab>,
    filter: String,
    only_changed: bool,
    new_id: Option<String>,
    checking_id: Option<(u64, i32)>,
    checked_id: Option<(i32, Result<bool, String>)>,
    effect_search: String,
    proposed_effect: Option<i32>,
    reset_parameters: bool,
    discard_prompt: bool,
    setup_section: Option<&'static str>,
    preview: preview::Preview,
}

impl SkillEditDialog {
    /// `pending` is the update already staged for this skill, if any; its
    /// values are shown as the current ones so reopening never loses edits.
    pub fn new(record: SkillRecord, pending: Option<&SkillUpdate>, skill_name: String) -> Self {
        let mut rows: Vec<FieldRow> = record
            .fields
            .into_iter()
            .map(|field| {
                let db_text = field.value.to_string();
                let staged =
                    pending.and_then(|update| update.changes.iter().find(|c| c.name.eq_ignore_ascii_case(&field.name)));
                let text = staged.map_or_else(|| db_text.clone(), |change| change.new.to_string());
                FieldRow {
                    read_only: field.is_read_only(),
                    business: is_business_field(&field.name),
                    opened_text: text.clone(),
                    text,
                    db_text,
                    name: field.name,
                    kind: field.kind,
                    db_value: field.value,
                    error: None,
                }
            })
            .collect();
        rows.iter_mut().for_each(FieldRow::validate);

        Self {
            skill_id: record.skill_id,
            skill_name,
            rows,
            tab: Tab::Values,
            last_page: None,
            filter: String::new(),
            only_changed: false,
            new_id: None,
            checking_id: None,
            checked_id: None,
            effect_search: String::new(),
            proposed_effect: None,
            reset_parameters: true,
            discard_prompt: false,
            setup_section: None,
            preview: preview::Preview::default(),
        }
    }

    pub fn new_skill(template: SkillRecord, skill_name: String) -> Self {
        let mut dialog = Self::new(template, None, skill_name);
        dialog.new_id = Some(String::new());
        dialog.tab = Tab::Effect;
        dialog
    }

    pub fn on_event(&mut self, event: &Event) {
        self.preview.on_event(event);
        if let Event::SkillIdChecked { generation, result } = event
            && let Some((request, skill_id)) = self.checking_id
            && request == *generation
        {
            self.checking_id = None;
            if self.id_to_insert() == Some(skill_id) {
                self.checked_id = Some((skill_id, result.as_ref().copied().map_err(|error| error.message.clone())));
            }
        }
    }

    fn changed_count(&self) -> usize {
        self.rows.iter().filter(|row| row.is_dirty()).count()
    }

    fn row_mut(&mut self, name: &str) -> Option<&mut FieldRow> {
        self.rows.iter_mut().find(|row| row.name.eq_ignore_ascii_case(name))
    }

    fn set_field(&mut self, name: &str, text: String) -> bool {
        let Some(row) = self.row_mut(name).filter(|row| !row.read_only) else {
            return false;
        };
        row.set(text);
        row.error.is_none()
    }

    fn effect_type(&self) -> Option<i32> {
        self.rows.iter().find(|row| row.name.eq_ignore_ascii_case("effect_type"))?.text.trim().parse().ok()
    }

    fn change_effect(&mut self, effect_type: i32, reset_parameters: bool) -> bool {
        if self.effect_type() == Some(effect_type) {
            return true;
        }
        if !self.set_field("effect_type", effect_type.to_string()) {
            return false;
        }
        if reset_parameters {
            for number in 1..=20 {
                self.set_field(&format!("var{number}"), "0".to_owned());
            }
        }
        true
    }

    fn current_record(&self) -> SkillRecord {
        SkillRecord {
            skill_id: self.skill_id,
            fields: self
                .rows
                .iter()
                .map(|row| SkillField { name: row.name.clone(), kind: row.kind, value: row.current_value() })
                .collect(),
        }
    }

    fn preview_record(&self) -> SkillRecord {
        let mut record = self.current_record();
        if self.new_id.is_some() {
            record.skill_id = self.id_to_insert().unwrap_or(0);
        }
        record
    }

    fn id_to_insert(&self) -> Option<i32> {
        self.new_id.as_ref()?.trim().parse().ok().filter(|id| *id > 0 && *id != self.skill_id)
    }

    fn has_errors(&self) -> bool {
        self.rows.iter().any(|row| row.error.is_some())
    }

    fn build_update(&self) -> SkillUpdate {
        let changes = self
            .rows
            .iter()
            .filter(|row| row.is_dirty() && !row.read_only)
            .filter_map(|row| {
                let new = FieldValue::parse(row.kind, &row.text).ok()?;
                (new != row.db_value).then(|| FieldChange {
                    name: row.name.clone(),
                    kind: row.kind,
                    old: row.db_value.clone(),
                    new,
                })
            })
            .collect();
        SkillUpdate { skill_id: self.skill_id, changes }
    }

    /// Indices of the rows shown on the current tab, in display order.
    fn visible_rows(&self) -> Vec<usize> {
        let filter = self.filter.trim().to_lowercase();
        self.rows
            .iter()
            .enumerate()
            .filter_map(|(index, row)| {
                ((filter.is_empty() || row.name.to_lowercase().contains(&filter))
                    && (!self.only_changed || row.is_dirty()))
                .then_some(index)
            })
            .collect()
    }

    pub fn show(&mut self, ctx: &egui::Context, id: egui::Id, env: &mut DialogContext<'_>) -> bool {
        let creating = self.new_id.is_some();
        let page = self.tab;
        let entering = self.last_page.replace(page) != Some(page);
        let skill_name = widgets::game_tooltip::plain_skill_name(&self.skill_name).into_owned();
        let title = if creating {
            "Create skill".to_owned()
        } else if page == Tab::Effect {
            format!("Change effect · {skill_name}")
        } else {
            format!("Edit skill · {skill_name}")
        };
        let mut apply = false;
        let mut cancelled = false;
        let mut discard = false;
        let mut clone_skill = false;
        let height = (ctx.content_rect().height() - if creating { 238.0 } else { 180.0 }).clamp(350.0, 578.0);
        if page != Tab::Effect {
            self.preview.request(&self.preview_record(), env.actions);
        }

        let outcome = modal::show(ctx, id, icons::EDIT, color::ACCENT_BRIGHT, &title, 1136.0, |ui| {
            if creating {
                self.creation_progress(ui, page, &skill_name);
            }
            if !matches!(page, Tab::Effect | Tab::Review) {
                self.editor_tabs(ui);
            }
            widgets::divider(ui);
            if page == Tab::Effect {
                self.effect_picker(ui, height, entering);
            } else {
                self.edit_with_preview(ui, env, height, entering);
            }
            modal::footer(ui, |ui| {
                if self.discard_prompt {
                    discard = widgets::danger_button(ui, icons::DISCARD, "Discard draft").clicked();
                    if widgets::button(ui, "", "Keep editing").clicked() {
                        self.discard_prompt = false;
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.label(widgets::muted("Close this editor and discard the changes made here?"));
                    });
                    return;
                }

                let back = match page {
                    Tab::Effect if !creating => Some((Tab::Values, "Back to parameters")),
                    Tab::Review => Some((Tab::Values, "Back to setup")),
                    Tab::Values | Tab::Setup | Tab::All if creating => Some((Tab::Effect, "Back to effects")),
                    _ => None,
                };
                cancelled = widgets::button(ui, icons::CLOSE, "Cancel").clicked();
                if page == Tab::Effect {
                    let effect = self.proposed_effect.or_else(|| self.effect_type());
                    let label = if creating { "Continue to setup" } else { "Use this effect" };
                    if widgets::primary_button_enabled(
                        ui,
                        effect.is_some() && (creating || effect != self.effect_type()),
                        icons::ARROW_RIGHT,
                        label,
                    )
                    .clicked()
                        && let Some(effect) = effect
                        && self.change_effect(effect, self.reset_parameters)
                    {
                        self.open_parameters();
                    }
                } else if creating && page != Tab::Review {
                    if widgets::primary_button_enabled(ui, !self.has_errors(), icons::ARROW_RIGHT, "Review new skill")
                        .clicked()
                    {
                        self.tab = Tab::Review;
                    }
                } else {
                    let (label, valid) = if creating {
                        ("Queue new skill", self.review_problem(env).is_none())
                    } else {
                        ("Queue changes", !self.has_errors() && self.has_draft_changes())
                    };
                    let button = widgets::primary_button_enabled(ui, valid, icons::CHECK, label)
                        .on_disabled_hover_text("Check the fields before queueing this draft.");
                    apply = button.clicked();
                }
                if let Some((target, label)) = back
                    && widgets::button(ui, "", label).clicked()
                {
                    self.tab = target;
                    self.proposed_effect = None;
                    self.checking_id = None;
                    self.checked_id = None;
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if !creating && page != Tab::Effect {
                        if widgets::button_enabled(ui, !self.has_errors(), icons::DUPLICATE, "Create a copy").clicked()
                        {
                            clone_skill = true;
                        }
                        if self.has_errors() {
                            ui.label(RichText::new("Check the highlighted fields").color(color::DANGER));
                        } else if self.has_draft_changes() {
                            ui.label(widgets::caption("Queued changes are written when you use Save."));
                        }
                    } else if creating && self.has_errors() && page != Tab::Review {
                        ui.label(RichText::new("Check the highlighted fields").color(color::DANGER));
                    }
                });
            });
        });

        if clone_skill {
            env.actions.push(Action::OpenNewSkillDraft(self.current_record(), self.skill_name.clone()));
        }
        let escaped = outcome.dismissed && ctx.input(|input| input.key_pressed(egui::Key::Escape));
        if discard {
            return false;
        }
        if escaped && self.discard_prompt {
            self.discard_prompt = false;
            return true;
        }
        if escaped && page == Tab::Effect && !creating {
            self.open_parameters();
            return true;
        }
        if cancelled || escaped {
            self.checking_id = None;
            self.checked_id = None;
            if self.has_draft_changes() {
                self.discard_prompt = true;
                return true;
            }
            return false;
        }
        let new_id = self.id_to_insert();
        if self.tab == Tab::Review
            && !self.discard_prompt
            && let Some((skill_id, Ok(false))) =
                self.checked_id.take_if(|(id, result)| Some(*id) == new_id && matches!(result, Ok(false)))
            && !self.has_errors()
            && env.session.skill_display(skill_id).is_none()
        {
            env.actions.push(Action::StageSkillInsert(SkillInsert { skill_id, record: self.current_record() }));
            return false;
        }
        if apply {
            if let Some(skill_id) = self.id_to_insert() {
                let generation = next_generation();
                self.checking_id = Some((generation, skill_id));
                self.checked_id = None;
                env.actions.push(Action::Command(Command::CheckSkillId { generation, skill_id }));
            } else {
                env.actions.push(Action::StageSkillUpdate(self.build_update()));
                return false;
            }
        }
        true
    }

    fn has_draft_changes(&self) -> bool {
        self.new_id.as_ref().is_some_and(|id| !id.trim().is_empty())
            || self.rows.iter().any(|row| row.text != row.opened_text)
    }

    fn open_parameters(&mut self) {
        self.tab = Tab::Values;
        self.proposed_effect = None;
    }

    fn creation_progress(&self, ui: &mut Ui, page: Tab, name: &str) {
        let current = match page {
            Tab::Effect => 0,
            Tab::Review => 2,
            _ => 1,
        };
        ui.horizontal(|ui| {
            for (index, label) in ["1  Choose effect", "2  Configure", "3  Review"].into_iter().enumerate() {
                if index == current {
                    ui.label(RichText::new(label).strong().color(color::ACCENT_BRIGHT));
                } else {
                    ui.label(widgets::muted(label));
                }
                if index < 2 {
                    ui.label(widgets::caption("→"));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(egui::Label::new(widgets::caption(format!("Template · {name} #{}", self.skill_id))).truncate());
            });
        });
        ui.add_space(space::XS);
    }

    fn editor_tabs(&mut self, ui: &mut Ui) {
        let tabs = [Tab::Values, Tab::Setup, Tab::All];
        let segments = [
            Segment { icon: "", label: "Effect parameters", tooltip: "Edit the current effect" },
            Segment { icon: "", label: "Skill settings", tooltip: "Edit timing, targeting, costs and applied states" },
            Segment { icon: "", label: "Advanced", tooltip: "View the raw database columns" },
        ];
        let selected = tabs.iter().position(|tab| *tab == self.tab).unwrap_or(0);
        if let Some(index) = widgets::segmented(ui, &segments, selected, 136.0) {
            self.tab = tabs[index];
        }
    }

    fn edit_with_preview(&mut self, ui: &mut Ui, env: &mut DialogContext<'_>, height: f32, entering: bool) {
        let width = ui.available_width();
        let preview_width = (width * 0.37).clamp(320.0, 402.0);
        let editor_width = width - preview_width - space::XL;
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout([editor_width, height].into(), Layout::top_down(Align::Min), |ui| {
                ui.set_width(editor_width);
                if self.tab == Tab::Review {
                    self.review_draft(ui, env, height, entering);
                } else {
                    self.editor_body(ui, height);
                }
            });
            ui.add_space(space::SM);
            let record = self.preview_record();
            let icon = record.field("icon_file_name").map(|field| field.value.to_string());
            let texture = env.textures.icon(icon.as_deref());
            let template_edited =
                self.rows.iter().any(|row| row.name.eq_ignore_ascii_case("tooltip_id") && row.is_dirty());
            let fallback = (!template_edited)
                .then(|| env.session.skill_display(self.skill_id))
                .flatten()
                .and_then(|display| display.tooltip_markup.as_deref());
            ui.allocate_ui_with_layout([preview_width, height].into(), Layout::top_down(Align::Min), |ui| {
                ui.set_width(preview_width);
                self.preview.show(ui, &record, &self.skill_name, texture, env.textures, height, fallback);
            });
        });
    }

    fn review_problem(&self, env: &DialogContext<'_>) -> Option<&str> {
        if self.has_errors() {
            return Some("Fix the highlighted values in setup.");
        }
        let Some(id) = self.id_to_insert() else {
            return Some("Enter a positive ID different from the template ID.");
        };
        if env.session.skill_display(id).is_some()
            || self.checked_id.as_ref().is_some_and(|(checked, result)| *checked == id && matches!(result, Ok(true)))
        {
            return Some("This skill ID is already in use. Choose another ID.");
        }
        self.checking_id.is_some().then_some("Checking whether this ID is available…")
    }

    fn review_draft(&mut self, ui: &mut Ui, env: &DialogContext<'_>, height: f32, entering: bool) {
        ui.set_height(height);
        widgets::section_title(ui, "New skill details");
        let label = ui.label("New skill ID");
        if let Some(id) = &mut self.new_id {
            let input =
                ui.add(widgets::sized_text_field(id, 190.0).hint_text("Enter a free skill ID")).labelled_by(label.id);
            if entering {
                input.request_focus();
            }
            if input.changed() {
                self.checked_id = None;
            }
        }
        if let Some(problem) = self.review_problem(env) {
            ui.label(widgets::caption(problem));
        } else if let Some((_, Err(error))) = &self.checked_id {
            ui.label(RichText::new("The ID check failed. Try queueing again.").color(color::WARNING))
                .on_hover_text(error);
        }
        ui.add_space(space::LG);
        widgets::section_title(ui, "Effect");
        ui.label(self.current_effect_label());
        let changed = self.changed_count();
        if changed > 0 {
            ui.label(widgets::caption(format!("{changed} fields changed from the template")));
        }
        ui.add_space(space::LG);
        ui.label(widgets::muted(
            "Queue the skill, then use Save in the main window. You can add it to a skill tree while it is queued.",
        ));
    }

    fn editor_body(&mut self, ui: &mut Ui, height: f32) {
        ui.set_height(height);
        match self.tab {
            Tab::Effect | Tab::Review => {}
            Tab::Values => self.effect_values(ui, height),
            Tab::Setup => self.skill_setup(ui, height),
            Tab::All => {
                ui.horizontal(|ui| {
                    ui.add(widgets::sized_text_field(&mut self.filter, 200.0).hint_text("Filter columns"));
                    ui.checkbox(&mut self.only_changed, "Changed only");
                });
                let visible = self.visible_rows();
                if visible.is_empty() {
                    widgets::empty_state(
                        ui,
                        icons::SEARCH,
                        "No columns match",
                        "Clear the filter to see every column.",
                    );
                } else {
                    self.grid(ui, &visible, height - theme::CONTROL_HEIGHT - theme::HEADER_HEIGHT - space::LG);
                }
            }
        }
    }

    fn grid(&mut self, ui: &mut Ui, visible: &[usize], height: f32) {
        let rows = &mut self.rows;
        ui.spacing_mut().item_spacing = egui::Vec2::new(space::MD, space::XS);
        TableBuilder::new(ui)
            .id_salt("skill-fields")
            .striped(true)
            .cell_layout(Layout::left_to_right(Align::Center))
            .auto_shrink(false)
            .min_scrolled_height(height)
            .max_scroll_height(height)
            .column(Column::initial(162.0).at_least(116.0).clip(true))
            .column(Column::exact(52.0))
            .column(Column::remainder().at_least(100.0))
            .column(Column::exact(108.0).clip(true))
            .column(Column::exact(theme::CONTROL_HEIGHT))
            .header(theme::HEADER_HEIGHT, |mut header| {
                for (index, title) in ["Column", "Type", "Value", "In database", ""].into_iter().enumerate() {
                    header.col(|ui| {
                        if index == 0 {
                            ui.add_space(space::SM);
                        }
                        header_cell(ui, title, "", ColumnAlign::Left);
                    });
                }
            })
            .body(|mut body| {
                let band = RowBand { x: body.max_rect().x_range(), clip: body.ui_mut().clip_rect() };
                body.rows(theme::ROW_HEIGHT, visible.len(), |mut table_row| {
                    let row = &mut rows[visible[table_row.index()]];
                    let dirty = row.is_dirty();

                    table_row.col(|ui| {
                        if dirty {
                            band.paint(ui, color::ROW_DIRTY);
                        }
                        ui.add_space(space::SM);
                        let name = RichText::new(&row.name);
                        let name = if row.business { name.font(theme::bold(theme::BODY_SIZE)) } else { name };
                        ui.add(egui::Label::new(name).truncate());
                    });
                    table_row.col(|ui| {
                        ui.label(widgets::caption(row.kind.label()));
                    });
                    table_row.col(|ui| {
                        value_editor(ui, row, None);
                    });
                    table_row.col(|ui| {
                        let original = if row.db_value.is_null() { "NULL".to_owned() } else { row.db_text.clone() };
                        ui.add(egui::Label::new(widgets::muted(original)).truncate()).on_hover_text(&row.db_text);
                    });
                    table_row.col(|ui| {
                        if dirty && widgets::icon_button(ui, icons::DISCARD, "Restore the database value").clicked() {
                            row.text = row.db_text.clone();
                            row.error = None;
                        }
                    });
                });
            });
    }
}

fn value_editor(ui: &mut Ui, row: &mut FieldRow, label: Option<egui::Id>) {
    if row.read_only {
        ui.label(widgets::muted(row.text.as_str())).on_hover_text("This column cannot be edited.");
        return;
    }

    if row.kind == FieldKind::Bool {
        let mut on = matches!(row.text.trim().to_ascii_lowercase().as_str(), "1" | "true");
        if widgets::toggle(ui, &mut on, &row.name).changed() {
            row.text = if on { "1" } else { "0" }.to_owned();
            row.validate();
        }
        return;
    }

    let mut field = widgets::text_field(&mut row.text).desired_width(f32::INFINITY);
    if row.error.is_some() {
        field = field.text_color(color::DANGER);
    }
    let mut response = ui.add(field);
    if let Some(label) = label {
        response = response.labelled_by(label);
    }
    if response.changed() {
        row.validate();
    }
    if let Some(error) = &row.error {
        response.on_hover_text(RichText::new(error).color(color::DANGER));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::textures::TextureStore;
    use egui::accesskit::Role;
    use egui_kittest::{
        Harness,
        kittest::{By, Queryable},
    };
    use ysm_core::effects::EffectCatalog;
    use ysm_core::session::EditSession;
    use ysm_data::{InMemoryRepository, SummonRepository};

    fn legacy_skill() -> SkillRecord {
        let field = |name: &str, kind, value| SkillField { name: name.into(), kind, value };
        SkillRecord {
            skill_id: 9998,
            fields: vec![
                field("id", FieldKind::I32, FieldValue::I32(9998)),
                field("effect_type", FieldKind::I16, FieldValue::I16(101)),
                field("var1", FieldKind::F64, FieldValue::F64(12.5)),
                field("var2", FieldKind::F64, FieldValue::Null),
                field("var20", FieldKind::F64, FieldValue::F64(77.0)),
                field("state_id", FieldKind::I32, FieldValue::I32(3100)),
            ],
        }
    }

    #[test]
    fn changing_effect_can_reset_all_parameter_slots_without_changing_the_linked_state() {
        let mut wizard = SkillEditDialog::new(legacy_skill(), None, "Training Strike".into());
        assert!(wizard.change_effect(601, true));
        assert_eq!(
            wizard.build_update().changes.iter().map(|field| field.name.as_str()).collect::<Vec<_>>(),
            ["effect_type", "var1", "var2", "var20"]
        );
        assert_eq!(wizard.current_record().field("state_id").unwrap().value, FieldValue::I32(3100));
        assert_eq!(wizard.current_record().field("var20").unwrap().value, FieldValue::F64(0.0));
    }

    #[test]
    fn keeping_parameters_preserves_existing_values_and_nulls_until_edited() {
        let mut wizard = SkillEditDialog::new(legacy_skill(), None, "Training Strike".into());
        assert!(wizard.change_effect(601, false));
        assert_eq!(wizard.build_update().changes.len(), 1);
        assert_eq!(wizard.current_record().field("var2").unwrap().value, FieldValue::Null);
        assert!(wizard.set_field("var1", "0.25".into()));
        assert_eq!(wizard.current_record().field("var1").unwrap().value, FieldValue::F64(0.25));
    }

    fn full_skill() -> SkillRecord {
        let mut record = legacy_skill();
        for number in 1..=20 {
            let name = format!("var{number}");
            if record.field(&name).is_none() {
                record.fields.push(SkillField { name, kind: FieldKind::F64, value: FieldValue::F64(0.0) });
            }
        }
        record
    }

    struct WizardUi {
        dialog: SkillEditDialog,
        actions: Vec<Action>,
        id: u64,
        open: bool,
    }

    fn full_monitor_wizard() -> Harness<'static, WizardUi> {
        let session = EditSession::new();
        let mut textures = None;
        let mut repo = InMemoryRepository::new();
        let hover_tooltips = Default::default();
        Harness::builder().with_size([1920.0, 1080.0]).build_ui_state(
            move |ui, app: &mut WizardUi| {
                let Some(textures) = textures.as_mut() else {
                    theme::apply(ui.ctx());
                    textures = Some(TextureStore::new(ui.ctx()));
                    return;
                };
                if app.open {
                    let mut env = DialogContext {
                        session: &session,
                        textures,
                        actions: &mut app.actions,
                        hover_tooltips: &hover_tooltips,
                    };
                    app.open = app.dialog.show(ui.ctx(), egui::Id::new(("full-monitor-wizard", app.id)), &mut env);
                    if let Some(Action::Command(Command::CheckSkillId { generation, skill_id })) = app.actions.last()
                        && app.dialog.checking_id.is_some()
                    {
                        let exists = repo.skill_display(&[*skill_id]).unwrap().contains_key(skill_id);
                        app.dialog.on_event(&Event::SkillIdChecked { generation: *generation, result: Ok(exists) });
                        ui.ctx().request_repaint();
                    }
                }
            },
            WizardUi {
                dialog: SkillEditDialog::new(full_skill(), None, "Training Strike".into()),
                actions: Vec::new(),
                id: 0,
                open: true,
            },
        )
    }

    fn click(harness: &mut Harness<'_, WizardUi>, label: &str) {
        let queue = widgets::icon_text(icons::CHECK, "Queue changes");
        let query = if label == "Queue changes" { By::new().label(&queue) } else { By::new().label_contains(label) };
        let button = harness.get(query.role(Role::Button));
        let rect = button.rect();
        assert!(
            rect.left() >= 0.0 && rect.right() <= 1920.0 && rect.top() >= 0.0 && rect.bottom() <= 1080.0,
            "{label} is off the screen: {rect:?}"
        );
        button.click();
        harness.run();
    }

    #[test]
    fn typing_into_the_guided_value_updates_the_staged_skill() {
        let mut harness = full_monitor_wizard();
        harness.run_steps(4);
        let query = By::new().label("Flat Damage - Base").role(Role::TextInput);
        harness.get(query.clone()).focus();
        harness.run();
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        harness.run();
        harness.get(query).type_text("72.5");
        harness.run();
        assert_eq!(harness.state().dialog.current_record().field("var1").unwrap().value, FieldValue::F64(72.5));
        click(&mut harness, "Queue changes");
        let Some(Action::StageSkillUpdate(update)) = harness.state().actions.last() else {
            panic!("apply did not stage the edit")
        };
        assert_eq!(update.changes.len(), 1);
        assert_eq!(update.changes[0].name, "var1");
        assert_eq!(update.changes[0].new, FieldValue::F64(72.5));
    }

    #[test]
    fn leaving_effect_picker_preserves_edits_and_cancel_offers_to_keep_them() {
        let mut harness = full_monitor_wizard();
        harness.state_mut().dialog.set_field("var1", "72.5".into());
        harness.state_mut().dialog.effect_search = "601".into();
        harness.run_steps(4);
        click(&mut harness, "Change effect");
        let label = &EffectCatalog::get().skill(601, 0).unwrap().label;
        harness.get_by_label(&format!("601 · {label}")).click();
        harness.run();
        click(&mut harness, "Back to parameters");
        assert_eq!(harness.state().dialog.effect_type(), Some(101));
        click(&mut harness, "Cancel");
        click(&mut harness, "Keep editing");
        assert_eq!(harness.state().dialog.current_record().field("var1").unwrap().value, FieldValue::F64(72.5));
        assert!(harness.state().open);
    }

    #[test]
    fn creation_asks_for_the_id_at_review_and_back_keeps_the_draft() {
        let mut harness = full_monitor_wizard();
        harness.state_mut().dialog = SkillEditDialog::new_skill(full_skill(), "Training Strike".into());
        harness.run_steps(4);
        assert!(harness.query(By::new().label("New skill ID").role(Role::TextInput)).is_none());
        click(&mut harness, "Continue to setup");
        assert!(harness.query(By::new().label("Flat Damage - Base").role(Role::TextInput)).is_some());
        click(&mut harness, "Review new skill");
        let query = By::new().label("New skill ID").role(Role::TextInput);
        harness.get(query.clone()).focus();
        harness.run();
        harness.get(query.clone()).type_text("877000");
        harness.run();
        click(&mut harness, "Back to setup");
        click(&mut harness, "Review new skill");
        assert_eq!(harness.state().dialog.id_to_insert(), Some(877000));
        click(&mut harness, "Queue new skill");
        assert!(matches!(harness.state().actions.last(), Some(Action::StageSkillInsert(_))));
    }

    #[test]
    fn every_catalog_effect_can_be_selected_and_staged_in_the_full_monitor_wizard() {
        let mut harness = full_monitor_wizard();
        for (index, effect) in EffectCatalog::get().skills().enumerate() {
            let mut dialog = SkillEditDialog::new_skill(full_skill(), "Training Strike".into());
            dialog.new_id = Some("877000".into());
            dialog.effect_search = effect.id.to_string();
            let app = harness.state_mut();
            app.dialog = dialog;
            app.actions.clear();
            app.id = index as u64 + 1;
            app.open = true;
            harness.run_steps(2);

            let option = format!("{} · {}", effect.id, effect.label);
            harness.get_by_label(&option).click();
            harness.run();
            click(&mut harness, "Continue to setup");
            assert_eq!(harness.state().dialog.effect_type(), Some(effect.id));
            assert_eq!(harness.state().dialog.tab, Tab::Values);
            if let Some(variable) = effect.vars.as_ref().and_then(|vars| vars.first()) {
                assert!(
                    harness.query_all(By::new().label(&variable.label)).next().is_some(),
                    "{} → {}",
                    effect.id,
                    variable.label
                );
            }
            let edited: Vec<_> = effect
                .vars
                .iter()
                .flatten()
                .map(|variable| {
                    let value = if variable.boolean {
                        1.0
                    } else if variable.buff_reference {
                        6006.0
                    } else if let Some(scale) = variable.time_storage_per_second {
                        scale * 1.25
                    } else if let Some(bit) = variable.mask.first() {
                        bit.value as f64
                    } else if let Some(option) = variable.options.last() {
                        option.value as f64
                    } else {
                        1.25
                    };
                    assert!(
                        harness.state_mut().dialog.set_field(&variable.column, value.to_string()),
                        "{} → {}",
                        effect.id,
                        variable.column
                    );
                    (&variable.column, value)
                })
                .collect();
            harness.run();
            click(&mut harness, "Review new skill");
            click(&mut harness, "Queue new skill");
            let Some(Action::StageSkillInsert(insert)) = harness.state().actions.last() else {
                panic!("effect {} did not stage a new skill", effect.id)
            };
            insert.validate().unwrap();
            assert_eq!(insert.record.field("effect_type").unwrap().value, FieldValue::I16(effect.id as i16));
            assert_eq!(insert.skill_id, 877000);
            for (column, value) in edited {
                assert_eq!(
                    insert.record.field(column).unwrap().value,
                    FieldValue::F64(value),
                    "{} → {column}",
                    effect.id
                );
            }
        }
    }

    #[test]
    fn existing_skills_can_switch_to_every_catalog_effect_in_the_full_monitor_wizard() {
        let mut harness = full_monitor_wizard();
        for (index, effect) in EffectCatalog::get().skills().enumerate() {
            let mut skill = full_skill();
            let old = if effect.id == 101 { 601 } else { 101 };
            skill.fields.iter_mut().find(|field| field.name == "effect_type").unwrap().value = FieldValue::I16(old);
            let mut dialog = SkillEditDialog::new(skill, None, "Training Strike".into());
            dialog.effect_search = effect.id.to_string();
            let app = harness.state_mut();
            app.dialog = dialog;
            app.actions.clear();
            app.id = index as u64 + 1;
            app.open = true;
            harness.run_steps(2);

            click(&mut harness, "Change effect");
            harness.get_by_label(&format!("{} · {}", effect.id, effect.label)).click();
            harness.run();
            click(&mut harness, "Use this effect");
            click(&mut harness, "Queue changes");
            let Some(Action::StageSkillUpdate(update)) = harness.state().actions.last() else {
                panic!("effect {} did not stage an update", effect.id)
            };
            assert_eq!(update.skill_id, 9998);
            assert_eq!(
                update.changes.iter().map(|change| change.name.as_str()).collect::<Vec<_>>(),
                ["effect_type", "var1", "var2", "var20"]
            );
            assert_eq!(update.changes[0].old, FieldValue::I16(old));
            assert_eq!(update.changes[0].new, FieldValue::I16(effect.id as i16));
        }
    }
}
