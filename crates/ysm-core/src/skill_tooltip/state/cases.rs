//! Effect lines dispatched by SFrame's GetStateCaseToolTipText.

use super::{Preview, bitset_line, mask_names, signed};
use crate::skill_tooltip::{TooltipResourceKind, markup, scaled};
use crate::value::SkillRecord;

pub(super) fn effect_lines(
    preview: &Preview<'_, '_>,
    fields: &SkillRecord,
    effect: i32,
    level: i32,
    values: &[f64; 20],
) -> Vec<String> {
    let p = preview;
    let pair = |i: usize| values[i] + values[i + 1] * f64::from(level);
    let integer = |i| pair(i) as i32;
    let percent = |i| (pair(i) * 100.0) as i32;
    let raw = |i: usize| values[i] as i32;
    let text = |id| p.string(id, "");
    let put = |id, replacements: &[(&str, &str)]| p.formatted(id, "", replacements);
    let value = |id, value: i32| put(id, &[("value", &value.to_string())]);
    let value_text = |id, value: &str| put(id, &[("value", value)]);
    let chance = |id, value: i32| put(id, &[("probability", &value.to_string())]);
    let modifier = |id, number: f64| value_text(id, &decimal(number, true));
    let stat = |id, number, ratio| put(7153, &[("bitset_text", text(id)), ("value", &signed(number, ratio))]);
    let named = |kind, id| {
        if kind == TooltipResourceKind::State
            && let Some(state) = (p.resources.states)(id)
        {
            return state.name;
        }
        p.resource_name_id(kind, id).map_or("", text)
    };
    let state_name = |id| named(TooltipResourceKind::State, id);
    let skill_name = |id| named(TooltipResourceKind::Skill, id);
    let attribute = |id| {
        text(match id {
            99 => 7089,
            1..=6 => 7082 + id,
            _ => 7082,
        })
    };
    let descent = |id| {
        text(match id {
            99 => 8059,
            0..=9 => 6509 + id,
            _ => 6509,
        })
    };
    let weapons = |positions: &[usize]| {
        positions.iter().filter_map(|&i| weapon_label(raw(i))).map(text).collect::<Vec<_>>().join(" / ")
    };
    let mut lines = Vec::new();
    let mut add = |line: String| {
        if !line.is_empty() {
            lines.push(line);
        }
    };
    match effect {
        8 => {
            let names = mask_names(p, values[0] as u32, false);
            let names = names.split(", ").collect::<Vec<_>>();
            if let [first, second] = &names[..] {
                add(put(1754, &[("bitset_text", first), ("bitset_text2", second), ("value", &percent(1).to_string())]));
            } else {
                add("invalid bit".to_owned());
            }
        }
        21 => add(put(7156, &[("weapon_type", &weapons(&[8, 9, 10, 11])), ("probability", &integer(0).to_string())])),
        22..=25 => {
            let amount = signed(pair(0) * if matches!(effect, 23 | 25) { 100.0 } else { 1.0 }, false);
            add(put(7157 + effect - 22, &[("value", &amount), ("probability", &integer(6).to_string())]));
        }
        26 => {
            if raw(0) > 0
                && let Some(state) = p.state(raw(0))
            {
                let amount = scaled(state.fields, "add_damage_base", "add_damage_per_skl", level) as i32;
                if amount != 0 {
                    add(put(
                        8026,
                        &[
                            ("state_name", state.name),
                            ("probability", &integer(6).to_string()),
                            ("state_time", &(super::read(state.fields, "fire_interval") as i32).to_string()),
                            ("damage", &amount.to_string()),
                        ],
                    ));
                }
            }
        }
        27 | 34 | 40..=42 => {
            let template = match effect {
                27 => 7162,
                34 => 1607,
                41 => 7163,
                _ => 7164,
            };
            let points: &[(usize, i32)] =
                if effect == 27 { &[(0, 7005), (2, 7006), (4, 7007)] } else { &[(0, 7005), (2, 7006)] };
            let probability = integer(if effect == 34 { 4 } else { 6 });
            if !matches!(effect, 40 | 42) || probability != 0 {
                for &(index, point) in points {
                    let amount = pair(index);
                    if amount != 0.0 {
                        let amount = match effect {
                            40 | 42 => (amount as i32).to_string(),
                            41 => percent(index).to_string(),
                            _ => signed(amount, false),
                        };
                        add(put(
                            template,
                            &[
                                ("point_name", text(point)),
                                ("value", &amount),
                                ("probability", &probability.to_string()),
                            ],
                        ));
                    }
                }
                if matches!(effect, 40 | 42) && raw(8) != 99 {
                    let allowed = weapons(&[8, 9, 10, 11]);
                    if !allowed.is_empty() {
                        add(value_text(1_700_002_018, &allowed));
                    }
                }
                if effect == 40 {
                    if raw(12) != 0 {
                        add(text(1_700_002_108).to_owned());
                    }
                    if raw(13) != 0 {
                        add(text(1_700_002_109).to_owned());
                    }
                }
            }
        }
        35 => {
            for (index, point) in [(0, 7005), (2, 7006)] {
                if percent(index) != 0 || integer(index + 4) != 0 {
                    add(put(
                        1608,
                        &[
                            ("point_name", text(point)),
                            ("value", &signed(f64::from(percent(index)), false)),
                            ("add", &signed(f64::from(integer(index + 4)), false)),
                        ],
                    ));
                }
            }
        }
        36..=39 => {
            let toward_other = matches!(effect, 36 | 38);
            let number = |i| {
                if toward_other {
                    format!("{:.1}", ((pair(i) as f32 * 10.0).trunc() / 10.0))
                } else {
                    integer(i).to_string()
                }
            };
            let prefix =
                if toward_other { format!("{} ,", value_text(7090, attribute(raw(18)))) } else { String::new() };
            let middle = if toward_other { format!("{} ", text(1696)) } else { String::new() };
            add(format!(
                "{prefix}{} {middle}{} {}",
                value_text(1670, &number(6)),
                value_text(1660, &number(4)),
                value_text(1661, state_name(raw(0)))
            ));
        }
        43 => {
            if integer(6) != 0 {
                add(value(1625, integer(6)));
            }
            if raw(9) != 0 {
                add(value(1577, raw(9)));
            }
            for (index, label) in [(2, 1611), (0, 1610), (4, 1612)] {
                if percent(index) != 0 {
                    add(put(1626, &[("damage_type", text(label)), ("value", &percent(index).to_string())]));
                }
            }
        }
        44 => add(put(7166, &[("value", &signed(pair(0), false)), ("probability", &integer(6).to_string())])),
        46 | 3031 => {
            for (index, label) in [(0, 1610), (2, 1611), (4, 1612)] {
                let amount = percent(index);
                if amount != 0 {
                    add(put(
                        if amount < 0 { 1699 } else { 1609 },
                        &[
                            ("damage_type", text(label)),
                            ("value", &amount.saturating_abs().to_string()),
                            ("probability", &raw(6).to_string()),
                        ],
                    ));
                }
            }
            if effect == 3031 {
                for index in 17..20 {
                    add(value_text(8060, descent(raw(index))));
                }
                add(value_text(
                    8078,
                    &format!("{}%", integer(10).saturating_add(integer(12)).saturating_add(integer(14))),
                ));
            }
        }
        49 if percent(0) != 0 => add(value(1613, percent(0))),
        61 => {
            for (index, point) in [(0, 7005), (2, 7006), (4, 7007)] {
                let amount = pair(index) / 20.0;
                if amount != 0.0 {
                    add(put(7167, &[("point_name", text(point)), ("value", &signed(amount, false))]));
                }
            }
        }
        64 => {
            let lines: Vec<_> = [(0, 40), (3, 42)]
                .into_iter()
                .filter(|(i, _)| percent(*i) > 0)
                .map(|(i, label)| put(8110, &[("db_text", text(label)), ("value", &percent(i).to_string())]))
                .collect();
            if !lines.is_empty() {
                add(format!("<size:10><#ffffcc>{}<br><size:4><br><size:10><#ffffff>", lines.join("<br>")));
            }
        }
        73 if percent(2) != 0 => add(value(1574, percent(2))),
        74 => {
            add(text(8084).to_owned());
            for (index, label) in [(0, 8085), (2, 8080), (6, 8086)] {
                if percent(index) != 0 {
                    add(put(8091, &[("value", text(label)), ("probability", &percent(index).to_string())]));
                }
            }
            if percent(12) != 0 {
                add(put(8087, &[("dmg_attri", attribute(raw(14))), ("probability", &percent(12).to_string())]));
            }
            if integer(10) != 0 {
                add(put(8088, &[("db_text", text(40)), ("probability", &integer(10).to_string())]));
            }
            if matches!(raw(19), 1 | 2) {
                add(text(8088 + raw(19)).to_owned());
            }
        }
        81 => {
            let names = [state_name(raw(0)), state_name(raw(3))].join(" / ");
            add(put(7168, &[("state_name", &names)]));
        }
        82 => {
            let command = if raw(0) != 0 {
                text(7191).to_owned()
            } else {
                [(1, 7188), (2, 7189), (3, 7190)]
                    .into_iter()
                    .filter(|(i, _)| raw(*i) != 0)
                    .map(|(_, id)| text(id))
                    .collect::<Vec<_>>()
                    .join(" / ")
            };
            add(put(7169, &[("command_name", &command)]));
        }
        83 if integer(0) != 0 => add(value(1614, integer(0))),
        84 => {
            for i in 2..11 {
                let id = raw(i);
                if id == 0 {
                    break;
                }
                let name = state_name(id);
                if !name.is_empty() {
                    add(put(1_700_002_105, &[("name", name), ("value", &integer(0).to_string())]));
                }
            }
        }
        86 if pair(0) != 0.0 => add(put(7027, &[("aggro_point", &signed(pair(0) * 100.0, true))])),
        87 => {
            for i in 0..12 {
                if raw(i) > 0 {
                    add(value_text(1616, skill_name(raw(i))));
                }
            }
        }
        88 if raw(0) != 0 => {
            if integer(8) != 0 {
                add(value(1625, integer(8)));
            }
            if raw(1) != 0 {
                add(value_text(1628, &markup::game_time(p, raw(1) as f32)));
            }
            if integer(2) != 0 {
                add(value(1565, integer(2)));
            }
            if raw(4) != 0 {
                add(value(1552, raw(4)));
            }
        }
        91 => add(value_text(7170, &signed(pair(0), false))),
        92 | 93 => {
            if pair(0) != 0.0 {
                add(stat(7108, pair(0) * 100.0, true));
            }
            if effect == 93 && pair(2) != 0.0 {
                add(stat(7109, pair(2) * 100.0, false));
            }
            if effect == 92 && (values[3] != 0.0 || values[4] != 0.0) {
                add(put(
                    7153,
                    &[
                        ("bitset_text", text(7117)),
                        (
                            "value",
                            &format!(
                                "({} × {} + {})%",
                                decimal(values[3] * f64::from(level), false),
                                text(7117),
                                decimal(values[4] * f64::from(level), false)
                            ),
                        ),
                    ],
                ));
            } else if effect == 93 && values[4] != 0.0 {
                add(stat(7117, values[4] * f64::from(level), false));
            }
            if values[7] != 0.0 {
                add(stat(77, values[7] * f64::from(level) * 100.0, true));
            }
            let aggro = if effect == 92 { pair(5) } else { values[6] * f64::from(level) };
            if aggro != 0.0 {
                add(put(7027, &[("aggro_point", &signed(aggro * 100.0, false))]));
            }
        }
        94 => add(chance(7171, integer(6))),
        95 => add(chance(7172, percent(6))),
        104 => {
            for (index, label) in [(1, 1_700_002_116), (2, 1_700_002_117), (4, 1_700_002_121), (5, 1_700_002_120)] {
                if raw(index) != 0 {
                    add(text(label).to_owned());
                }
            }
            if matches!(raw(3), 1 | 3) {
                add(text(1_700_002_118).to_owned());
            }
            if matches!(raw(3), 2 | 3) {
                add(text(1_700_002_119).to_owned());
            }
            for i in [6, 9] {
                add(bitset_line(p, values[i] as u32, pair(i + 1), true, false, false));
            }
        }
        109 => {
            for (index, label) in [(0, 1574), (2, 1575), (4, 1576)] {
                if percent(index) != 0 {
                    add(value(label, percent(index)));
                }
            }
        }
        111 if integer(0) != 0 => add(put(1618, &[("radius", &integer(0).to_string())])),
        112 if values[4] != 0.0 && level != 0 => add(modifier(1_700_002_103, values[4] * f64::from(level))),
        114 => {
            if pair(0) != 0.0 {
                add(value_text(1_700_002_110, &decimal(pair(0), false)));
            }
            if raw(2) == 0 {
                add(text(1_700_002_118).to_owned());
                add(text(1_700_002_119).to_owned());
            }
            for (index, label) in [(4, 1_700_002_111), (6, 1_700_002_112)] {
                if pair(index) != 0.0 {
                    add(modifier(label, pair(index) * 100.0));
                }
            }
        }
        200 if raw(0) != 0 => add(value(1619, raw(0))),
        201 => {
            for (index, label, fallback) in [
                (2, 1_700_002_100, "Character EXP and JP #@value@#%"),
                (0, 1_700_002_101, "Drop rate #@value@#%"),
                (4, 1_700_002_102, "Summon EXP #@value@#%"),
            ] {
                if pair(index) != 0.0 {
                    add(p.value_line((label, fallback), &decimal(pair(index) * 100.0, true)));
                }
            }
        }
        203 => {
            for i in (0..15).step_by(3) {
                let id = raw(i);
                if id > 0 && integer(i + 1) != 0 {
                    let name = skill_name(id);
                    if !name.is_empty() {
                        add(put(
                            1_700_002_106,
                            &[("name", name), ("value", &decimal(f64::from(integer(i + 1)), true))],
                        ));
                    }
                }
            }
            if raw(15) & 8 != 0 && integer(16) != 0 {
                add(put(
                    1_700_002_106,
                    &[("name", state_name(fields.skill_id)), ("value", &decimal(f64::from(integer(16)), true))],
                ));
            }
        }
        2001 => {
            for i in (0..18).step_by(3) {
                if raw(i) > 0 && pair(i + 1) != 0.0 {
                    let name = state_name(raw(i));
                    if !name.is_empty() {
                        add(put(1_700_002_104, &[("name", name), ("value", &decimal(pair(i + 1) * 100.0, true))]));
                    }
                }
            }
        }
        0 => match fields.skill_id {
            2051 if pair(0) != 0.0 => add(modifier(1_700_002_122, pair(0) * 100.0)),
            1021 if pair(0) != 0.0 => add(stat(7118, pair(0), false)),
            id => {
                let lines: &[(usize, i32, bool)] = match id {
                    6016 | 201084 => &[(0, 7114, true)],
                    4503 => &[(0, 7112, true), (2, 7114, true)],
                    12671 => {
                        &[(0, 7108, true), (2, 7117, true), (4, 7110, true), (6, 7120, true), (8, 1_700_002_124, false)]
                    }
                    12672 => &[(0, 7114, true), (2, 7120, true), (4, 7108, true)],
                    12673 => &[(0, 7115, true), (2, 7113, true), (4, 1_700_002_111, false), (6, 1_700_002_124, false)],
                    163420 => &[(0, 7108, true), (2, 7112, true)],
                    _ => &[],
                };
                for &(i, label, is_stat) in lines {
                    let amount = pair(i) * 100.0;
                    if amount != 0.0 {
                        add(if is_stat { stat(label, amount, true) } else { modifier(label, amount) });
                    }
                }
                if id == 4503 {
                    add(value(1_700_002_123, 100));
                }
            }
        },
        3021 => {
            let range = match raw(7) {
                0 => 8073,
                1 => 8074,
                _ => 8075,
            };
            add(format!(
                "{},{}",
                put(8076, &[("value", attribute(raw(5))), ("range_type", text(range))]),
                put(8077, &[("probability", &integer(3).to_string()), ("value", &integer(0).to_string())])
            ));
            for i in 17..20 {
                add(value_text(8060, descent(raw(i))));
            }
            add(value_text(8078, &format!("{}%", integer(9).saturating_add(integer(11)).saturating_add(integer(13)))));
        }
        3062 => {
            for (i, label) in [(10, 6370), (11, 8079), (12, 8080), (13, 8081)] {
                if raw(i) > 0 {
                    add(value_text(8082, text(label)));
                }
            }
            let attack = match raw(4) {
                0 => text(7108).to_owned(),
                1 => text(7109).to_owned(),
                99 => format!("{} + {}", text(7108), text(7109)),
                _ => String::new(),
            };
            add(put(
                8083,
                &[("attack_type", &attack), ("probability", &percent(0).to_string()), ("dmg_attri", attribute(raw(7)))],
            ));
        }
        3071 => {
            for (element, ratio, flat, first, second) in [(0, 1, 3, 12, 13), (6, 7, 10, 14, 15)] {
                let names = [mask_names(p, values[first] as u32, false), mask_names(p, values[second] as u32, true)]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(", ");
                for (i, amplify) in [(ratio, true), (flat, false)] {
                    if pair(i) != 0.0 {
                        let amount = if amplify { format!("{:.0}%", pair(i) * 100.0) } else { integer(i).to_string() };
                        add(put(
                            8118,
                            &[("bitset_name", &names), ("probability", &amount), ("value", attribute(raw(element)))],
                        ));
                    }
                }
            }
        }
        3072 => {
            for (i, second) in [(0, false), (3, true), (6, false), (9, true)] {
                let names = mask_names(p, values[i] as u32, second);
                if !names.is_empty() {
                    add(put(8066, &[("bitset_name", &names), ("value", &format!("{:.0}%", pair(i + 1) * 100.0))]));
                }
            }
            add(text(8093).to_owned());
        }
        3111 => {
            if raw(0) != 0 {
                add(value(8030, raw(0)));
            }
            if values[1] != 0.0 {
                add(value_text(8030, &format!("{}%", (values[1] * 100.0) as i32)));
            }
            if raw(2) != 0 {
                add(value_text(8031, &value(1569, raw(2))));
            }
            if values[3] != 0.0 {
                add(value_text(8031, &value(1574, (values[3] * 100.0) as i32)));
            }
        }
        3121 => add(put(8028, &[("time", &raw(0).to_string())])),
        3201 | 3311 => {
            for (i, label) in [(14, 7053), (15, 7054)] {
                if raw(i) > 0 {
                    add(value(label, raw(i)));
                }
            }
            if raw(18) >= 0 {
                add(put(8094, &[("db_text", text(8095)), ("value", &raw(18).to_string())]));
            }
            if raw(19) > 0 {
                add(put(8096, &[("db_text", text(42)), ("probability", &raw(19).to_string())]));
            }
            if raw(0) > 0 {
                add(format!(
                    "{}, {}",
                    text(if effect == 3311 { 8106 } else { 8097 }),
                    put(7066, &[("state", state_name(raw(0)))])
                ));
            }
            if raw(13) != 0 {
                add(put(8098, &[("db_text", text(42)), ("value", &raw(13).to_string())]));
            }
        }
        3202..=3211 => {
            let attack = match effect {
                3202..=3205 => 7091,
                3206 | 3207 => 7092,
                3208 | 3209 => 7093,
                _ => 7094,
            };
            let source = match effect {
                3202 | 3203 => 7099,
                3204 | 3205 => 7100,
                _ => 8027,
            };
            let person = match effect {
                3202 => 7095,
                3204 | 3206 | 3208 | 3210 => 7097,
                _ => 7096,
            };
            add(put(
                source,
                &[
                    ("attack_type", text(attack)),
                    ("probability", &integer(6).to_string()),
                    ("person", text(person)),
                    ("state", state_name(raw(0))),
                ],
            ));
        }
        3301 => add(text(8072).to_owned()),
        3321 => {
            add(put(8107, &[("db_text", text(42)), ("probability", &percent(0).to_string())]));
            add(put(8108, &[("db_text1", text(42)), ("db_text2", text(40)), ("probability", &percent(2).to_string())]));
        }
        _ => {}
    }
    lines
}

fn decimal(value: f64, sign: bool) -> String {
    let number = markup::compact_decimal(value, 2);
    if sign && value > 0.0 { format!("+{number}") } else { number }
}

fn weapon_label(class: i32) -> Option<i32> {
    Some(match class {
        95 => 7185,
        96 => 7186,
        98 => 7249,
        99 => 7187,
        101..=107 => 7173 + class - 101,
        108 => 7181,
        109 => 7180,
        110..=112 => 7182 + class - 110,
        113 => 7248,
        _ => return None,
    })
}
