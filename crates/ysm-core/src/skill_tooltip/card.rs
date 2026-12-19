use super::{Preview, effect_type, read};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Legacy,
    Damage,
    Heal,
    StateValue,
    StateControl,
}

#[derive(Clone, Copy)]
enum StateRule {
    Legacy,
    Value,
    Control,
    Capped,
    Debuff,
}

fn bonus(enhance: i32) -> i32 {
    [0, 3, 6, 10, 14, 19, 28, 38, 50, 64, 80][enhance.clamp(0, 10) as usize]
}

fn is_control(harmful: bool, effect: i32) -> bool {
    harmful && matches!(effect, 0 | 82 | 87)
}

fn kind(preview: &Preview<'_, '_>) -> Kind {
    // Shared client/server policy in mmo/SkillCardPower.h.
    const LEGACY: &[i32] = &[
        2041, 2060, 2061, 2070, 2071, 2082, 2332, 2623, 2638, 3103, 3181, 3201, 3616, 3622, 3751, 4211, 4901, 21103,
        31312, 31411, 41506, 62004, 62009, 62011, 62307, 63005, 63013, 63016, 63017, 63205, 63401, 63602, 63603, 63604,
        64407,
    ];
    let fields = preview.input.fields;
    if LEGACY.binary_search(&fields.skill_id).is_ok() {
        return Kind::Legacy;
    }
    match effect_type(fields) {
        101..=108
        | 111..=113
        | 117
        | 121
        | 122
        | 125
        | 131
        | 132
        | 151
        | 152
        | 30001..=30020
        | 30030
        | 32061
        | 32141
        | 32251
        | 201..=206
        | 211..=214
        | 221
        | 231..=235
        | 239..=241
        | 261..=263
        | 265
        | 267..=269
        | 271..=273
        | 32021
        | 32062
        | 237
        | 1001
        | 381..=384 => Kind::Damage,
        353 | 501 | 508 | 521 | 32063 | 505 | 507 | 511 | 512 | 32261 => Kind::Heal,
        301 | 302 | 304 | 307 | 311 | 313 | 314 | 605 | 701 | 702 => {
            let id = read(fields, "state_id") as i32;
            let Some(state) = (preview.resources.states)(id) else { return Kind::Legacy };
            let effect = effect_type(state.fields);
            let harmful = read(state.fields, "is_harmful") != 0.0;
            if is_control(harmful, effect) {
                Kind::StateControl
            } else if effect == 88 {
                Kind::Legacy
            } else {
                Kind::StateValue
            }
        }
        _ => Kind::Legacy,
    }
}

fn state_rule(preview: &Preview<'_, '_>) -> StateRule {
    let id = read(preview.input.fields, "state_id") as i32;
    let Some(state) = (preview.resources.states)(id) else { return StateRule::Legacy };
    let effect = effect_type(state.fields);
    let harmful = read(state.fields, "is_harmful") != 0.0;
    let stack = read(state.fields, "reiteration_count") >= 2.0;
    if kind(preview) == Kind::Legacy || effect == 88 || stack {
        StateRule::Legacy
    } else if is_control(harmful, effect) {
        StateRule::Control
    } else if matches!(effect, 21 | 46 | 47 | 49 | 86 | 3031 | 3111 | 3301) {
        StateRule::Capped
    } else if harmful && read(state.fields, "base_effect_id") == 0.0 {
        StateRule::Debuff
    } else {
        StateRule::Value
    }
}

pub(super) fn formula_enhance(preview: &Preview<'_, '_>) -> i32 {
    if matches!(kind(preview), Kind::Damage | Kind::Heal) { 0 } else { preview.enhance() }
}

pub(super) fn label(preview: &Preview<'_, '_>) -> String {
    let enhance = preview.enhance();
    let bonus = bonus(enhance);
    if bonus == 0 {
        return String::new();
    }
    let (id, fallback, value) = match kind(preview) {
        Kind::Damage => {
            (1_700_016_001, "Skill card +#@level@#: skill damage +#@value@#% (against players +#@pvp@#%)", bonus)
        }
        Kind::Heal => (1_700_016_002, "Skill card +#@level@#: healing +#@value@#%", bonus),
        Kind::StateValue => (1_700_016_003, "Skill card +#@level@#: effect strength +#@value@#%", bonus),
        Kind::StateControl => {
            (1_700_016_004, "Skill card +#@level@#: control duration +#@value@#% (max +#@cap@# s)", bonus / 2)
        }
        Kind::Legacy => return String::new(),
    };
    let text = preview.formatted(
        id,
        fallback,
        &[
            ("level", &enhance.to_string()),
            ("value", &value.to_string()),
            ("pvp", &(bonus * 60 / 100).to_string()),
            ("cap", "1.5"),
        ],
    );
    format!("<#17f39c>{text}<#ffffff>")
}

pub(super) fn duration_bonus(preview: &Preview<'_, '_>, duration: f32) -> f32 {
    let legacy = read(preview.input.fields, "state_second_per_enhance") as f32 * preview.enhance() as f32;
    if duration <= 0.0 || !matches!(state_rule(preview), StateRule::Control) {
        return legacy;
    }
    let curve = (duration * bonus(preview.enhance()) as f32 * 0.5).trunc().min(150.0) / 100.0;
    curve.max(legacy)
}

pub(super) fn state_level(preview: &Preview<'_, '_>, level: i32) -> i32 {
    let fields = preview.input.fields;
    let base = read(fields, "state_level_base") as i32;
    let skill_bonus = (read(fields, "state_level_per_skl") as f32 * level as f32) as i32;
    let enhance = preview.enhance();
    let level = base.saturating_add(skill_bonus);
    let legacy = level.saturating_add((read(fields, "state_level_per_enhance") as f32 * enhance as f32) as i32);
    let bonus = bonus(enhance);
    let scaled = |percent| ((i64::from(level) * i64::from(100 + percent) + 50) / 100) as i32;
    match state_rule(preview) {
        StateRule::Legacy | StateRule::Control => legacy,
        StateRule::Value => scaled(bonus).max(legacy),
        rule @ (StateRule::Capped | StateRule::Debuff) => {
            let id = read(fields, "state_id") as i32;
            let Some(state) = (preview.resources.states)(id) else { return legacy };
            let effect = effect_type(state.fields);
            let values = |index| read(state.fields, &format!("value_{index}"));
            let mut result = if matches!(rule, StateRule::Debuff) { scaled(bonus / 2) } else { scaled(bonus) };
            if matches!(rule, StateRule::Capped) {
                let limit = if matches!(effect, 21 | 3301) { 100.0 } else { 1.0 };
                let pairs = if matches!(effect, 46 | 3031) { 6 } else { 2 };
                for index in (0..pairs).step_by(2) {
                    let (base, per) = (values(index), values(index + 1).abs());
                    if per > 0.0 {
                        let max = ((limit - base.abs()).max(0.0) / (per + 1e-9)) as i32;
                        result = result.min(max.max(level));
                    }
                }
            } else if effect == 2 {
                for index in (0..18).step_by(3) {
                    if values(index) != 0.0 && values(index + 2) < 0.0 {
                        let max = ((0.9 + values(index + 1)) / -values(index + 2) + 1e-9) as i32;
                        result = result.min(max.max(level));
                    }
                }
            }
            result.max(legacy)
        }
    }
}
