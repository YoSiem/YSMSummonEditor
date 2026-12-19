use std::collections::HashMap;

use ysm_core::skill_tooltip::{TooltipMissingInput, TooltipResourceKind, skill_tooltip_state_ids};
use ysm_core::value::SkillRecord;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SkillTooltipQuery {
    pub template_id: i32,
    pub name_id: i32,
    pub effect_type: i32,
    pub item_id: i32,
    pub enchant_skill_id: i32,
    pub states: Vec<i32>,
    pub extra_strings: Vec<i32>,
    pub formula_resources: Vec<(TooltipResourceKind, i32)>,
    pub include_state_index: bool,
}

impl SkillTooltipQuery {
    pub fn for_record(record: &SkillRecord) -> Self {
        let id = |column| record.field(column).and_then(|field| field.value.to_string().parse().ok()).unwrap_or(0);
        Self {
            template_id: id("tooltip_id"),
            name_id: id("text_id"),
            effect_type: id("effect_type"),
            item_id: id("cost_item"),
            enchant_skill_id: id("skill_enchant_link_id"),
            states: skill_tooltip_state_ids(record),
            ..Default::default()
        }
    }

    /// Extends the request with references discovered while evaluating expressions.
    pub fn add_missing(&mut self, items: &[TooltipMissingInput]) -> bool {
        let mut added = false;
        for item in items {
            match *item {
                TooltipMissingInput::String(id) if id > 0 && !self.extra_strings.contains(&id) => {
                    self.extra_strings.push(id);
                }
                TooltipMissingInput::State(id) if id > 0 && !self.states.contains(&id) => self.states.push(id),
                TooltipMissingInput::ResourceName(kind, id)
                    if id > 0 && !self.formula_resources.contains(&(kind, id)) =>
                {
                    self.formula_resources.push((kind, id));
                }
                _ => continue,
            }
            added = true;
        }
        added
    }
}

#[derive(Default, Clone)]
pub struct SkillTooltipData {
    pub strings: HashMap<i32, String>,
    pub state_names: Vec<(i32, String)>,
    pub states: HashMap<i32, (String, SkillRecord)>,
    pub item_name: Option<String>,
    pub enchant_skill: Option<SkillRecord>,
    pub formula_name_ids: HashMap<(TooltipResourceKind, i32), i32>,
}
