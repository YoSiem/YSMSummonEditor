//! Calculation of the tooltip requested by a grid or picker hover.

use ysm_core::commit::SkillUpdate;
use ysm_core::model::SkillDisplay;
use ysm_core::skill_tooltip::{
    SkillTooltipInput, SkillTooltipResources, SkillTooltipState, SkillTooltipView, build_skill_tooltip,
};
use ysm_core::value::SkillRecord;
use ysm_data::SummonRepository;
use ysm_data::skill_tooltips::{SkillTooltipData, SkillTooltipQuery};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SkillHoverKey {
    pub skill_id: i32,
    pub level: i32,
}

impl SkillHoverKey {
    pub fn new(skill_id: i32, level: i32) -> Self {
        Self { skill_id, level: level.clamp(1, 255) }
    }

    pub fn for_tree(skill_id: i32, min_level: i32, max_level: i32) -> Self {
        Self::new(skill_id, max_level.max(min_level))
    }
}

pub struct SkillHoverRequest {
    pub key: SkillHoverKey,
    pub generation: u64,
    pub display: SkillDisplay,
    pub draft: Option<SkillRecord>,
    pub update: Option<SkillUpdate>,
}

pub(super) fn load(repo: &mut dyn SummonRepository, request: &SkillHoverRequest) -> ysm_data::Result<SkillTooltipView> {
    let mut record = match &request.draft {
        Some(draft) => draft.clone(),
        None => repo.skill_record(request.key.skill_id)?,
    };
    let base = SkillTooltipQuery::for_record(&record);
    if let Some(update) = &request.update {
        update.apply_to(&mut record);
    }
    let mut query = SkillTooltipQuery::for_record(&record);
    let fallback_name = if base.name_id == query.name_id { request.display.skill_name.as_str() } else { "" };
    let fallback_template = if base.template_id == query.template_id {
        request.display.tooltip_markup.as_deref().unwrap_or_default()
    } else {
        ""
    };
    let mut data = repo.skill_tooltip_data(&query)?;
    let mut tooltip = render(&record, request.key, &query, &data, fallback_name, fallback_template);
    // Dynamic formula results can reveal additional localized strings and resource IDs.
    for _ in 0..2 {
        if !query.add_missing(&tooltip.missing_inputs) {
            break;
        }
        data = repo.skill_tooltip_data(&query)?;
        tooltip = render(&record, request.key, &query, &data, fallback_name, fallback_template);
    }
    Ok(tooltip)
}

fn render(
    record: &SkillRecord,
    key: SkillHoverKey,
    query: &SkillTooltipQuery,
    data: &SkillTooltipData,
    fallback_name: &str,
    fallback_template: &str,
) -> SkillTooltipView {
    let name = data.strings.get(&query.name_id).map_or(fallback_name, String::as_str);
    let template = data.strings.get(&query.template_id).map_or(fallback_template, String::as_str);
    render_at_rank(record, key.level, data, name, template)
}

/// The same simulated character and formula resources for editor hovers and discussion previews.
pub(crate) fn render_at_rank(
    record: &SkillRecord,
    level: i32,
    data: &SkillTooltipData,
    name: &str,
    template: &str,
) -> SkillTooltipView {
    let strings = |id| data.strings.get(&id).map(String::as_str);
    let states = |id| data.states.get(&id).map(|(name, fields)| SkillTooltipState { name, fields });
    let name_id = |kind, id| data.formula_name_ids.get(&(kind, id)).copied();
    build_skill_tooltip(
        SkillTooltipInput {
            name,
            template,
            fields: record,
            level,
            enhance: 0,
            physical_attack: 1000.0,
            magic_attack: 1000.0,
            max_mp: 1000,
            current_mp: 1000,
            detail: true,
            next_level: false,
        },
        SkillTooltipResources {
            strings: &strings,
            states: &states,
            item_name: data.item_name.as_deref(),
            enchant_skill: data.enchant_skill.as_ref(),
            name_id: Some(&name_id),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ysm_core::commit::FieldChange;
    use ysm_core::value::{FieldKind, FieldValue};
    use ysm_data::InMemoryRepository;

    #[test]
    fn hover_resolves_real_tokens_for_the_tree_level_and_staged_values() {
        let mut repo = InMemoryRepository::demo();
        repo.insert_skill(40003, "Test skill", Some("Level #@level@# · Mana #@mp@#"));
        let display = repo.skill_display(&[40003]).unwrap().remove(&40003).unwrap();
        let request = SkillHoverRequest {
            key: SkillHoverKey::for_tree(40003, 1, 4),
            display,
            generation: 1,
            draft: None,
            update: Some(SkillUpdate {
                skill_id: 40003,
                changes: vec![FieldChange {
                    name: "cost_mp".into(),
                    kind: FieldKind::I32,
                    old: FieldValue::I32(13),
                    new: FieldValue::I32(77),
                }],
            }),
        };

        let tooltip = load(&mut repo, &request).unwrap();
        assert_eq!(tooltip.markup, "Level 4 · Mana 82");
        assert_eq!(repo.skill_record(40003).unwrap().field("cost_mp").unwrap().value, FieldValue::I32(13));
    }
}
