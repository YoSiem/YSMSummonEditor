use super::*;
use crate::value::{FieldKind, FieldValue, SkillField};

fn record(id: i32, values: &[(&str, f32)]) -> SkillRecord {
    SkillRecord {
        skill_id: id,
        fields: values
            .iter()
            .map(|&(name, value)| SkillField {
                name: name.to_owned(),
                kind: FieldKind::F32,
                value: FieldValue::F32(value),
            })
            .collect(),
    }
}

fn input<'a>(fields: &'a SkillRecord, template: &'a str) -> SkillTooltipInput<'a> {
    SkillTooltipInput {
        name: "Flame Arrow",
        template,
        fields,
        level: 3,
        enhance: 0,
        physical_attack: 1850.0,
        magic_attack: 1250.0,
        max_mp: 3500,
        current_mp: 1520,
        detail: true,
        next_level: false,
    }
}

#[test]
fn live_formula_uses_single_precision_stats_and_resource_labels() {
    let fields = record(1, &[("effect_type", 201.0), ("var1", 1.25), ("var2", 0.15), ("var3", 30.0)]);
    let strings = |id| match id {
        2_000_000_201 => Some(
            "if( ( mag+fx.v1+(slv*fx.v2) ), rep( $1558, '#@value@#', int( mag+fx.v1+(slv*fx.v2) ) ) & if( ep*fx.v3, '<#17f39c>(+' & int( ep*fx.v3 ) & ')<#ffffff>' ) & '<br>' )",
        ),
        1558 => Some("Deals #@value@# magic damage"),
        _ => None,
    };
    let resources = SkillTooltipResources {
        strings: &strings,
        states: &|_| None,
        item_name: None,
        enchant_skill: None,
        name_id: None,
    };
    let rendered = build_skill_tooltip(input(&fields, "<b>Flame Arrow Lv #@level@#</b>"), resources);
    assert_eq!(rendered.markup, "<b>Flame Arrow Lv 3</b><br>Deals 1251 magic damage");
    assert!(rendered.missing_inputs.is_empty());
}

#[test]
fn auto_header_uses_edited_cost_delay_and_localized_strings() {
    let fields = record(
        1,
        &[
            ("is_passive", 1.0),
            ("is_harmful", 1.0),
            ("is_physical_act", 0.0),
            ("elemental", 1.0),
            ("cost_mp", 12.0),
            ("cost_mp_per_skl", 3.0),
            ("delay_cast", 0.8),
            ("delay_cast_per_skl", 0.1),
            ("delay_cooltime", 70.0),
        ],
    );
    let strings = |id| match id {
        9501 => Some("Lv. "),
        6450 => Some("Fire"),
        7024 => Some("min"),
        7025 => Some("sec"),
        1_700_002_003 => Some("Physical attack"),
        1_700_002_007 => Some("MP #@value@#"),
        1_700_002_013 => Some("Cast time #@value@#"),
        1_700_002_015 => Some("Cooldown #@value@#"),
        _ => None,
    };
    let resources = SkillTooltipResources {
        strings: &strings,
        states: &|_| None,
        item_name: None,
        enchant_skill: None,
        name_id: None,
    };
    let rendered = build_skill_tooltip(input(&fields, "@#auto_tooltip#@<br>Rains arrows."), resources);
    assert!(rendered.markup.contains("Flame Arrow Lv. 3"), "{}", rendered.markup);
    assert!(rendered.markup.contains("Physical attack · Fire"), "{}", rendered.markup);
    assert!(rendered.markup.contains("MP 21"), "{}", rendered.markup);
    assert!(rendered.markup.contains("Cast time 1.1sec"), "{}", rendered.markup);
    assert!(rendered.markup.contains("Cooldown 1min 10sec"), "{}", rendered.markup);
    assert!(rendered.markup.contains("Rains arrows."), "{}", rendered.markup);
}

#[test]
fn state_lookup_includes_effect_specific_vars_and_referenced_state() {
    let fields =
        record(1, &[("effect_type", 904.0), ("state_id", 14.0), ("var5", 15.0), ("var11", 16.0), ("var12", 17.0)]);
    assert_eq!(skill_tooltip_state_ids(&fields), [14, 16, 15]);
    let state = record(16, &[("effect_type", 88.0), ("value_0", 24.0)]);
    assert_eq!(state_tooltip_reference_id(&state), Some(24));
}

#[test]
fn formula_dependencies_exclude_literals_and_deduplicate() {
    let formula = "rep($1558,'$2001',$ 1023)&$1558&$(tenacitydb.nameid(fx.v1))";
    assert_eq!(formula_string_ids(formula), [1023, 1558]);
}

#[test]
fn effect_evaluation_uses_the_clients_left_to_right_stack() {
    let fields = record(1, &[("effect_type", 9292.0)]);
    let strings = |id| match id {
        2_000_009_292 => Some("int(2+3*4) & ' / ' & int(2+(3*4)) &"),
        _ => None,
    };
    let resources = SkillTooltipResources {
        strings: &strings,
        states: &|_| None,
        item_name: None,
        enchant_skill: None,
        name_id: None,
    };
    let rendered = build_skill_tooltip(input(&fields, "Effect"), resources);
    assert_eq!(rendered.markup, "Effect<br>20 / 14");
}

#[test]
fn applied_state_card_uses_curve_and_selected_stat_names() {
    let fields = record(
        123,
        &[
            ("effect_type", 301.0),
            ("is_passive", 1.0),
            ("state_id", 1234.0),
            ("state_level_per_skl", 2.0),
            ("state_second", 30.0),
        ],
    );
    let state = record(1234, &[("effect_type", 2.0), ("value_0", 0b1001 as f32), ("value_1", 0.05), ("value_2", 0.01)]);
    let states = |id| (id == 1234).then_some(SkillTooltipState { name: "Bear's Resolve", fields: &state });
    let resources = SkillTooltipResources {
        strings: &|_| None,
        states: &states,
        item_name: None,
        enchant_skill: None,
        name_id: None,
    };
    let rendered = build_skill_tooltip(SkillTooltipInput { enhance: 10, ..input(&fields, "Flame Arrow") }, resources);
    assert!(rendered.markup.contains("Gives the Bear's Resolve effect for 30sec"), "{}", rendered.markup);
    assert!(rendered.markup.contains("Strength/Agility +16%"), "{}", rendered.markup);
    assert!(rendered.markup.contains("effect strength +80%"), "{}", rendered.markup);
}

#[test]
fn state_rates_show_three_separately_scaled_bonuses() {
    let fields =
        record(20, &[("effect_type", 201.0), ("value_0", 0.1), ("value_1", 0.03), ("value_2", 0.2), ("value_4", 0.5)]);
    let strings = |id| match id {
        1_700_002_100 => Some("Character EXP and JP #@value@#%"),
        1_700_002_101 => Some("Drop rate #@value@#%"),
        1_700_002_102 => Some("Summon EXP #@value@#%"),
        _ => None,
    };
    let output = build_state_tooltip(
        StateTooltipInput {
            name: "Élan",
            template: "World rate bonus",
            fields: &fields,
            level: 4,
            physical_attack: 0.0,
            magic_attack: 0.0,
        },
        SkillTooltipResources {
            strings: &strings,
            states: &|_| None,
            item_name: None,
            enchant_skill: None,
            name_id: None,
        },
    );
    assert!(
        output.markup.contains("Character EXP and JP +20%<br>Drop rate +22%<br>Summon EXP +50%"),
        "{}",
        output.markup
    );
}
