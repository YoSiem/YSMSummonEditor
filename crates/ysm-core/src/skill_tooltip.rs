//! Reconstructs a skill tooltip from the same resources read by SFrame.

use std::cell::RefCell;

use rust_decimal::prelude::ToPrimitive;

use crate::value::{FieldValue, SkillRecord};

mod card;
mod formula;
mod markup;
mod state;

use formula::Value;
use markup::{game_time, replace_tokens};

pub const FORMULA_OFFSET: i32 = 2_000_000_000;

#[rustfmt::skip]
pub const TOOLTIP_STRING_IDS: &[i32] = &[
    1, 2, 3, 40, 42, 77, 1552, 1565, 1569, 1574, 1575, 1576, 1577, 1606, 1607, 1608, 1609, 1610, 1611, 1612,
    1613, 1614, 1616, 1618, 1619, 1620, 1621, 1622, 1623, 1625, 1626, 1628, 1660, 1661, 1670, 1696, 1699, 1735,
    1736, 1737, 1738, 1739, 1740, 1741, 1742, 1743, 1744, 1745, 1746, 1747, 1748, 1749, 1750, 1751, 1752, 1753,
    1754, 2057, 6370, 6449, 6450, 6451, 6452, 6453, 6454, 6455, 6509, 6510, 6511, 6512, 6513, 6514, 6515, 6516,
    6517, 6518, 7001, 7005, 7006, 7007, 7023, 7024, 7025, 7026, 7027, 7035, 7036, 7053, 7054, 7066, 7082, 7083,
    7084, 7085, 7086, 7087, 7088, 7089, 7090, 7091, 7092, 7093, 7094, 7095, 7096, 7097, 7099, 7100, 7101, 7102,
    7103, 7104, 7105, 7106, 7107, 7108, 7109, 7110, 7111, 7112, 7113, 7114, 7115, 7116, 7117, 7118, 7119, 7120,
    7121, 7122, 7123, 7124, 7125, 7126, 7127, 7128, 7129, 7130, 7131, 7132, 7133, 7134, 7135, 7136, 7137, 7138,
    7139, 7140, 7141, 7142, 7143, 7144, 7145, 7146, 7147, 7148, 7149, 7150, 7151, 7152, 7153, 7155, 7156, 7157,
    7158, 7159, 7160, 7162, 7163, 7164, 7166, 7167, 7168, 7169, 7170, 7171, 7172, 7173, 7174, 7175, 7176, 7177,
    7178, 7179, 7180, 7181, 7182, 7183, 7184, 7185, 7186, 7187, 7188, 7189, 7190, 7191, 7248, 7249, 7520, 8026,
    8027, 8028, 8030, 8031, 8034, 8059, 8060, 8066, 8072, 8073, 8074, 8075, 8076, 8077, 8078, 8079, 8080, 8081,
    8082, 8083, 8084, 8085, 8086, 8087, 8088, 8089, 8090, 8091, 8093, 8094, 8095, 8096, 8097, 8098, 8106, 8107,
    8108, 8110, 8118, 9501, 9778, 9779, 9780, 9781, 9782, 1_700_002_001, 1_700_002_002, 1_700_002_003,
    1_700_002_004, 1_700_002_005, 1_700_002_006, 1_700_002_007, 1_700_002_008, 1_700_002_009, 1_700_002_010,
    1_700_002_011, 1_700_002_012, 1_700_002_013, 1_700_002_014, 1_700_002_015, 1_700_002_016, 1_700_002_017,
    1_700_002_018, 1_700_002_019, 1_700_002_100, 1_700_002_101, 1_700_002_102, 1_700_002_103, 1_700_002_104,
    1_700_002_105, 1_700_002_106, 1_700_002_107, 1_700_002_108, 1_700_002_109, 1_700_002_110, 1_700_002_111,
    1_700_002_112, 1_700_002_113, 1_700_002_114, 1_700_002_115, 1_700_002_116, 1_700_002_117, 1_700_002_118,
    1_700_002_119, 1_700_002_120, 1_700_002_121, 1_700_002_122, 1_700_002_123, 1_700_002_124, 1_700_016_001,
    1_700_016_002, 1_700_016_003, 1_700_016_004, 1_700_016_006,
];

pub struct SkillTooltipInput<'a> {
    pub name: &'a str,
    pub template: &'a str,
    pub fields: &'a SkillRecord,
    pub level: i32,
    pub enhance: i32,
    pub physical_attack: f64,
    pub magic_attack: f64,
    pub max_mp: i32,
    pub current_mp: i32,
    pub detail: bool,
    pub next_level: bool,
}

pub struct StateTooltipInput<'a> {
    pub name: &'a str,
    pub template: &'a str,
    pub fields: &'a SkillRecord,
    pub level: i32,
    pub physical_attack: f64,
    pub magic_attack: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TooltipResourceKind {
    State,
    Skill,
    Item,
}

pub struct SkillTooltipResources<'a> {
    pub strings: &'a dyn Fn(i32) -> Option<&'a str>,
    pub states: &'a dyn Fn(i32) -> Option<SkillTooltipState<'a>>,
    pub item_name: Option<&'a str>,
    pub enchant_skill: Option<&'a SkillRecord>,
    pub name_id: Option<&'a dyn Fn(TooltipResourceKind, i32) -> Option<i32>>,
}

#[derive(Clone, Copy)]
pub struct SkillTooltipState<'a> {
    pub name: &'a str,
    pub fields: &'a SkillRecord,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TooltipMissingInput {
    String(i32),
    State(i32),
    EnchantSkill(i32),
    ResourceName(TooltipResourceKind, i32),
    MalformedFormula(i32),
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SkillTooltipView {
    pub markup: String,
    pub missing_inputs: Vec<TooltipMissingInput>,
}

pub fn build_skill_tooltip(input: SkillTooltipInput<'_>, resources: SkillTooltipResources<'_>) -> SkillTooltipView {
    let preview = Preview { input, resources, missing: RefCell::new(Vec::new()) };
    let level = preview.input.level.clamp(1, 255);
    let template = preview.input.template;
    let auto = markup::auto_body(template);
    let template = auto.map_or_else(|| template.to_owned(), |description| preview.auto_header(level, description));
    let mut markup = preview.compose(&template, level, preview.input.detail);
    if preview.input.detail {
        let card = card::label(&preview);
        if !card.is_empty() {
            markup.push_str("<br>");
            markup.push_str(&card);
            markup.push_str("<br>");
        }
        if preview.input.next_level && level < 255 {
            let next = preview.compose("", level + 1, true);
            let costs = if auto.is_some() { preview.next_costs(level) } else { String::new() };
            if !next.is_empty() || !costs.is_empty() {
                markup.push_str("<br>");
                markup.push_str(preview.string(1623, "<#ffeab1>[Next Level Effect]<#ffffff>"));
                markup.push_str("<br>");
                markup.push_str(&costs);
                markup.push_str("<br>");
                markup.push_str(&next);
            }
        }
    }
    preview.finish(&markup)
}

/// State window preview before the player has a live remaining duration to display.
pub fn build_state_tooltip(input: StateTooltipInput<'_>, resources: SkillTooltipResources<'_>) -> SkillTooltipView {
    let preview = Preview {
        input: SkillTooltipInput {
            name: input.name,
            template: input.template,
            fields: input.fields,
            level: input.level,
            enhance: 0,
            physical_attack: input.physical_attack,
            magic_attack: input.magic_attack,
            max_mp: 0,
            current_mp: 0,
            detail: true,
            next_level: false,
        },
        resources,
        missing: RefCell::new(Vec::new()),
    };
    let description = if input.template.is_empty() { input.name } else { input.template };
    let description = replace_tokens(description, &markup::element_token_owned);
    let lines = state::detail(&preview, input.fields, input.level);
    preview.finish(&format!("<size:12>{description}<BR><size:10>{lines}"))
}

pub fn skill_applied_state_level(input: SkillTooltipInput<'_>, resources: SkillTooltipResources<'_>) -> i32 {
    let level = input.level;
    card::state_level(&Preview { input, resources, missing: RefCell::new(Vec::new()) }, level)
}

pub fn formula_string_ids(formula: &str) -> Vec<i32> {
    formula::string_ids(formula)
}

pub fn skill_tooltip_state_ids(fields: &SkillRecord) -> Vec<i32> {
    state::skill_states(fields).into_iter().map(|(id, _)| id).collect()
}

pub fn state_tooltip_reference_id(fields: &SkillRecord) -> Option<i32> {
    let id = read(fields, "value_0") as i32;
    (effect_type(fields) == 88 && id > 0).then_some(id)
}

struct Preview<'a, 'b> {
    input: SkillTooltipInput<'a>,
    resources: SkillTooltipResources<'b>,
    missing: RefCell<Vec<TooltipMissingInput>>,
}

impl Preview<'_, '_> {
    fn finish(self, text: &str) -> SkillTooltipView {
        let markup = markup::resolve_inline_strings(text, &|id| (self.resources.strings)(id), &|id| {
            self.mark_missing(TooltipMissingInput::String(id));
        });
        SkillTooltipView { markup: markup::collapse_breaks(&markup), missing_inputs: self.missing.into_inner() }
    }

    fn mark_missing(&self, missing: TooltipMissingInput) {
        let mut all = self.missing.borrow_mut();
        if !all.contains(&missing) {
            all.push(missing);
        }
    }

    fn string<'a>(&'a self, id: i32, fallback: &'a str) -> &'a str {
        if id <= 0 {
            return fallback;
        }
        (self.resources.strings)(id).unwrap_or_else(|| {
            self.mark_missing(TooltipMissingInput::String(id));
            fallback
        })
    }

    fn resource_name_id(&self, kind: TooltipResourceKind, id: i32) -> Option<i32> {
        let own = match kind {
            TooltipResourceKind::State => (self.resources.states)(id).map(|s| read(s.fields, "text_id") as i32),
            TooltipResourceKind::Skill if self.input.fields.skill_id == id => {
                Some(read(self.input.fields, "text_id") as i32)
            }
            TooltipResourceKind::Skill => {
                self.resources.enchant_skill.filter(|f| f.skill_id == id).map(|f| read(f, "text_id") as i32)
            }
            TooltipResourceKind::Item => None,
        };
        self.resources.name_id.and_then(|lookup| lookup(kind, id)).or(own).or_else(|| {
            if id > 0 {
                self.mark_missing(TooltipMissingInput::ResourceName(kind, id));
            }
            None
        })
    }

    fn state(&self, id: i32) -> Option<SkillTooltipState<'_>> {
        (self.resources.states)(id).or_else(|| {
            self.mark_missing(TooltipMissingInput::State(id));
            None
        })
    }

    fn formatted(&self, id: i32, fallback: &str, values: &[(&str, &str)]) -> String {
        replace_tokens(self.string(id, fallback), &|token| {
            values.iter().find_map(|(key, value)| token.eq_ignore_ascii_case(key).then(|| (*value).to_owned()))
        })
    }

    fn active(&self) -> bool {
        // The RDB loader maps the SQL column is_passive to is_active.
        read(self.input.fields, "is_passive") != 0.0
    }

    fn enhance(&self) -> i32 {
        if self.active() { self.input.enhance.max(0) } else { 0 }
    }

    fn compose(&self, template: &str, level: i32, detail: bool) -> String {
        let fields = self.input.fields;
        let cast = delay(fields, "delay_cast", "delay_cast_per_skl", level);
        let cooldown = delay(fields, "delay_cooltime", "delay_cooltime_per_skl", level);
        let aggro = (read(fields, "hate_basic") as f32 + read(fields, "hate_per_skl") as f32 * level as f32) as i32;
        let critical = scaled(fields, "critical_bonus", "critical_bonus_per_skl", level) as i32;
        let enhance = self.enhance();
        let improve = |column: &str| read(fields, column) as f32 * enhance as f32;
        let time = |seconds| game_time(self, seconds);
        let nonzero =
            |value: i32, transform: fn(i32) -> String| if value == 0 { String::new() } else { transform(value) };
        let time_bonus =
            |seconds, factor| if factor == 0.0 { String::new() } else { format!("({})", time(seconds * factor)) };
        let mut tooltip = template.to_owned();
        if detail {
            tooltip.push_str("#@skill_pattern_ability@##@skill_grant_ability@##@skill_passive_ability@#");
        }
        let fx = if tooltip.contains("skill_pattern_ability") { self.effects(level) } else { String::new() };
        let granted = if tooltip.contains("skill_grant_ability") { state::granted(self, level) } else { String::new() };
        let passive =
            if tooltip.contains("skill_passive_ability") { state::passive(self, level) } else { String::new() };
        replace_tokens(&tooltip, &|token| {
            Some(match token {
                "level" => level.to_string(),
                "attribute_icon" => element_icon(read(fields, "elemental") as i32).to_owned(),
                "use_hp" => (scaled(fields, "cost_hp", "cost_hp_per_skl", level) as i32).to_string(),
                "mp" => (scaled(fields, "cost_mp", "cost_mp_per_skl", level) as i32).to_string(),
                "aggro" => aggro.to_string(),
                "type" if aggro == 0 => {
                    // The localized resources define the actual text (including legacy naming).
                    if matches!(effect_type(fields), 501..=503 | 505..=507 | 511 | 512) {
                        self.string(7035, "Recovers")
                    } else {
                        self.string(7036, "Damages")
                    }
                    .to_owned()
                }
                "critical_percentage" => nonzero(critical, |value| value.to_string()),
                "casting_time" if cast > 0.0 => format!(" {}", time(cast)),
                "cooltime" => format!("{} {}", self.string(77, "Cool Time"), time(cooldown)),
                "skill_enhance" if enhance > 0 => format!("+{enhance} "),
                "decrease_mp" => nonzero(improve("cost_mp_per_enhance") as i32, |v| format!("({v})")),
                "decrease_casting_time" => time_bonus(cast, improve("delay_cast_mode_per_enhance")),
                "decrease_cooltime" => time_bonus(
                    (read(fields, "delay_cooltime") * 100.0) as i32 as f32 / 100.0,
                    improve("delay_cooltime_mode_per_enhance"),
                ),
                "add_hit" => nonzero(improve("hit_bonus_per_enhance") as i32, |v| format!("(+{v})")),
                "add_aggro" => nonzero(improve("hate_per_enhance") as i32, |v| format!("(+{v})")),
                "skill_pattern_ability" => fx.clone(),
                "skill_grant_ability" => granted.clone(),
                "skill_passive_ability" if !passive.is_empty() => format!("<br>{passive}"),
                token => return markup::element_token(token).map(str::to_owned),
            })
        })
    }

    fn effects(&self, level: i32) -> String {
        let mut result = self.formula(self.input.fields, level, None);
        let id = read(self.input.fields, "skill_enchant_link_id") as i32;
        if id > 0 {
            if let Some(other) = self.resources.enchant_skill.filter(|f| f.skill_id == id) {
                result.push_str(&self.formula(other, level, Some(other)));
            } else {
                self.mark_missing(TooltipMissingInput::EnchantSkill(id));
            }
        }
        result
    }

    fn formula(&self, subject: &SkillRecord, level: i32, linked: Option<&SkillRecord>) -> String {
        let effect = effect_type(subject);
        let Some(id) = FORMULA_OFFSET.checked_add(effect) else { return String::new() };
        // Nonexistent formulas are valid for effects whose client tooltip only has static text.
        let Some(source) = (self.resources.strings)(id) else { return String::new() };
        let context = EffectContext { preview: self, level, linked, enhance: card::formula_enhance(self) };
        match formula::render(source, &context) {
            Some(text) if !text.is_empty() => format!("<br>{text}"),
            Some(_) => String::new(),
            None => {
                self.mark_missing(TooltipMissingInput::MalformedFormula(effect));
                String::new()
            }
        }
    }
}

struct EffectContext<'a, 'b, 'c> {
    preview: &'a Preview<'b, 'c>,
    level: i32,
    linked: Option<&'a SkillRecord>,
    enhance: i32,
}

impl formula::Context for EffectContext<'_, '_, '_> {
    fn variable(&self, name: &str) -> Option<Value> {
        let fields = self.preview.input.fields;
        let name = name.to_ascii_lowercase();
        let level = self.level;
        Some(Value::Number(match name.as_str() {
            "slv" => {
                if self.linked.is_some() {
                    1.0
                } else {
                    level as f32
                }
            }
            "ep" => self.enhance as f32,
            "att" => self.preview.input.physical_attack as f32,
            "mag" => self.preview.input.magic_attack as f32,
            "cooltime" => read(fields, "delay_cooltime") as f32,
            "sv.ca.basehp" => read(fields, "cost_hp") as f32,
            "sv.ca.slvhp" => read(fields, "cost_hp_per_skl") as f32,
            "mp" => scaled(fields, "cost_mp", "cost_mp_per_skl", level) as f32,
            "castingdelay" => delay(fields, "delay_cast", "delay_cast_per_skl", level),
            "maxmp" => self.preview.input.max_mp as f32,
            "curmp" => self.preview.input.current_mp as f32,
            name if name.starts_with("fx.v") => {
                let index = name[4..].parse::<usize>().ok()?;
                if !(1..=20).contains(&index) {
                    return None;
                }
                let col = format!("var{index}");
                let value = read(fields, &col) as f32;
                self.linked.map_or(value, |linked| level as f32 * value + read(linked, &col) as f32)
            }
            _ => return None,
        }))
    }

    fn string(&self, id: i32) -> Value {
        Value::Text(self.preview.string(id, "").to_owned())
    }

    fn function(&self, name: &str, id: i32) -> Option<Value> {
        use TooltipResourceKind::{Item, Skill, State};
        let text = match name {
            "tenacitydb.nameid" | "skilldb.nameid" | "itemdb.nameid" | "itemdb.item" => {
                let kind = match name {
                    "tenacitydb.nameid" => State,
                    "skilldb.nameid" => Skill,
                    _ => Item,
                };
                let name_id = self.preview.resource_name_id(kind, id).unwrap_or_default();
                return Some(Value::Integer(if name == "itemdb.item" { i32::from(name_id > 0) } else { name_id }));
            }
            "racename" if id == 8 => self.preview.string(8034, "All races").to_owned(),
            "racename" => [(1, 3), (2, 2), (4, 1)]
                .into_iter()
                .filter(|(bit, _)| id & bit != 0)
                .map(|(_, code)| self.preview.string(code, ""))
                .collect(),
            "attributename" => self
                .preview
                .string(
                    match id {
                        99 => 7089,
                        0..=6 => 7082 + id,
                        _ => 7082,
                    },
                    "",
                )
                .to_owned(),
            "descentname" => self
                .preview
                .string(
                    match id {
                        99 => 8059,
                        0..=9 => 6509 + id,
                        _ => 6509,
                    },
                    "",
                )
                .to_owned(),
            "bitsetname_a" => state::mask_names(self.preview, id as u32, false),
            "bitsetname_b" => state::mask_names(self.preview, id as u32, true),
            _ => return None,
        };
        Some(Value::Named(id, text))
    }
}

fn element_icon(element: i32) -> &'static str {
    match element {
        0 => "<icon:0>",
        1 => "<icon:1>",
        2 => "<icon:2>",
        3 => "<icon:3>",
        4 => "<icon:4>",
        5 => "<icon:5>",
        6 => "<icon:6>",
        _ => "",
    }
}

fn read(fields: &SkillRecord, column: &str) -> f64 {
    fields.field(column).map_or(0.0, |field| match &field.value {
        FieldValue::Bool(value) => f64::from(u8::from(*value)),
        FieldValue::U8(value) => f64::from(*value),
        FieldValue::I16(value) => f64::from(*value),
        FieldValue::I32(value) => f64::from(*value),
        FieldValue::I64(value) => *value as f64,
        FieldValue::F32(value) => f64::from(*value),
        FieldValue::F64(value) => *value,
        FieldValue::Decimal(value) => value.to_f64().unwrap_or(0.0),
        FieldValue::Text(value) => value.parse().unwrap_or(0.0),
        _ => 0.0,
    })
}

fn scaled(fields: &SkillRecord, base: &str, per_level: &str, level: i32) -> f64 {
    read(fields, base) + read(fields, per_level) * f64::from(level)
}

fn delay(fields: &SkillRecord, base: &str, per_level: &str, level: i32) -> f32 {
    // SQL/RDB store seconds; the client multiplies each field by 100 at load time.
    let base = (read(fields, base) * 100.0).round();
    let per = (read(fields, per_level) * 100.0).round();
    ((base + per * f64::from(level)) / 100.0) as f32
}

fn effect_type(fields: &SkillRecord) -> i32 {
    read(fields, "effect_type") as i32
}

const MP: (i32, &str) = (1_700_002_007, "MP #@value@#");
const CAST: (i32, &str) = (1_700_002_013, "Cast time #@value@#");
const COOLDOWN: (i32, &str) = (1_700_002_015, "Cool Time #@value@#");

impl Preview<'_, '_> {
    fn value_line(&self, (id, fallback): (i32, &str), value: &str) -> String {
        self.formatted(id, fallback, &[("value", value)])
    }

    fn auto_header(&self, level: i32, description: &str) -> String {
        let fields = self.input.fields;
        let has = |column: &str| read(fields, column) != 0.0;
        let passive = !self.active();
        let toggle = has("is_toggle");
        let (label, fallback) = if passive {
            (1_700_002_001, "Passive")
        } else if toggle {
            (1_700_002_002, "Toggle")
        } else if has("is_harmful") {
            // SkillResource column 8 is loaded into SFrame's is_spell_act flag.
            if has("is_physical_act") { (1_700_002_004, "Magic attack") } else { (1_700_002_003, "Physical attack") }
        } else if has("uf_self")
            && !["uf_party", "uf_guild", "uf_neutral", "uf_purple", "uf_enemy"].into_iter().any(has)
        {
            (1_700_002_006, "Self buff")
        } else {
            (1_700_002_005, "Buff")
        };
        let element = read(fields, "elemental") as i32;
        let name = markup::plain_name(self.input.name);
        let level_text = self.string(9501, "Lv");
        let type_text = self.string(label, fallback);
        let mut header = format!(
            "<b><size:13><#17f39c>#@skill_enhance@#<#ffffff>{name} {level_text}#@level@#</b><size:10><BR><#b4b4b4>#@attribute_icon@# {type_text}"
        );
        if (1..=6).contains(&element) {
            header.push_str(" · ");
            header.push_str(
                self.string(
                    6449 + element,
                    ["Fire", "Water", "Wind", "Earth", "Light", "Shade"][(element - 1) as usize],
                ),
            );
        }
        header.push_str("<#ffffff><BR><BR>");

        let mut costs = Vec::new();
        if !passive {
            let mp = scaled(fields, "cost_mp", "cost_mp_per_skl", level) as i32;
            if mp > 0 {
                costs.push(self.value_line(MP, &mp.to_string()) + " <#17f39c>#@decrease_mp@#<#ffffff>");
            }
            let hp = scaled(fields, "cost_hp", "cost_hp_per_skl", level) as i32;
            if hp > 0 {
                costs.push(self.value_line((1_700_002_008, "HP #@value@#"), &hp.to_string()));
            }
            for (base, per, label) in [
                ("cost_mp_per", "cost_mp_per_skl_per", (1_700_002_009, "MP #@value@#%")),
                ("cost_hp_per", "cost_hp_per_skl_per", (1_700_002_010, "HP #@value@#%")),
                ("cost_energy", "cost_energy_per_skl", (1_700_002_011, "Energy #@value@#")),
            ] {
                let value = scaled(fields, base, per, level);
                if value > 0.0 {
                    let number = if base == "cost_energy" {
                        (value as i32).to_string()
                    } else {
                        markup::compact_decimal(value, 2)
                    };
                    costs.push(self.value_line(label, &number));
                }
            }
            let item_id = read(fields, "cost_item") as i32;
            if item_id > 0 {
                let fallback = format!("Item #{item_id}");
                let count = (scaled(fields, "cost_item_count", "cost_item_count_per_skl", level) as i32).to_string();
                let item = self
                    .resources
                    .item_name
                    .or_else(|| {
                        self.resource_name_id(TooltipResourceKind::Item, item_id).map(|id| self.string(id, &fallback))
                    })
                    .unwrap_or(&fallback);
                costs.push(self.formatted(
                    1_700_002_012,
                    "Uses #@item_name@# x#@count@#",
                    &[("item_name", item), ("count", &count)],
                ));
            }
            let cast = delay(fields, "delay_cast", "delay_cast_per_skl", level);
            if cast > 0.0 {
                costs.push(
                    self.value_line(CAST, &game_time(self, cast)) + " <#17f39c>#@decrease_casting_time@#<#ffffff>",
                );
            } else if !toggle {
                costs.push(self.string(1_700_002_014, "Instant cast").to_owned());
            }
        }
        let mut other = Vec::new();
        let cooldown = delay(fields, "delay_cooltime", "delay_cooltime_per_skl", level);
        if cooldown > 0.0 {
            other.push(self.value_line(COOLDOWN, &game_time(self, cooldown)));
        }
        let range = read(fields, "cast_range") as i32;
        if range < 0 {
            other.push(self.string(1_700_002_017, "Melee range").to_owned());
        } else if range > 0 {
            other.push(self.value_line((1_700_002_016, "Range #@value@# m"), &range.to_string()));
        }
        for row in [costs.join(" · "), other.join(" · "), self.weapon_line()].into_iter().filter(|row| !row.is_empty())
        {
            header.push_str(&row);
            header.push_str("<BR>");
        }
        header.push_str("<BR>");
        if !description.is_empty() {
            header.push_str("<#ffffcc>");
            header.push_str(description);
            header.push_str("<#ffffff><BR><BR>");
        }
        header
    }

    fn weapon_line(&self) -> String {
        let fields = self.input.fields;
        if read(fields, "vf_is_not_need_weapon") != 0.0 {
            return String::new();
        }
        let weapons = [
            ("vf_one_hand_sword", 7173, "One-hand sword"),
            ("vf_two_hand_sword", 7174, "Two-hand sword"),
            ("vf_double_sword", 7185, "Dual swords"),
            ("vf_dagger", 7175, "Dagger"),
            ("vf_double_dagger", 7186, "Dual daggers"),
            ("vf_spear", 7176, "Spear"),
            ("vf_axe", 7177, "Two-hand axe"),
            ("vf_one_hand_axe", 7248, "One-hand axe"),
            ("vf_double_axe", 7249, "Dual axes"),
            ("vf_one_hand_mace", 7178, "One-hand mace"),
            ("vf_two_hand_mace", 7179, "Two-hand mace"),
            ("vf_lightbow", 7180, "Light bow"),
            ("vf_heavybow", 7181, "Heavy bow"),
            ("vf_crossbow", 7182, "Crossbow"),
            ("vf_one_hand_staff", 7183, "One-hand staff"),
            ("vf_two_hand_staff", 7184, "Two-hand staff"),
        ];
        let mut names: Vec<_> = weapons.iter().filter(|(field, _, _)| read(fields, field) != 0.0).collect();
        if names.len() == weapons.len() {
            names.clear();
        }
        let mut names: Vec<_> =
            names.into_iter().map(|(_, id, fallback)| self.string(*id, fallback).to_owned()).collect();
        if read(fields, "vf_shield_only") != 0.0 {
            names.push(markup::plain_name(self.string(7520, "Shield")));
        }
        if names.is_empty() {
            String::new()
        } else {
            self.value_line((1_700_002_018, "Weapon: #@value@#"), &names.join(" / "))
        }
    }

    fn next_costs(&self, level: i32) -> String {
        let fields = self.input.fields;
        let next = level + 1;
        let mut costs = Vec::new();
        let mp = scaled(fields, "cost_mp", "cost_mp_per_skl", next) as i32;
        if mp > 0 && mp != scaled(fields, "cost_mp", "cost_mp_per_skl", level) as i32 {
            costs.push(self.value_line(MP, &mp.to_string()));
        }
        for (base, per, label) in
            [("delay_cast", "delay_cast_per_skl", CAST), ("delay_cooltime", "delay_cooltime_per_skl", COOLDOWN)]
        {
            let seconds = delay(fields, base, per, next);
            if seconds > 0.0 && seconds != delay(fields, base, per, level) {
                costs.push(self.value_line(label, &game_time(self, seconds)));
            }
        }
        costs.join(" · ")
    }
}

#[cfg(test)]
mod tests;
