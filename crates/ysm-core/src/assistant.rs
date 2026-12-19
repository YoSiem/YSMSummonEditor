//! Typed, reviewable editor operations available to the AI panel.
use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::commit::{FieldChange, SkillInsert, SkillUpdate, StringInsert};
use crate::model::{EntryField, SkillDisplay, Stat, StatScalingSnapshot};
use crate::random_group::{MAX_GROUP_SKILLS, RandomSkillGroup};
use crate::scaling_edit::ScalingDraft;
use crate::session::{EditSession, TreeRef};
use crate::summon_creation::{SummonCreationContext, SummonSpec};
use crate::value::{FieldKind, FieldValue, SkillField, SkillRecord};

mod context;
pub mod verification;
pub use context::{context, donor_details};

#[derive(Clone, Debug, Default)]
pub struct Inputs {
    /// Insertion-safe database templates, with editable column metadata.
    pub records: BTreeMap<i32, SkillRecord>,
    pub displays: BTreeMap<i32, SkillDisplay>,
    /// Referenced StateResource rows and their localized names.
    pub states: BTreeMap<i32, (String, SkillRecord)>,
    pub selected_row: Option<u64>,
    pub aurumis_growth: bool,
    pub scaling: Vec<StatScalingSnapshot>,
    pub next_skill_id: i32,
    pub next_group_id: i32,
    pub next_string_code: i32,
    pub summon_creation: Option<SummonCreationContext>,
}

pub const INSTRUCTIONS: &str = r#"Propose an ordered JSON operations array. Use the current editor context as data. For questions, answer with zero operations. Choose real IDs and editable columns from the context. New skill and group IDs start at next_skill_id and next_group_id respectively and increase by one for each new record of that type. The names, tooltip markup and numeric fields shown for skills include staged changes. Use effect variable descriptions to choose values and existing Unity skills to model a new Unity.
Operations (IDs below are illustrative):
{"op":"create_skill","skill_id":88001,"template_id":40023,"name":"Unity of Cinders","tooltip":"Increases physical attack.","fields":{"var1":30,"icon_file_name":"fire_unity"}}
{"op":"edit_skill","skill_id":40023,"fields":{"delay_cooltime":5}}
{"op":"create_group","group_id":810,"skills":[88001,88002,88003,88004,88005]}
{"op":"update_group","group_id":810,"skills":[88001,88002]} replaces the full candidate list.
{"op":"assign_skill","skill_id":88001,"group_id":810,"level":60,"job_lv":1,"min_skill_lv":1,"max_skill_lv":5} adds a row to the selected tree. group_id is optional. For a random group, use the real carrier skill from a comparable tree row or attach the group to a requested existing row. The row's skill_id must exist.
{"op":"edit_row","uid":1,"fields":{"skill_group_id":810,"max_skill_lv":8}} targets a row UID from the context. Both row operations accept optional 1-based stage and slot, defaulting to the selected tree.
{"op":"balance_stats","summon_id":1013,"base":{"str":40},"growth":{"3":{"str":0.75,"vit":0.5}}} sets individual base stats and/or growth coefficients. Match stat columns and growth stages in the supplied snapshot. Preserve unrelated values.
{"op":"create_summon","template_id":1013,"summon_id":90001,"name":"Ash Guardian","copy_skills":true,"skills":[{"skill_id":88001,"slot":1,"level":30,"job_lv":10,"min_skill_lv":1,"max_skill_lv":5}]} sets the creature level (level) and required job level (job_lv) independently, each 0–255. Set min_skill_lv and max_skill_lv to the learnable skill rank range (1–50). For five ranks use 1 and 5. All four fields default to 1 when omitted. This operation uses the summon_creation donor and suggested ID. copy_skills=false starts from empty trees. Place any create_skill operations first.
For a request for five new random skills: emit five create_skill operations with distinct meaningful names, descriptions, parameters and IDs, one create_group with all five IDs, and attach it via edit_row or assign_skill. Reuse existing assets or request generation through the available icon format. Only use SQL fields exposed for the corresponding template. State effects are inherited when cloning; do not claim to have changed StateResource. text_id and tooltip_id for named new skills are allocated automatically. Changes are staged for user review and Save."#;

type Fields = BTreeMap<String, Value>;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
    CreateSkill {
        skill_id: i32,
        template_id: i32,
        name: String,
        tooltip: String,
        #[serde(default)]
        fields: Fields,
    },
    EditSkill {
        skill_id: i32,
        fields: Fields,
    },
    CreateGroup {
        group_id: i32,
        skills: Vec<i32>,
    },
    UpdateGroup {
        group_id: i32,
        skills: Vec<i32>,
    },
    AssignSkill {
        stage: Option<u8>,
        slot: Option<u8>,
        skill_id: i32,
        group_id: Option<i32>,
        level: Option<i32>,
        job_lv: Option<i32>,
        min_skill_lv: Option<i32>,
        max_skill_lv: Option<i32>,
    },
    EditRow {
        stage: Option<u8>,
        slot: Option<u8>,
        uid: u64,
        fields: BTreeMap<String, i32>,
    },
    BalanceStats {
        summon_id: i32,
        #[serde(default)]
        base: BTreeMap<String, i32>,
        #[serde(default)]
        growth: BTreeMap<String, Fields>,
    },
    CreateSummon(SummonSpec),
}

/// JSON Schema derived from the exact operation type deserialized by apply().
pub fn operation_schema() -> Value {
    let generator =
        schemars::generate::SchemaSettings::draft2020_12().with(|s| s.inline_subschemas = true).into_generator();
    let schema = generator.into_root_schema_for::<Operation>();
    schema.to_value()
}

/// On-demand machine-readable reference shared by the GUI agent, CLI and MCP.
pub fn operation_help(arguments: &Value) -> Result<Value, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Query {
        op: Option<String>,
    }
    let query: Query = serde_json::from_value(arguments.clone()).map_err(|e| e.to_string())?;
    let schema = operation_schema();
    let Some(op) = query.op else { return Ok(schema) };
    schema["oneOf"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|branch| {
            let tag = &branch["properties"]["op"];
            tag["const"] == op || tag["enum"].as_array().is_some_and(|v| v.iter().any(|s| s == &op))
        })
        .cloned()
        .ok_or_else(|| format!("Unknown operation {op}; omit op to list all operation schemas."))
}
pub fn operation_help_tool() -> Value {
    json!({"name":"describe_operation","description":"Read the exact schema generated from the editor's operation types. Omit op for all variants. Portable edit_row files use a match_row selector exported from their original session.",
        "inputSchema":{"type":"object","properties":{"op":{"type":"string"}},"additionalProperties":false}})
}

/// Validates and stages the entire response as one undoable edit.
pub fn apply(
    session: &mut EditSession,
    selected: TreeRef,
    inputs: &Inputs,
    operations: &Value,
) -> Result<usize, String> {
    let operations: Vec<Operation> = serde_json::from_value(operations.clone()).map_err(|e| e.to_string())?;
    if operations.is_empty() {
        return Ok(0);
    }
    let count = operations.len();
    session.transaction(|draft| {
        for (index, operation) in operations.into_iter().enumerate() {
            run(draft, selected, inputs, operation).map_err(|e| format!("Operation {}: {e}", index + 1))?;
        }
        Ok(count)
    })
}

fn known_skill(session: &EditSession, inputs: &Inputs, id: i32) -> Result<(), String> {
    if id > 0
        && (session.skill_display(id).is_some()
            || inputs.records.contains_key(&id)
            || inputs.displays.contains_key(&id))
    {
        Ok(())
    } else {
        Err(format!("Unknown skill {id}. Choose a loaded skill."))
    }
}

fn scalar(value: &Value) -> Result<String, String> {
    match value {
        Value::String(s) => Ok(s.clone()),
        Value::Bool(_) | Value::Number(_) => Ok(value.to_string()),
        _ => Err("Expected text, a number or a boolean.".into()),
    }
}

fn skill_record(session: &EditSession, inputs: &Inputs, id: i32) -> Result<SkillRecord, String> {
    session
        .pending_skill_template(id)
        .or_else(|| inputs.records.get(&id).cloned().map(|record| session.overlay_template(record)))
        .ok_or_else(|| format!("No editable template for skill {id} was loaded."))
}

fn set_skill_fields(record: &mut SkillRecord, values: Fields) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for (name, value) in values {
        let field = record
            .fields
            .iter_mut()
            .find(|f| f.name.eq_ignore_ascii_case(&name))
            .ok_or_else(|| format!("Unknown skill column {name}."))?;
        if !editable_by_assistant(field) || !seen.insert(field.name.clone()) {
            return Err(format!("Cannot edit skill column {name}."));
        }
        let input = scalar(&value)?;
        if field.kind != FieldKind::Text && input.trim().is_empty() {
            return Err(format!("Missing value for skill column {name}."));
        }
        field.value = FieldValue::parse(field.kind, &input).map_err(|e| format!("{name}: {e}"))?;
    }
    Ok(())
}

fn editable_by_assistant(field: &SkillField) -> bool {
    let name = field.name.to_ascii_lowercase();
    !field.is_read_only()
        && !name.split('_').any(|part| {
            part.starts_with("script")
                || part.starts_with("lua")
                || matches!(part, "command" | "procedure" | "callback")
        })
}

fn next_available(start: i32, used: impl IntoIterator<Item = i32>) -> Option<i32> {
    if start <= 0 {
        return None;
    }
    used.into_iter().max().map_or(Some(start), |id| id.checked_add(1).map(|next| start.max(next)))
}

fn run(session: &mut EditSession, selected: TreeRef, inputs: &Inputs, op: Operation) -> Result<(), String> {
    match op {
        Operation::CreateSkill { skill_id, template_id, name, tooltip, mut fields } => {
            if inputs.next_skill_id <= 0
                || skill_id < inputs.next_skill_id
                || known_skill(session, inputs, skill_id).is_ok()
            {
                return Err(format!("Skill ID {skill_id} is unavailable for creation."));
            }
            if name.trim().is_empty() || tooltip.trim().is_empty() {
                return Err("A new skill needs both a name and a tooltip.".into());
            }
            let mut record = skill_record(session, inputs, template_id)?;
            let mut codes: BTreeSet<_> =
                session.build_commit_request().string_inserts.into_iter().map(|s| s.code).collect();
            for (column, text) in [("text_id", &name), ("tooltip_id", &tooltip)] {
                if fields.keys().any(|key| key.eq_ignore_ascii_case(column)) {
                    return Err(format!("{column} is assigned automatically for the new skill."));
                }
                let code =
                    next_available(inputs.next_string_code, codes.iter().copied()).ok_or("No free string code.")?;
                codes.insert(code);
                fields.insert(column.into(), json!(code));
                session.stage_string_insert(StringInsert { code, value: text.clone() })?;
            }
            set_skill_fields(&mut record, fields)?;
            session.stage_skill_insert(SkillInsert { skill_id, record })?;
            session.name_pending_skill(skill_id, &name, &tooltip);
        }
        Operation::EditSkill { skill_id, fields } => {
            let original = session
                .pending_skill_template(skill_id)
                .or_else(|| inputs.records.get(&skill_id).cloned())
                .ok_or_else(|| format!("No editable template for skill {skill_id} was loaded."))?;
            let mut current = skill_record(session, inputs, skill_id)?;
            set_skill_fields(&mut current, fields)?;
            let changes = original
                .fields
                .iter()
                .zip(current.fields)
                .filter(|(old, new)| old.value != new.value)
                .map(|(old, new)| FieldChange {
                    name: old.name.clone(),
                    kind: old.kind,
                    old: old.value.clone(),
                    new: new.value,
                })
                .collect();
            session.stage_skill_update(SkillUpdate { skill_id, changes });
        }
        Operation::CreateGroup { group_id, skills } => {
            if group_id < inputs.next_group_id
                || inputs.next_group_id <= 0
                || session.reserved_group_ids().contains(&group_id)
            {
                return Err(format!("Group ID {group_id} is unavailable for creation."));
            }
            stage_group(session, inputs, group_id, skills, true)?;
        }
        Operation::UpdateGroup { group_id, skills } => {
            if session.overlay_group(group_id).is_none() {
                return Err(format!("Group {group_id} is unavailable for editing."));
            }
            stage_group(session, inputs, group_id, skills, false)?;
        }
        Operation::AssignSkill { stage, slot, skill_id, group_id, level, job_lv, min_skill_lv, max_skill_lv } => {
            known_skill(session, inputs, skill_id)?;
            let tree = TreeRef::new(stage.unwrap_or(selected.stage), slot.unwrap_or(selected.slot));
            let uid = session.add_row(tree, skill_id).ok_or("Choose a populated tree slot.")?;
            for (field, value) in [
                (EntryField::Lv, level),
                (EntryField::JobLv, job_lv),
                (EntryField::MinSkillLv, min_skill_lv),
                (EntryField::MaxSkillLv, max_skill_lv),
                (EntryField::SkillGroupId, group_id),
            ] {
                if let Some(value) = value {
                    set_row_field(session, inputs, tree, uid, field, value)?;
                }
            }
            check_row(session, tree, uid)?;
        }
        Operation::EditRow { stage, slot, uid, fields } => {
            let tree = TreeRef::new(stage.unwrap_or(selected.stage), slot.unwrap_or(selected.slot));
            for (name, value) in fields {
                let field = EntryField::ALL
                    .into_iter()
                    .find(|f| f.column().eq_ignore_ascii_case(&name))
                    .ok_or_else(|| format!("Unknown tree column {name}."))?;
                set_row_field(session, inputs, tree, uid, field, value)?;
            }
            check_row(session, tree, uid)?;
        }
        Operation::BalanceStats { summon_id, base, growth } => {
            let db = inputs
                .scaling
                .iter()
                .find(|s| s.summon_id == summon_id)
                .filter(|_| session.chain().is_some_and(|c| c.ordered().iter().any(|s| s.summon_id == summon_id)))
                .ok_or_else(|| format!("No scaling snapshot for summon {summon_id} in the loaded chain."))?;
            let mut draft = ScalingDraft::new(db, &session.pending_scaling(db));
            for (name, value) in base {
                if db.stat_id <= 0 {
                    return Err(format!("Summon {summon_id} has no base stat row."));
                }
                if !(0..=1_000_000).contains(&value) {
                    return Err(format!("Base stat {name} must be between 0 and 1000000."));
                }
                draft.base[stat(&name)?.index()] = value;
            }
            for (index, values) in growth {
                let index: i32 = index.parse().map_err(|_| format!("Invalid growth stage {index}."))?;
                let bonus = draft
                    .bonuses
                    .iter_mut()
                    .find(|b| b.stage_index == index && b.lookup_id > 0)
                    .ok_or_else(|| format!("Summon {summon_id} has no growth stage {index}."))?;
                for (name, value) in values {
                    let number = scalar(&value)?
                        .parse::<crate::Decimal>()
                        .map_err(|_| format!("Invalid growth value for {name}."))?;
                    if number.abs() > crate::Decimal::from(10_000) {
                        return Err(format!("Growth value for {name} is out of range."));
                    }
                    let decimals = if inputs.aurumis_growth { 2 } else { crate::scaling_edit::BONUS_DECIMALS };
                    if number.normalize().scale() > decimals {
                        return Err(format!("Growth value for {name} allows {decimals} decimal places."));
                    }
                    bonus.values[stat(&name)?.index()] = number;
                }
            }
            session.apply_scaling_edit(draft.build_result());
        }
        Operation::CreateSummon(spec) => {
            let donor = inputs.summon_creation.as_ref().ok_or("No summon template loaded.")?;
            for skill in &spec.skills {
                known_skill(session, inputs, skill.skill_id)?;
            }
            session.stage_summon(donor, &spec)?;
        }
    }
    Ok(())
}

fn stage_group(session: &mut EditSession, inputs: &Inputs, id: i32, skills: Vec<i32>, new: bool) -> Result<(), String> {
    let distinct: BTreeSet<_> = skills.iter().collect();
    if skills.is_empty() || skills.len() > MAX_GROUP_SKILLS || skills.len() != distinct.len() {
        return Err(format!("Group {id} needs 1–{MAX_GROUP_SKILLS} distinct candidates."));
    }
    for &skill in &skills {
        known_skill(session, inputs, skill)?;
    }
    let group = RandomSkillGroup::new(id, skills);
    if session.overlay_group(id) != Some(&group) {
        session.stage_random_group(if new { group.for_insert() } else { group });
    }
    Ok(())
}

fn set_row_field(
    session: &mut EditSession,
    inputs: &Inputs,
    tree: TreeRef,
    uid: u64,
    field: EntryField,
    value: i32,
) -> Result<(), String> {
    if value < 0 {
        return Err(format!("{} must be nonnegative.", field.column()));
    }
    if matches!(field, EntryField::MinSkillLv | EntryField::MaxSkillLv) && !(1..=50).contains(&value) {
        return Err("Skill tree ranks must be in 1–50.".into());
    }
    if matches!(field, EntryField::Lv | EntryField::JobLv) && value > 255 {
        return Err("Creature and job level must fit 0–255.".into());
    }
    match field {
        EntryField::SkillId => known_skill(session, inputs, value)?,
        EntryField::NeedSkillId(_) if value > 0 => known_skill(session, inputs, value)?,
        EntryField::SkillGroupId if value > 0 && session.overlay_group(value).is_none() => {
            return Err(format!("Unknown group {value}."));
        }
        _ => {}
    }
    session.set_field(tree, uid, field, value);
    Ok(())
}

fn check_row(session: &EditSession, tree: TreeRef, uid: u64) -> Result<(), String> {
    let row = session.tree(tree).and_then(|t| t.row(uid)).ok_or("Tree row is unavailable.")?;
    if row.entry.min_skill_lv > row.entry.max_skill_lv {
        return Err("Minimum skill level exceeds maximum.".into());
    }
    Ok(())
}

fn stat(name: &str) -> Result<Stat, String> {
    Stat::ALL.into_iter().find(|s| s.column().eq_ignore_ascii_case(name)).ok_or_else(|| format!("Unknown stat {name}."))
}

#[cfg(test)]
mod tests;
