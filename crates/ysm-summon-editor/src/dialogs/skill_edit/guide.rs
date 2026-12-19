use eframe::egui::{self, Align, Frame, Layout, RichText, ScrollArea, Ui};
use ysm_core::effects::{EffectBit, EffectCatalog, EffectDefinition, EffectOption};
use ysm_core::value::FieldValue;

use super::{FieldRow, SkillEditDialog, Tab, value_editor};
use crate::icons;
use crate::theme::{self, color, space};
use crate::widgets::{self, game_tooltip};

impl SkillEditDialog {
    pub(super) fn current_effect_label(&self) -> String {
        self.effect_type().map_or_else(
            || "Effect type unavailable".to_owned(),
            |id| {
                EffectCatalog::get()
                    .skill(id, 0)
                    .map_or_else(|| format!("Custom effect #{id}"), |effect| effect.label.clone())
            },
        )
    }

    pub(super) fn effect_picker(&mut self, ui: &mut Ui, height: f32, entering: bool) {
        let catalog = EffectCatalog::get();
        let current = self.effect_type();
        let list_width = (ui.available_width() * 0.51).round();
        let detail_width = ui.available_width() - list_width - space::XL;
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout([list_width, height].into(), Layout::top_down(Align::Min), |ui| {
                ui.set_width(list_width);
                ui.set_height(height);
                widgets::section_title(ui, "Find an effect");
                let search = ui.add(
                    widgets::text_field(&mut self.effect_search)
                        .desired_width(f32::INFINITY)
                        .hint_text("Search by name, ID or parameter"),
                );
                if entering {
                    search.request_focus();
                }
                if search.changed() {
                    self.proposed_effect = None;
                }
                let query = self.effect_search.trim().to_ascii_lowercase();
                let mut found: Vec<_> = catalog.skills().filter(|effect| matches_effect(effect, &query)).collect();
                if query.is_empty()
                    && let Some(index) = found.iter().position(|effect| Some(effect.id) == current)
                {
                    found[..=index].rotate_right(1);
                } else if !query.is_empty() {
                    found.sort_by_cached_key(|effect| !effect.label.to_ascii_lowercase().contains(&query));
                }
                if !query.is_empty()
                    && (search.has_focus() || search.lost_focus())
                    && ui.input(|input| input.key_pressed(egui::Key::Enter))
                    && let [effect] = found.as_slice()
                {
                    self.proposed_effect = Some(effect.id);
                    self.reset_parameters = true;
                }
                ui.label(widgets::caption(if query.is_empty() {
                    format!("{} effects", found.len())
                } else {
                    format!("{} matches", found.len())
                }));
                if found.is_empty() {
                    widgets::empty_state(
                        ui,
                        icons::SEARCH,
                        "No matching effects",
                        "Try a name such as heal, or enter an effect ID.",
                    );
                }
                ScrollArea::vertical().id_salt(("effect-options", &query)).max_height(ui.available_height()).show_rows(
                    ui,
                    32.0,
                    found.len(),
                    |ui, range| {
                        for effect in &found[range] {
                            let selected = self.proposed_effect.or(current) == Some(effect.id);
                            let label = format!("{} · {}", effect.id, effect.label);
                            let button = egui::Button::selectable(selected, label)
                                .wrap_mode(egui::TextWrapMode::Truncate)
                                .min_size([ui.available_width(), 32.0].into());
                            if ui.add(button).on_hover_text(&effect.label).clicked()
                                && self.proposed_effect != Some(effect.id)
                            {
                                self.proposed_effect = Some(effect.id);
                                self.reset_parameters = true;
                            }
                        }
                    },
                );
            });
            ui.add_space(space::SM);
            ui.allocate_ui_with_layout([detail_width, height].into(), Layout::top_down(Align::Min), |ui| {
                ui.set_width(detail_width);
                ui.set_height(height);
                ScrollArea::vertical().id_salt("effect-details").max_height(height).show(ui, |ui| {
                    widgets::section_title(ui, "Effect details");
                    let selected = self.proposed_effect.or(current);
                    let changing = selected != current;
                    if changing {
                        ui.label(widgets::caption(format!("Current effect · {}", self.current_effect_label())));
                    }
                    Frame::new()
                        .fill(color::CONTROL_BG)
                        .corner_radius(theme::CARD_RADIUS)
                        .inner_margin(space::LG)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            if let Some(effect) = selected.and_then(|id| catalog.skill(id, 0)) {
                                let context = if changing {
                                    "Selected effect"
                                } else if self.new_id.is_some() {
                                    "Draft effect"
                                } else {
                                    "Current effect"
                                };
                                ui.label(widgets::caption(format!("{context} #{}", effect.id)));
                                widgets::section_title(ui, &effect.label);
                                ui.label(widgets::muted(&effect.description));
                                if let Some(vars) = effect.vars.as_ref().filter(|vars| !vars.is_empty()) {
                                    ui.add_space(space::SM);
                                    ui.label(widgets::caption("Parameters"));
                                    for var in vars.iter().take(4) {
                                        ui.label(var.label.as_str());
                                    }
                                    if vars.len() > 4 {
                                        ui.label(widgets::caption(format!("{} more in setup", vars.len() - 4)));
                                    }
                                }
                            } else {
                                widgets::section_title(ui, &self.current_effect_label());
                                ui.label(widgets::muted("Choose an effect to see how it works."));
                            }
                        });
                    if changing {
                        ui.add_space(space::LG);
                        widgets::section_title(ui, "Starting values");
                        ui.radio_value(&mut self.reset_parameters, true, "Reset effect parameters to 0");
                        ui.radio_value(&mut self.reset_parameters, false, "Keep current numbers");
                        ui.label(widgets::caption(if self.reset_parameters {
                            "Timing, targeting and the applied state stay as configured."
                        } else {
                            "Check each value in setup. The new effect may use it differently."
                        }));
                    }
                });
            });
        });
    }

    pub(super) fn effect_values(&mut self, ui: &mut Ui, height: f32) {
        let catalog = EffectCatalog::get();
        let skill_id = if self.new_id.is_some() { self.id_to_insert().unwrap_or(0) } else { self.skill_id };
        let effect_type = self.effect_type().unwrap_or_default();
        let effect = catalog.skill(effect_type, skill_id);
        ScrollArea::vertical().max_height(height).id_salt("effect-values").auto_shrink([false, false]).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let label = effect.map_or_else(|| self.current_effect_label(), |effect| effect.label.clone());
                widgets::section_title(ui, &label);
                ui.label(widgets::caption(format!("#{effect_type}")));
                if widgets::button(ui, icons::SWAP, "Change effect").clicked() {
                    self.proposed_effect = None;
                    self.tab = Tab::Effect;
                }
            });
            if let Some(effect) = effect {
                egui::CollapsingHeader::new("How this effect works").id_salt(effect_type).show(ui, |ui| {
                    ui.label(widgets::muted(&effect.description));
                    if effect.id != effect_type {
                        ui.label(widgets::caption(format!("Skill ID #{skill_id} supplies the parameter meanings.")));
                    }
                });
            }
            let changed_type =
                self.rows.iter().any(|row| row.name.eq_ignore_ascii_case("effect_type") && row.is_dirty());
            let changed_tooltip =
                self.rows.iter().any(|row| row.name.eq_ignore_ascii_case("tooltip_id") && row.is_dirty());
            if changed_type && !changed_tooltip {
                ui.horizontal_wrapped(|ui| {
                    ui.label(widgets::caption("The preview uses the inherited tooltip text."));
                    if ui.link("Edit tooltip ID").clicked() {
                        self.tab = Tab::Setup;
                        self.setup_section = Some("Identity");
                    }
                });
            }
            ui.add_space(space::MD);
            match effect.and_then(|e| e.vars.as_deref()) {
                Some([]) => {
                    ui.label(widgets::muted("This effect has no documented parameters."));
                }
                Some(variables) => {
                    for var in variables {
                        let control = if var.buff_reference {
                            Control::State
                        } else if var.boolean {
                            Control::Toggle
                        } else if let Some(scale) = var.time_storage_per_second {
                            Control::Seconds(scale)
                        } else if !var.mask.is_empty() {
                            Control::Mask(&var.mask)
                        } else if !var.options.is_empty() {
                            Control::Options(&var.options)
                        } else {
                            Control::Value
                        };
                        self.guided_row(ui, &var.column, &var.label, control);
                    }
                }
                None => {
                    ui.label(widgets::muted(
                        "No parameter meanings are available for this effect. You can edit its stored values here.",
                    ));
                    for number in 1..=20 {
                        self.guided_row(ui, &format!("var{number}"), &format!("Parameter {number}"), Control::Value);
                    }
                }
            }
        });
    }

    pub(super) fn skill_setup(&mut self, ui: &mut Ui, height: f32) {
        let catalog = EffectCatalog::get();
        ScrollArea::vertical().id_salt("skill-setup").max_height(height).auto_shrink([false, false]).show(ui, |ui| {
            for &(title, fields) in SECTIONS {
                let open_identity = self.setup_section == Some(title);
                egui::CollapsingHeader::new(title)
                    .id_salt(("skill-setup", title))
                    .default_open(title == "Timing")
                    .open(open_identity.then_some(true))
                    .show(ui, |ui| {
                        if open_identity {
                            ui.scroll_to_cursor(Some(Align::Min));
                            self.setup_section = None;
                        }
                        for &(name, label, control) in fields {
                            let control = match name {
                                "target" => Control::Options(catalog.options("TargetTypeOptions")),
                                "elemental" => Control::Options(catalog.options("ElementTypeOptions")),
                                _ => control,
                            };
                            self.guided_row(ui, name, label, control);
                        }
                    });
            }
        });
    }

    fn guided_row(&mut self, ui: &mut Ui, column: &str, label: &str, control: Control<'_>) {
        let states = self.preview.state_names();
        let Some(row) = self.rows.iter_mut().find(|row| row.name.eq_ignore_ascii_case(column)) else {
            return;
        };
        ui.push_id(column, |ui| {
            let width = ui.available_width();
            ui.horizontal_top(|ui| {
                let label_width = width * 0.48;
                let label_id = ui
                    .allocate_ui_with_layout(
                        [label_width, theme::CONTROL_HEIGHT].into(),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(label_width);
                            ui.add_space(space::XS);
                            ui.add(egui::Label::new(RichText::new(label)).wrap()).on_hover_text(column).id
                        },
                    )
                    .inner;
                ui.allocate_ui_with_layout(
                    [(width * 0.34).min(220.0), theme::CONTROL_HEIGHT].into(),
                    Layout::top_down(Align::Min),
                    |ui| {
                        if row.read_only {
                            value_editor(ui, row, Some(label_id));
                            return;
                        }
                        match control {
                            Control::Value => value_editor(ui, row, Some(label_id)),
                            Control::Toggle => guided_toggle(ui, row, label),
                            Control::Seconds(scale) => {
                                let mut seconds = number(row) / scale;
                                if ui
                                    .add(egui::DragValue::new(&mut seconds).speed(0.05).max_decimals(5).suffix(" s"))
                                    .labelled_by(label_id)
                                    .changed()
                                {
                                    let value = format!("{:.8}", seconds * scale);
                                    row.set(value.trim_end_matches('0').trim_end_matches('.').into());
                                }
                            }
                            Control::Options(options) => options_picker(ui, row, options),
                            Control::Mask(bits) => mask_picker(ui, row, bits),
                            Control::State => state_picker(ui, row, states),
                        }
                        if let Some(error) = &row.error {
                            ui.label(RichText::new(error).color(color::DANGER));
                        }
                    },
                );
                if row.is_dirty() && widgets::icon_button(ui, icons::DISCARD, "Restore the original value").clicked() {
                    row.set(row.db_text.clone());
                }
            });
        });
    }
}

fn matches_effect(effect: &EffectDefinition, query: &str) -> bool {
    if let Ok(id) = query.strip_prefix('#').unwrap_or(query).parse::<i32>() {
        return effect.id == id;
    }
    query.is_empty()
        || effect.label.to_ascii_lowercase().contains(query)
        || effect.enum_name.as_ref().is_some_and(|name| name.to_ascii_lowercase().contains(query))
        || effect
            .vars
            .as_ref()
            .is_some_and(|vars| vars.iter().any(|var| var.label.to_ascii_lowercase().contains(query)))
}

#[derive(Clone, Copy)]
enum Control<'a> {
    Value,
    Toggle,
    Seconds(f64),
    Options(&'a [EffectOption]),
    Mask(&'a [EffectBit]),
    State,
}

fn number(row: &FieldRow) -> f64 {
    row.text.trim().parse().unwrap_or(0.0)
}

fn integer(row: &FieldRow) -> i64 {
    row.text.trim().parse().unwrap_or_else(|_| number(row) as i64)
}

fn guided_toggle(ui: &mut Ui, row: &mut FieldRow, label: &str) {
    let mut on = number(row) != 0.0 || row.text.eq_ignore_ascii_case("true");
    if widgets::toggle(ui, &mut on, label).changed() {
        row.set(if on { "1" } else { "0" }.into());
    }
}

fn options_picker(ui: &mut Ui, row: &mut FieldRow, options: &[EffectOption]) {
    let value = integer(row);
    let text = options
        .iter()
        .find(|option| option.value == value)
        .map_or_else(|| format!("Custom value ({value})"), |option| option.label.clone());
    egui::ComboBox::from_id_salt("options").width(ui.available_width().min(300.0)).selected_text(text).show_ui(
        ui,
        |ui| {
            for option in options {
                if ui
                    .selectable_label(value == option.value, format!("{} · {}", option.label, option.value))
                    .on_hover_text(&option.description)
                    .clicked()
                {
                    row.set(option.value.to_string());
                }
            }
        },
    );
}

fn mask_picker(ui: &mut Ui, row: &mut FieldRow, bits: &[EffectBit]) {
    let mask = integer(row);
    let count = bits.iter().filter(|bit| mask & bit.value != 0).count();
    let text = if count == 0 { "Choose flags".into() } else { format!("{count} selected") };
    ui.menu_button(text, |ui| {
        ScrollArea::vertical().max_height(350.0).show(ui, |ui| {
            for bit in bits {
                let mut set = mask & bit.value != 0;
                let updated = (mask ^ bit.value).to_string();
                let invalid = FieldValue::parse(row.kind, &updated).err();
                let response = ui.add_enabled(invalid.is_none(), egui::Checkbox::new(&mut set, &bit.label));
                if response.changed() {
                    row.set(updated);
                } else if let Some(error) = invalid {
                    response.on_disabled_hover_text(error.to_string());
                }
            }
        });
    });
    if count == 1
        && let Some(bit) = bits.iter().find(|bit| mask & bit.value != 0)
    {
        ui.label(widgets::caption(&bit.label));
    }
}

fn state_picker(ui: &mut Ui, row: &mut FieldRow, states: &[(i32, String)]) {
    let id = integer(row) as i32;
    ui.horizontal(|ui| {
        let field = widgets::sized_text_field(&mut row.text, 78.0).hint_text("State ID");
        if ui.add(field).changed() {
            row.validate();
        }
        let mut search: String = ui.data_mut(|data| data.get_temp(ui.id().with("state-search")).unwrap_or_default());
        ui.menu_button("Find state", |ui| {
            ui.add(widgets::sized_text_field(&mut search, 230.0).hint_text("State name or ID"));
            let query = search.trim().to_ascii_lowercase();
            let matches: Vec<_> = states
                .iter()
                .filter(|(id, name)| {
                    query.is_empty() || id.to_string().contains(&query) || name.to_ascii_lowercase().contains(&query)
                })
                .collect();
            if ui.selectable_label(id <= 0, "None · 0").clicked() {
                row.set("0".into());
                ui.close();
            }
            ScrollArea::vertical().max_height(308.0).show_rows(ui, 24.0, matches.len(), |ui, range| {
                for (state_id, name) in &matches[range] {
                    if ui
                        .selectable_label(
                            id == *state_id,
                            format!("{} · {}", state_id, game_tooltip::plain_skill_name(name)),
                        )
                        .clicked()
                    {
                        row.set(state_id.to_string());
                        ui.close();
                    }
                }
            });
        });
        ui.data_mut(|data| data.insert_temp(ui.id().with("state-search"), search));
    });
    if let Ok(index) = states.binary_search_by_key(&id, |(id, _)| *id) {
        ui.label(widgets::caption(game_tooltip::plain_skill_name(&states[index].1).into_owned()));
    }
}

use Control::{Seconds, State, Toggle, Value};

type SetupField = (&'static str, &'static str, Control<'static>);

const SECTIONS: &[(&str, &[SetupField])] = &[
    (
        "Applied state",
        &[
            ("state_id", "State applied by the skill", State),
            ("state_level_base", "Base state level", Value),
            ("state_level_per_skl", "State levels added per skill level", Value),
            ("state_level_per_enhance", "State levels added per card upgrade", Value),
            ("state_second", "Base duration", Seconds(1.0)),
            ("state_second_per_level", "Duration added per skill level", Seconds(1.0)),
            ("state_second_per_enhance", "Duration added per card upgrade", Seconds(1.0)),
            ("probability_on_hit", "Base chance to apply on hit (%)", Value),
            ("probability_inc_by_slv", "Chance added per skill level (percentage points)", Value),
        ],
    ),
    (
        "Timing",
        &[
            ("delay_cast", "Base cast time", Seconds(1.0)),
            ("delay_cast_per_skl", "Cast time added per skill level", Seconds(1.0)),
            ("delay_cast_mode_per_enhance", "Cast time multiplier change per card upgrade", Value),
            ("delay_common", "Global cooldown", Seconds(1.0)),
            ("delay_cooltime", "Base cooldown", Seconds(1.0)),
            ("delay_cooltime_per_skl", "Cooldown added per skill level", Seconds(1.0)),
            ("delay_cooltime_mode_per_enhance", "Cooldown multiplier change per card upgrade", Value),
            ("cool_time_group_id", "Group that shares the cooldown", Value),
        ],
    ),
    (
        "Identity",
        &[
            ("text_id", "Skill name · StringResource ID", Value),
            ("tooltip_id", "Tooltip template · StringResource ID", Value),
            ("icon_file_name", "Icon file", Value),
            ("elemental", "Element", Value),
            ("is_passive", "Active skill", Toggle),
            ("is_physical_act", "Magical action", Toggle),
            ("is_harmful", "Harmful to targets", Toggle),
            ("is_toggle", "Toggle skill", Toggle),
            ("toggle_group", "Toggle group", Value),
            ("skill_lvup_limit", "Block bonus skill levels", Toggle),
            ("skill_enchant_link_id", "Skill linked to this skill card", Value),
        ],
    ),
    (
        "Targeting",
        &[
            ("target", "Target type", Value),
            ("is_need_target", "Requires a selected target", Toggle),
            ("is_corpse", "Targets corpses", Toggle),
            ("cast_range", "Maximum cast range", Value),
            ("valid_range", "Maximum range for the effect", Value),
            ("uf_self", "Can affect the caster", Toggle),
            ("uf_party", "Can affect party members", Toggle),
            ("uf_guild", "Can affect guild members", Toggle),
            ("uf_neutral", "Can affect neutral targets", Toggle),
            ("uf_purple", "Can affect purple-name targets", Toggle),
            ("uf_enemy", "Can affect enemies", Toggle),
            ("tf_avatar", "Can affect players", Toggle),
            ("tf_summon", "Can affect summons", Toggle),
            ("tf_monster", "Can affect monsters", Toggle),
        ],
    ),
    (
        "Requirements",
        &[
            ("need_hp", "Required HP", Value),
            ("need_mp", "Required MP", Value),
            ("need_havoc", "Required Havoc", Value),
            ("need_havoc_burst", "Requires Havoc Burst", Toggle),
            ("need_state_id", "Required state", State),
            ("need_state_level", "Minimum required state level", Value),
            ("need_state_exhaust", "Consume the required state", Toggle),
        ],
    ),
    (
        "Costs",
        &[
            ("cost_hp", "Base HP cost", Value),
            ("cost_hp_per_skl", "HP cost added per skill level", Value),
            ("cost_hp_per", "Base HP cost (% of max HP)", Value),
            ("cost_hp_per_skl_per", "HP cost added per level (percentage points)", Value),
            ("cost_mp", "Base MP cost", Value),
            ("cost_mp_per_skl", "MP cost added per skill level", Value),
            ("cost_mp_per_enhance", "MP cost change per card upgrade", Value),
            ("cost_mp_per", "Base MP cost (% of max MP)", Value),
            ("cost_mp_per_skl_per", "MP cost added per level (percentage points)", Value),
            ("cost_havoc", "Base Havoc cost", Value),
            ("cost_havoc_per_skl", "Havoc cost added per skill level", Value),
            ("cost_energy", "Base energy cost", Value),
            ("cost_energy_per_skl", "Energy cost added per skill level", Value),
            ("cost_exp", "Base experience cost", Value),
            ("cost_exp_per_enhance", "Experience cost change per card upgrade", Value),
            ("cost_jp", "Base job point cost", Value),
            ("cost_jp_per_enhance", "Job point cost change per card upgrade", Value),
            ("cost_item", "Consumed item ID", Value),
            ("cost_item_count", "Base item quantity", Value),
            ("cost_item_count_per_skl", "Item quantity added per skill level", Value),
        ],
    ),
    (
        "Hit, critical and threat",
        &[
            ("hit_bonus", "Base accuracy bonus", Value),
            ("hit_bonus_per_enhance", "Accuracy added per card upgrade", Value),
            ("percentage", "Percentage", Value),
            ("critical_bonus", "Base critical hit bonus", Value),
            ("critical_bonus_per_skl", "Critical hit bonus added per skill level", Value),
            ("hate_mod", "Threat multiplier", Value),
            ("hate_basic", "Base threat", Value),
            ("hate_per_skl", "Threat added per skill level", Value),
            ("hate_per_enhance", "Threat added per card upgrade", Value),
        ],
    ),
];
