use eframe::egui::{self, RichText, Ui};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use ysm_core::effects::{EffectCatalog, EffectDefinition, EffectVariable};
use ysm_core::skill_tooltip::SkillTooltipState;
use ysm_core::value::{FieldValue, SkillRecord};

use crate::theme::{self, color, space};
use crate::widgets::{self, game_tooltip};

#[derive(Default)]
pub(super) struct StateReference {
    query: String,
    selected_effect: Option<i32>,
}

impl StateReference {
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        skill: &SkillRecord,
        state: Option<SkillTooltipState<'_>>,
        level: i32,
        enhance: i32,
    ) {
        let catalog = EffectCatalog::get();
        let state_id = integer_column(skill, "state_id").unwrap_or_default();
        if state_id > 0 {
            let title = state.map_or_else(
                || format!("Applied state · #{state_id}"),
                |state| format!("{} · #{state_id}", game_tooltip::plain_skill_name(state.name)),
            );
            egui::CollapsingHeader::new(title).id_salt(("applied-state", state_id)).show(ui, |ui| {
                let state_level = configured_state_level(skill, level, enhance);
                ui.label(widgets::caption(format!("Configured state level {state_level}")))
                    .on_hover_text("Calculated from the skill row before separate card and character modifiers.");
                let Some(state) = state else {
                    ui.label(widgets::caption("State details are unavailable for this preview."));
                    return;
                };
                let Some(effect) = integer_column(state.fields, "effect_type").and_then(|id| catalog.buff(id)) else {
                    ui.label(widgets::caption("This state has no documented effect type."));
                    raw_values(ui, state.fields);
                    return;
                };
                effect_details(ui, effect, Some(state.fields));
            });
        }

        egui::CollapsingHeader::new("State effect reference").id_salt("state-effect-reference").show(ui, |ui| {
            let selected = self.selected_effect.and_then(|id| catalog.buff(id));
            let summary = selected.map_or_else(|| "Browse state effects".to_owned(), effect_title);
            egui::ComboBox::from_id_salt("state-effects").width(ui.available_width()).selected_text(summary).show_ui(
                ui,
                |ui| {
                    ui.add(widgets::sized_text_field(&mut self.query, 230.0).hint_text("Find effect, stat or ID"));
                    let query = self.query.trim().to_lowercase();
                    let matches: Vec<_> = catalog.buffs().filter(|effect| matches_effect(effect, &query)).collect();
                    if matches.is_empty() {
                        ui.label(widgets::caption("No matching state effect"));
                    }
                    egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                        for effect in matches {
                            if ui
                                .selectable_label(self.selected_effect == Some(effect.id), effect_title(effect))
                                .clicked()
                            {
                                self.selected_effect = Some(effect.id);
                                ui.close();
                            }
                        }
                    });
                },
            );
            if let Some(effect) = self.selected_effect.and_then(|id| catalog.buff(id)) {
                effect_details(ui, effect, None);
            }
        });
    }
}

fn effect_title(effect: &EffectDefinition) -> String {
    format!("{} · {}", effect.id, effect.label)
}

fn effect_details(ui: &mut Ui, effect: &EffectDefinition, fields: Option<&SkillRecord>) {
    if fields.is_some() {
        ui.label(RichText::new(effect_title(effect)).font(theme::bold(theme::BODY_SIZE)));
    }
    ui.label(widgets::caption(&effect.description));
    let Some(vars) = &effect.vars else {
        ui.label(widgets::caption("Parameter meanings are unknown for this effect."));
        if let Some(fields) = fields {
            raw_values(ui, fields);
        }
        return;
    };
    if vars.is_empty() {
        ui.label(widgets::caption("This effect has no documented parameters."));
        return;
    }

    ui.add_space(space::XS);
    for var in vars {
        ui.push_id(&var.column, |ui| {
            ui.label(RichText::new(&var.label).font(theme::bold(theme::BODY_SIZE))).on_hover_text(&var.column);
            let detail = match fields {
                Some(fields) => fields
                    .field(&var.column)
                    .map_or_else(|| "Column unavailable".to_owned(), |field| parameter_value(var, &field.value)),
                None if var.boolean => "On / Off".to_owned(),
                None if var.buff_reference => "State ID".to_owned(),
                None if var.time_storage_per_second.is_some() => "Seconds".to_owned(),
                None if !var.mask.is_empty() => {
                    var.mask.iter().map(|flag| flag.label.as_str()).collect::<Vec<_>>().join(", ")
                }
                None if !var.options.is_empty() => {
                    var.options.iter().map(|opt| opt.label.as_str()).collect::<Vec<_>>().join(", ")
                }
                None => var.column.clone(),
            };
            ui.label(RichText::new(detail).font(theme::caption()).color(color::TEXT_MUTED));
        });
    }
}

fn raw_values(ui: &mut Ui, fields: &SkillRecord) {
    egui::CollapsingHeader::new("Raw state values").id_salt("raw-state-values").show(ui, |ui| {
        for index in 0..20 {
            let Some(field) = fields.field(&format!("value_{index}")) else {
                continue;
            };
            let value = if field.value.is_null() { "Unset".to_owned() } else { field.value.to_string() };
            ui.label(widgets::caption(format!("{} · {value}", field.name)));
        }
    });
}

fn matches_effect(effect: &EffectDefinition, query: &str) -> bool {
    let matches = |label: &str| label.to_lowercase().contains(query);
    if let Ok(id) = query.parse::<i32>() {
        return effect.id == id;
    }
    matches(&effect.label)
        || effect.enum_name.as_deref().is_some_and(matches)
        || effect.vars.iter().flatten().any(|var| {
            matches(&var.label)
                || var.mask.iter().any(|flag| matches(&flag.label))
                || var.options.iter().any(|option| matches(&option.label))
        })
}

fn decimal(value: &FieldValue) -> Option<Decimal> {
    let raw = value.to_string();
    raw.parse().ok().or_else(|| Decimal::from_scientific(&raw).ok())
}

fn integer_column(record: &SkillRecord, field: &str) -> Option<i32> {
    decimal(&record.field(field)?.value)?.to_i32()
}

fn configured_state_level(record: &SkillRecord, level: i32, enhance: i32) -> i32 {
    let coefficient =
        |field: &str| record.field(field).and_then(|field| decimal(&field.value)?.to_f32()).unwrap_or(0.0);
    integer_column(record, "state_level_base")
        .or_else(|| integer_column(record, "state_level"))
        .unwrap_or_default()
        .saturating_add((coefficient("state_level_per_skl") * level as f32) as i32)
        .saturating_add((coefficient("state_level_per_enhance") * enhance as f32) as i32)
}

fn parameter_value(var: &EffectVariable, field: &FieldValue) -> String {
    if field.is_null() {
        return "Unset".to_owned();
    }
    let Some(value) = decimal(field) else {
        return field.to_string();
    };
    if var.boolean {
        return if value.is_zero() { "Off" } else { "On" }.to_owned();
    }
    if let Some(per_second) = var.time_storage_per_second
        && let Some(seconds) = value.to_f64().map(|raw| raw / per_second)
    {
        return format!("{seconds} s");
    }
    if value.fract().is_zero()
        && let Some(integer) = value.to_i64()
    {
        if var.buff_reference {
            return if integer == 0 { "None".to_owned() } else { format!("State #{integer}") };
        }
        if let Some(option) = var.options.iter().find(|option| option.value == integer) {
            return option.label.clone();
        }
        if !var.mask.is_empty() {
            let mut flags = Vec::new();
            let mut unknown = integer as u64;
            for bit in &var.mask {
                if integer & bit.value != 0 {
                    flags.push(bit.label.clone());
                    unknown &= !(bit.value as u64);
                }
            }
            if unknown != 0 {
                flags.push(format!("unknown flags {unknown:#X}"));
            }
            return if flags.is_empty() { "None".to_owned() } else { flags.join(", ") };
        }
    }
    value.normalize().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::Role;
    use egui_kittest::{Harness, kittest::Queryable};
    use ysm_core::value::{FieldKind, SkillField};

    #[test]
    fn state_level_truncates_each_scaled_coefficient_as_the_server_does() {
        let fields = SkillRecord {
            skill_id: 1,
            fields: [
                ("state_level_base", FieldValue::I32(2)),
                ("state_level_per_skl", FieldValue::F32(0.5)),
                ("state_level_per_enhance", FieldValue::F32(0.4)),
            ]
            .into_iter()
            .map(|(name, value)| SkillField { name: name.to_owned(), kind: FieldKind::F32, value })
            .collect(),
        };
        assert_eq!(configured_state_level(&fields, 3, 2), 3);
    }

    #[test]
    fn readout_decodes_known_flags_and_exposes_unknown_bits() {
        let catalog = EffectCatalog::get();
        let field = catalog.buff(1).unwrap().vars.as_ref().unwrap().iter().find(|var| !var.mask.is_empty()).unwrap();
        assert_eq!(parameter_value(field, &FieldValue::F64(536_870_913.0)), "Strength, unknown flags 0x20000000");
    }

    #[test]
    fn search_finds_effects_by_exact_id_and_picker_labels() {
        let catalog = EffectCatalog::get();
        assert!(matches_effect(catalog.buff(36).unwrap(), "36"));
        assert!(!matches_effect(catalog.buff(36).unwrap(), "6"));
        assert!(matches_effect(catalog.buff(1).unwrap(), "strength"));
    }

    #[test]
    fn linked_state_and_unused_effect_can_be_inspected_on_full_hd() {
        fn record(id: i32, fields: &[(&str, i32)]) -> SkillRecord {
            SkillRecord {
                skill_id: id,
                fields: fields
                    .iter()
                    .map(|&(name, value)| SkillField {
                        name: name.into(),
                        kind: FieldKind::I32,
                        value: FieldValue::I32(value),
                    })
                    .collect(),
            }
        }

        let skill = record(1, &[("state_id", 42), ("state_level_base", 2)]);
        let state = record(42, &[("effect_type", 1), ("value_0", 1)]);
        let mut harness = Harness::builder().with_size([1920.0, 1080.0]).build_ui_state(
            move |ui, reference: &mut StateReference| {
                theme::apply(ui.ctx());
                ui.set_max_width(460.0);
                reference.show(ui, &skill, Some(SkillTooltipState { name: "Test self buff", fields: &state }), 1, 0);
            },
            StateReference::default(),
        );
        harness.run();
        harness.get_by_label_contains("Test self buff").click();
        harness.run();
        harness.get_by_label("Configured state level 2");
        harness.get_by_label("Strength");

        harness.get_by_label("State effect reference").click();
        harness.run();
        harness.get_by_value("Browse state effects").click();
        harness.run();
        harness.get_by_role(Role::TextInput).focus();
        harness.run();
        harness.get_by_role(Role::TextInput).type_text("81");
        harness.run();
        harness.get_by_label_contains("81 · Neutralize").click();
        harness.run();
        harness.get_by_label("This effect has no documented parameters.");
    }
}
