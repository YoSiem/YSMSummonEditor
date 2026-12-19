use super::*;
use crate::effects::{EffectCatalog, EffectDefinition};
use crate::value::is_business_field;

fn variable_meanings(effect: Option<&EffectDefinition>, record: &SkillRecord) -> BTreeMap<String, Value> {
    effect
        .and_then(|e| e.vars.as_ref())
        .into_iter()
        .flatten()
        .map(|v| {
            let number = record
                .field(&v.column)
                .and_then(|f| f.value.to_string().parse::<crate::Decimal>().ok())
                .and_then(|d| d.normalize().to_string().parse::<i64>().ok());
            let flags: Vec<_> =
                v.mask.iter().filter(|bit| number.is_some_and(|n| n & bit.value != 0)).map(|bit| &bit.label).collect();
            let meaning =
                if flags.is_empty() { json!(v.label) } else { json!({"label":v.label, "selected_flags":flags}) };
            (v.column.clone(), meaning)
        })
        .collect()
}

/// Current tree rows, random candidates, staged templates, and growth coefficients.
pub fn context(session: &EditSession, selected: TreeRef, inputs: &Inputs) -> Value {
    build_context(session, selected, inputs, false)
}

/// Detailed donor parameters, including targeting flags, requirements, costs and state mechanics.
pub fn donor_details(inputs: &Inputs) -> Value {
    let mut details = build_context(&EditSession::new(), TreeRef::new(1, 1), inputs, true);
    json!({"skills":details["skill_examples"].take(),"states":details["states"].take(),"editable_columns":details["editable_skill_columns"].take()})
}

fn build_context(session: &EditSession, selected: TreeRef, inputs: &Inputs, inspect_all: bool) -> Value {
    let mut rows = Vec::new();
    let mut known_ids: BTreeSet<_> = inputs.displays.keys().chain(inputs.records.keys()).copied().collect();
    known_ids.extend(session.pending_skill_displays().map(|d| d.skill_id));
    let mut stages = Vec::new();
    for stage in session.stages() {
        if let Some(summon) = session.chain().and_then(|c| c.stage(stage.stage)) {
            stages.push(json!({"stage": stage.stage, "summon_id":summon.summon_id, "name":summon.summon_name, "tree_ids":summon.skill_tree_ids}));
        }
        for tree in stage.trees.iter().filter(|tree| tree.is_editable()) {
            for row in &tree.rows {
                let entry = &row.entry;
                known_ids.insert(entry.skill_id);
                let columns: BTreeMap<_, _> = EntryField::ALL
                    .into_iter()
                    .filter(|f| entry.get(*f) != 0)
                    .map(|f| (f.column(), entry.get(f)))
                    .collect();
                rows.push(json!({"stage":stage.stage,"slot":tree.tree.slot,"uid":row.uid,"fields":columns}));
            }
        }
    }

    let mut groups = BTreeMap::new();
    for id in session.reserved_group_ids() {
        if let Some(group) = session.overlay_group(id) {
            known_ids.extend(group.skill_ids());
            groups.insert(id, group.skill_ids());
        }
    }

    let mut skills = Vec::new();
    let mut examples = Vec::new();
    let mut schema = BTreeMap::new();
    let mut unity_ids = Vec::new();
    for id in known_ids.into_iter().filter(|id| *id > 0) {
        let display = session.skill_display(id).or_else(|| inputs.displays.get(&id));
        let name = display.map(|d| d.skill_name.as_str()).unwrap_or("");
        let is_unity = name.to_lowercase().contains("unity");
        if is_unity {
            unity_ids.push(id);
        }
        skills.push(json!({"id": id,"name":name}));
        let Ok(record) = skill_record(session, inputs, id) else { continue };
        let mut fields = BTreeMap::new();
        for field in record.fields.iter().filter(|f| editable_by_assistant(f)) {
            let name = field.name.to_ascii_lowercase();
            schema.insert(name.clone(), field.kind.label());
            let value = &field.value;
            // All loaded skills remain addressable. Keep the prompt compact by eliding zeros.
            if !value.is_null()
                && !matches!(value, FieldValue::Text(s) if s.is_empty())
                && (is_unity
                    || (inspect_all && field.kind != FieldKind::Text)
                    || is_business_field(&name)
                    || matches!(
                        name.as_str(),
                        "icon_file_name" | "is_passive" | "target_type" | "elemental" | "cast_range" | "valid_range"
                    ))
                && !value.to_string().parse::<crate::Decimal>().is_ok_and(|n| n.is_zero())
            {
                fields.insert(name, value.to_string());
            }
        }
        let effect = record
            .field("effect_type")
            .and_then(|f| f.value.to_string().parse().ok())
            .and_then(|kind| EffectCatalog::get().skill(kind, id));
        let variables = variable_meanings(effect, &record);
        // The RDB loader reads the SQL is_passive flag as is_active.
        let active = record.field("is_passive").map(|f| matches!(f.value.to_string().as_str(), "1" | "true"));
        examples.push(json!({"id":id,"name":name,"state_ids":crate::skill_tooltip::skill_tooltip_state_ids(&record),"tooltip":display.and_then(|d| d.tooltip_markup.as_ref()).map(|s|s.chars().take(800).collect::<String>()),
            "active":active,"effect":effect.map(|e|&e.label),"mechanics":effect.map(|e|&e.description),"variable_meanings":variables,"fields":fields}));
    }

    let scaling: Vec<_> = inputs
        .scaling
        .iter()
        .map(|db| {
            let staged = session.pending_scaling(db);
            let base: BTreeMap<_, _> = Stat::ALL.into_iter().map(|s| (s.column(), staged.base_stats.get(s))).collect();
            let growth: BTreeMap<_, _> = staged
                .stage_bonuses
                .iter()
                .map(|row| {
                    (
                        row.stage_index,
                        Stat::ALL.into_iter().map(|s| (s.column(), row.get(s).to_string())).collect::<BTreeMap<_, _>>(),
                    )
                })
                .collect();
            json!({"summon_id":staged.summon_id,"base":base,"growth":growth})
        })
        .collect();

    let next_skill_id = next_available(inputs.next_skill_id, session.pending_skill_displays().map(|s| s.skill_id));
    let next_group_id = next_available(inputs.next_group_id, session.reserved_group_ids());
    let states: BTreeMap<_, _> = inputs
        .states
        .iter()
        .map(|(id, (name, record))| {
            let fields: BTreeMap<_, _> = record
                .fields
                .iter()
                .filter(|f| {
                    let col = f.name.to_ascii_lowercase();
                    (col == "effect_type" || col.starts_with("value_"))
                        && f.value.to_string().parse::<crate::Decimal>().is_ok_and(|v| !v.is_zero())
                })
                .map(|f| (&f.name, f.value.to_string()))
                .collect();
            let effect = record
                .field("effect_type")
                .and_then(|f| f.value.to_string().parse().ok())
                .and_then(|k| EffectCatalog::get().buff(k));
            let meanings = variable_meanings(effect, record);
            (id, json!({"name":name,"effect":effect.map(|e| &e.label),"fields":fields,"variable_meanings":meanings}))
        })
        .collect();
    let staged = session.build_commit_request().summon_inserts;
    let creation = inputs.summon_creation.as_ref().map(|donor| {
        let mut summary = donor.context_json();
        summary["suggested_summon_id"] =
            json!(next_available(donor.next_summon_id, staged.iter().map(|s| s.spec.summon_id)));
        summary
    });
    let pending_summons: Vec<_> = staged
        .iter()
        .map(|s| json!({"id":s.spec.summon_id,"name":s.spec.name,"template_id":s.spec.template_id}))
        .collect();
    json!({
        "selected":{"stage":selected.stage,"slot":selected.slot,"row_uid":inputs.selected_row},
        "stages":stages,"rows":rows,"random_groups":groups,
        "skills":skills,"editable_skill_columns":schema,"skill_examples":examples,"unity_skill_ids":unity_ids,
        "states":states,"scaling":scaling,
        "growth_model":if inputs.aurumis_growth {"Aurumis: the current form uses its own growth row. Coefficients have two decimal places."} else {"Legacy: cumulative growth across stages. Coefficients have four decimal places."},
        "next_skill_id":next_skill_id,"next_group_id":next_group_id,
        "summon_creation":creation,"staged_summons":pending_summons,
    })
}
