use super::{Change, SkillCard};
use crate::worker::render_at_rank;
use std::sync::Arc;
use ysm_core::assistant::Inputs;
use ysm_core::commit::CommitRequest;
use ysm_core::effects::{EffectCatalog, EffectDefinition};
use ysm_core::session::EditSession;
use ysm_core::value::{FieldValue, SkillRecord};
use ysm_data::skill_tooltips::{SkillTooltipData, SkillTooltipQuery};

pub(super) fn record(session: &EditSession, inputs: &Inputs, id: i32) -> Option<SkillRecord> {
    session.pending_skill_record(id).or_else(|| inputs.records.get(&id).cloned().map(|r| session.overlay_template(r)))
}

pub(super) fn max_rank(session: &EditSession, request: &CommitRequest, id: i32) -> i32 {
    let rows = session.stages().iter().flat_map(|s| &s.trees).flat_map(|t| &t.rows).map(|r| &r.entry);
    rows.filter(|r| r.skill_id == id || session.overlay_group(r.skill_group_id).is_some_and(|g| g.contains(id)))
        .map(|r| r.max_skill_lv)
        .chain(
            request
                .summon_inserts
                .iter()
                .flat_map(|s| &s.spec.skills)
                .filter(|s| s.skill_id == id)
                .map(|s| s.max_skill_lv),
        )
        .max()
        .unwrap_or(1)
        .clamp(1, 50)
}

fn effect(record: &SkillRecord) -> Option<&'static EffectDefinition> {
    let effect_type = record.field("effect_type")?.value.to_string().parse().ok()?;
    EffectCatalog::get().skill(effect_type, record.skill_id)
}

fn label(effect: Option<&EffectDefinition>, column: &str) -> String {
    let var = effect
        .and_then(|e| e.vars.as_deref())
        .and_then(|vars| vars.iter().find(|v| v.column.eq_ignore_ascii_case(column)));
    var.map_or_else(|| column.to_owned(), |v| format!("{} ({column})", v.label))
}

pub(super) fn changes(before: &SkillRecord, after: &SkillRecord) -> Vec<Change> {
    let effect = effect(after);
    after
        .fields
        .iter()
        .filter_map(|new| {
            let old = before.field(&new.name)?;
            (old.value != new.value).then(|| Change::between(label(effect, &new.name), &old.value, &new.value))
        })
        .collect()
}

pub(super) fn card(
    session: &EditSession,
    inputs: &Inputs,
    staged: &CommitRequest,
    skill: &SkillRecord,
    max_rank: i32,
    load: &mut impl FnMut(&SkillTooltipQuery) -> Result<Arc<SkillTooltipData>, String>,
) -> Result<SkillCard, String> {
    let id = skill.skill_id;
    let mut query = SkillTooltipQuery::for_record(skill);
    let display = session.skill_display(id).or_else(|| inputs.displays.get(&id));
    let fallback = format!("Skill {id}");
    let base = inputs.records.get(&id).map(SkillTooltipQuery::for_record);
    let display_name = display
        .filter(|_| base.as_ref().is_none_or(|b| b.name_id == query.name_id))
        .map_or(fallback.as_str(), |d| d.skill_name.as_str());
    let display_body = display
        .filter(|_| base.as_ref().is_none_or(|b| b.template_id == query.template_id))
        .and_then(|d| d.tooltip_markup.as_deref())
        .unwrap_or("");
    let icon = match skill.field("icon_file_name").map(|f| &f.value) {
        Some(FieldValue::Text(value)) => Some(value.clone()),
        None => display.and_then(|d| d.icon_file_name.clone()),
        _ => None,
    };
    let fx = effect(skill);
    let parameters = skill
        .fields
        .iter()
        .filter(|f| {
            f.name.strip_prefix("var").is_some_and(|n| n.parse::<u8>().is_ok())
                && f.value.to_string().parse::<f64>().is_ok_and(|v| v != 0.)
        })
        .map(|f| (label(fx, &f.name), f.value.to_string()))
        .collect();

    // The same two follow-up reads as the regular hover, with missing references collected across all preview ranks.
    for attempt in 0..=2 {
        let mut data = load(&query)?;
        let data = Arc::make_mut(&mut data);
        for text in &staged.string_inserts {
            data.strings.insert(text.code, text.value.clone());
        }
        if query.enchant_skill_id > 0 {
            if let Some(linked) = record(session, inputs, query.enchant_skill_id) {
                data.enchant_skill = Some(linked);
            } else if let Some(linked) = data.enchant_skill.take() {
                data.enchant_skill = Some(session.overlay_template(linked));
            }
        }
        let name = data.strings.get(&query.name_id).map_or(display_name, String::as_str).to_owned();
        let body = data.strings.get(&query.template_id).map_or(display_body, String::as_str);
        // Plain authored descriptions lack the client's auto-header marker. Use its native header for the simulation.
        let template = if !body.contains("#@") && !body.starts_with("@#auto_tooltip#@") {
            format!("@#auto_tooltip#@{body}")
        } else {
            body.to_owned()
        };
        let mut ranks = Vec::new();
        let mut missing = Vec::new();
        for level in 1..=max_rank {
            let view = render_at_rank(skill, level, data, &name, &template);
            missing.extend(view.missing_inputs);
            ranks.push(view.markup);
        }
        if attempt == 2 || !query.add_missing(&missing) {
            return Ok(SkillCard { name, icon, ranks, parameters });
        }
    }
    Err(format!("Could not resolve the game tooltip for skill {id}."))
}
