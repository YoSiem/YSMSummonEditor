use super::{Preview, card, delay, effect_type, markup, read, scaled, state_tooltip_reference_id};

mod cases;

const BASIC_ATTRIBUTES: [(u32, i32, &str); 6] = [
    (1, 7101, "Strength"),
    (2, 7102, "Vitality"),
    (8, 7103, "Agility"),
    (4, 7104, "Dexterity"),
    (16, 7105, "Intelligence"),
    (32, 7106, "Wisdom"),
];

const STATS_A: &[(u32, i32, &str)] = &[
    (6, 7107, "Luck"),
    (7, 7108, "Physical Attack"),
    (8, 7109, "Magic Attack"),
    (9, 7110, "Physical Defence"),
    (10, 7111, "Magic Defence"),
    (11, 7112, "Attack Speed"),
    (12, 7113, "Cast Speed"),
    (13, 7114, "Move Speed"),
    (14, 7115, "Accuracy"),
    (15, 7116, "Magic Accuracy"),
    (16, 7117, "Critical Chance"),
    (17, 7118, "Block Chance"),
    (18, 7119, "Block Defence"),
    (19, 7120, "Evasion"),
    (20, 7121, "Magic Resistance"),
    (21, 7122, "Max HP"),
    (22, 7123, "Max MP"),
    (23, 7124, "Max SP"),
    (24, 7125, "HP Recovery"),
    (25, 7126, "MP Recovery"),
    (26, 7127, "SP Recovery"),
    (27, 7128, "HP Recovery Ratio"),
    (28, 7129, "MP Recovery Ratio"),
    (30, 7130, "Max Weight"),
];

const STATS_B: &[(u32, i32, &str)] = &[
    (0, 7131, "Neutral Resistance"),
    (1, 7132, "Fire Resistance"),
    (2, 7133, "Water Resistance"),
    (3, 7134, "Wind Resistance"),
    (4, 7135, "Earth Resistance"),
    (5, 7136, "Light Resistance"),
    (6, 7137, "Dark Resistance"),
    (9, 9778, "Perfect Block"),
    (10, 9779, "Ignore Physical Defence"),
    (11, 9780, "Ignore Magic Defence"),
    (12, 9781, "Physical Penetration"),
    (13, 9782, "Magic Penetration"),
    (14, 7138, "Neutral Damage"),
    (15, 7139, "Fire Damage"),
    (16, 7140, "Water Damage"),
    (17, 7141, "Wind Damage"),
    (18, 7142, "Earth Damage"),
    (19, 7143, "Light Damage"),
    (20, 7144, "Dark Damage"),
    (21, 7145, "Additional Neutral Damage"),
    (22, 7146, "Additional Fire Damage"),
    (23, 7147, "Additional Water Damage"),
    (24, 7148, "Additional Wind Damage"),
    (25, 7149, "Additional Earth Damage"),
    (26, 7150, "Additional Light Damage"),
    (27, 7151, "Additional Dark Damage"),
    (28, 7152, "Critical Damage"),
];

pub(super) fn skill_states(fields: &crate::value::SkillRecord) -> Vec<(i32, Option<usize>)> {
    let mut states = Vec::new();
    let main_id = read(fields, "state_id") as i32;
    if main_id > 0 {
        states.push((main_id, None));
    }
    // The first column is the state ID. Where SFrame uses a separate state
    // level, the second column points at its base/per-level pair.
    let columns: &[(usize, Option<usize>)] = match effect_type(fields) {
        301 | 302 | 307 | 605 => &[(1, None), (2, None), (3, None), (4, None), (5, None)],
        304 => &[(5, Some(6))],
        308 => &[(1, Some(4)), (2, Some(8)), (3, Some(10))],
        309 => &[(1, Some(2))],
        311 => &[
            (1, None),
            (2, None),
            (3, None),
            (4, None),
            (5, None),
            (6, None),
            (7, None),
            (8, None),
            (9, None),
            (10, None),
        ],
        701 => &[(4, None), (5, None)],
        702 => &[(4, None), (5, None), (6, None), (7, None), (8, None)],
        // The legacy client falls through from sequential state to var5.
        904 => &[(11, Some(12)), (5, None)],
        10048..=10062 => &[(1, None)],
        30601 => &[(13, None), (14, None), (15, None)],
        _ => &[],
    };
    states.extend(columns.iter().filter_map(|(column, level)| {
        let id = read(fields, &format!("var{column}")) as i32;
        (id > 0).then_some((id, *level))
    }));
    states
}

pub(super) fn granted(preview: &Preview<'_, '_>, level: i32) -> String {
    let fields = preview.input.fields;
    let mut states = skill_states(fields);
    for reference in states
        .iter()
        .filter_map(|(id, _)| preview.state(*id))
        .filter_map(|state| state_tooltip_reference_id(state.fields))
        .collect::<Vec<_>>()
    {
        states.push((reference, None));
    }
    if states.is_empty() {
        return String::new();
    }
    let duration = delay(fields, "state_second", "state_second_per_level", level);
    let mut time = markup::game_time(preview, duration);
    let duration_bonus = card::duration_bonus(preview, duration);
    if duration_bonus != 0.0 {
        time.push_str(&preview.formatted(
            7001,
            "<#17f39c>(#@enhance@#)<#ffffff>",
            &[("enhance", &markup::game_time(preview, duration_bonus))],
        ));
    }
    let probability = (scaled(fields, "probability_on_hit", "probability_inc_by_slv", level) as i32).to_string();

    let mut result = String::new();
    for (id, level_column) in states {
        let Some(state) = preview.state(id) else { continue };
        if !matches!(id, 6502..=6513 | 6515..=6519 | 23492) {
            let (label, fallback) = if read(fields, "is_toggle") == 0.0 && duration != 0.0 {
                (1606, "Gives the #@state_name@# effect for #@state_time@#")
            } else {
                (2057, "#@success_per@#% chance to give the #@state_name@# effect")
            };
            if state.name.trim().is_empty() {
                continue;
            }
            let decl = preview.formatted(
                label,
                fallback,
                &[("state_name", state.name), ("state_time", &time), ("success_per", &probability)],
            );
            result.push_str(&format!("<br><#FFC57F>{decl}<#FFFFFF>"));
        }
        let effective_level = level_column.map_or_else(
            || card::state_level(preview, level),
            |column| {
                let base = read(fields, &format!("var{column}")) as f32;
                let per = read(fields, &format!("var{}", column + 1)) as f32;
                (base + per * level as f32) as i32
            },
        );
        for text in
            [base_effect(preview, state.fields, effective_level), detail(preview, state.fields, effective_level)]
        {
            if !text.is_empty() {
                result.push_str("<br>");
                result.push_str(&text);
            }
        }
    }
    result
}

pub(super) fn passive(preview: &Preview<'_, '_>, level: i32) -> String {
    let fields = preview.input.fields;
    let effect = effect_type(fields);
    if !matches!(effect, 3 | 4) {
        return String::new();
    }
    let values: [f64; 20] = std::array::from_fn(|idx| read(fields, &format!("var{}", idx + 1)));
    parameter_lines(preview, &values, level, effect == 4, true, false)
}

pub(super) fn mask_names(preview: &Preview<'_, '_>, mask: u32, second: bool) -> String {
    let stat_labels = if second { STATS_B } else { STATS_A };
    let mut names = Vec::new();
    if !second {
        // Generic fx_expr helper uses the wire order, unlike the tooltip stat grouping.
        for (bit, id, fallback) in [
            BASIC_ATTRIBUTES[0],
            BASIC_ATTRIBUTES[1],
            BASIC_ATTRIBUTES[3],
            BASIC_ATTRIBUTES[2],
            BASIC_ATTRIBUTES[4],
            BASIC_ATTRIBUTES[5],
        ] {
            if mask & bit != 0 {
                names.push(preview.string(id, fallback));
            }
        }
    }
    for &(bit, label, fallback) in stat_labels {
        if mask & (1 << bit) != 0 {
            let label = if !second {
                match bit {
                    7..=17 => 1735 + (bit - 7) as i32,
                    19..=22 => 1746 + (bit - 19) as i32,
                    24 | 25 => 1750 + (bit - 24) as i32,
                    27 | 28 => 1752 + (bit - 27) as i32,
                    _ => label,
                }
            } else {
                label
            };
            names.push(preview.string(label, fallback));
        }
    }
    names.join(", ")
}

fn bitset_line(preview: &Preview<'_, '_>, mask: u32, value: f64, second: bool, amplify: bool, shield: bool) -> String {
    let amount = signed(value, amplify);
    let (template, fallback) = if shield {
        (7155, "#@bitset_text@# #@value@# when wearing a shield")
    } else {
        (7153, "#@bitset_text@# #@value@#")
    };
    let mut lines = Vec::new();
    if !second {
        let common = BASIC_ATTRIBUTES
            .iter()
            .filter(|(bit, _, _)| mask & bit != 0)
            .map(|(_, id, fallback)| preview.string(*id, fallback))
            .collect::<Vec<_>>()
            .join("/");
        if !common.is_empty() {
            lines.push(preview.formatted(template, fallback, &[("bitset_text", &common), ("value", &amount)]));
        }
    }
    for &(bit, id, name) in if second { STATS_B } else { STATS_A } {
        if mask & (1 << bit) != 0 {
            lines.push(preview.formatted(
                template,
                fallback,
                &[("bitset_text", preview.string(id, name)), ("value", &amount)],
            ));
        }
    }
    lines.join(" / ")
}

fn parameter_lines(
    preview: &Preview<'_, '_>,
    values: &[f64; 20],
    level: i32,
    amplify: bool,
    skill: bool,
    shield: bool,
) -> String {
    let groups: &[(usize, bool)] = if shield {
        &[(0, false), (3, false), (6, true), (9, true)]
    } else if skill {
        &[(0, false), (3, false), (6, true), (9, true), (12, false), (15, false)]
    } else {
        &[(0, false), (3, false), (12, false), (15, false), (6, true), (9, true)]
    };
    let mut lines = Vec::new();
    for &(index, second) in groups {
        let mask = values[index] as u32;
        if mask == 0 {
            continue;
        }
        let value = if skill {
            f64::from(values[index + 1] as f32 + values[index + 2] as f32 * level as f32)
        } else {
            values[index + 1] + values[index + 2] * f64::from(level)
        };
        let line = bitset_line(
            preview,
            mask,
            value * if amplify { 100.0 } else { 1.0 },
            second,
            amplify,
            shield && lines.is_empty(),
        );
        if !line.is_empty() {
            lines.push(line);
        }
    }
    if shield && lines.len() > 1 { lines.remove(0) + &lines.join(" / ") } else { lines.join("<br>") }
}

fn signed(value: f64, amplify: bool) -> String {
    let value = value as f32;
    if value == 0.0 {
        return String::new();
    }
    let sign = if value > 0.0 { "+" } else { "" };
    let suffix = if amplify { "%" } else { "" };
    if value.fract() == 0.0 {
        format!("{sign}{value:.0}{suffix}")
    } else {
        let truncate = ((value + 0.005 * value.signum()) * 10.0).trunc() / 10.0;
        format!("{sign}{truncate:.1}{suffix}")
    }
}

fn base_effect(preview: &Preview<'_, '_>, fields: &crate::value::SkillRecord, level: i32) -> String {
    let effect = read(fields, "base_effect_id") as i32;
    if !matches!(effect, 1..=4 | 11 | 12) {
        return String::new();
    }
    let interval = markup::game_time(preview, read(fields, "fire_interval") as f32);
    let amplify = scaled(fields, "amplify_base", "amplify_per_skl", level) as f32;
    let flat = scaled(fields, "add_damage_base", "add_damage_per_skl", level) as f32;
    let attack = if effect <= 2 { preview.input.physical_attack } else { preview.input.magic_attack };
    let value = ((attack as f32 * amplify + flat) as i32).to_string();
    if matches!(effect, 11 | 12) {
        let point = if effect == 11 { preview.string(7005, "HP") } else { preview.string(7006, "MP") };
        preview.formatted(
            1622,
            "Recover #@value@# #@point_name@# every #@state_time@#",
            &[("point_name", point), ("value", &value), ("state_time", &interval)],
        )
    } else {
        let element = (read(fields, "elemental_type") as i32).clamp(0, 6);
        let element = preview.string(7138 + element, "damage");
        let label = if matches!(effect, 2 | 4) { 1621 } else { 1620 };
        preview.formatted(
            label,
            "#@damage@# #@elemental_dmg_type@# every #@state_time@#",
            &[("damage", &value), ("elemental_dmg_type", element), ("state_time", &interval)],
        )
    }
}

pub(super) fn detail(preview: &Preview<'_, '_>, fields: &crate::value::SkillRecord, level: i32) -> String {
    let values: [f64; 20] = std::array::from_fn(|idx| read(fields, &format!("value_{idx}")));
    let kind = effect_type(fields);
    let mut lines = match kind {
        1..=4 => vec![parameter_lines(preview, &values, level, matches!(kind, 2 | 4), false, matches!(kind, 3 | 4))],
        _ => cases::effect_lines(preview, fields, kind, level, &values),
    };
    let pair = |index: usize| values[index] + values[index + 1] * f64::from(level);
    let interval = read(fields, "fire_interval");
    let flat = scaled(fields, "add_damage_base", "add_damage_per_skl", level);
    let amplify = scaled(fields, "amplify_base", "amplify_per_skl", level) * 100.0;
    if interval > 0.0 {
        let time = markup::compact_decimal(interval / 100.0, 2);
        let mut periodic = |point, point_text, label, fallback, value| {
            if value != 0.0 || (label == 1_700_002_115 && flat != 0.0) {
                lines.push(preview.formatted(
                    label,
                    fallback,
                    &[
                        ("point", preview.string(point, point_text)),
                        ("value", &markup::compact_decimal(value, 2)),
                        ("time", &time),
                        ("flat", &markup::compact_decimal(flat, 2)),
                    ],
                ));
            }
        };
        let flat_text = "Recovers #@value@# #@point@# every #@time@# s";
        let percent_text = "Recovers #@value@#% #@point@# every #@time@# s";
        let caster_text = "Recovers #@value@#% of magic attack + #@flat@# #@point@# every #@time@# s";
        match read(fields, "base_effect_id") as i32 {
            11 => periodic(7005, "HP", 1_700_002_115, caster_text, amplify),
            12 => periodic(7006, "MP", 1_700_002_115, caster_text, amplify),
            21 => periodic(7005, "HP", 1_700_002_113, flat_text, flat),
            22 => periodic(7006, "MP", 1_700_002_113, flat_text, flat),
            24 => {
                periodic(7005, "HP", 1_700_002_113, flat_text, flat);
                periodic(7006, "MP", 1_700_002_113, flat_text, flat);
            }
            25 => {
                periodic(7005, "HP", 1_700_002_114, percent_text, pair(0) * 100.0);
                periodic(7006, "MP", 1_700_002_114, percent_text, pair(3) * 100.0);
            }
            _ => {}
        }
    }
    lines.into_iter().filter(|line| !line.is_empty()).collect::<Vec<_>>().join("<br>")
}
