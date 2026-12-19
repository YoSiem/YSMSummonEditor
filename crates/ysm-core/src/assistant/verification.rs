//! Deterministic observations made on an applied edit-session copy for agents and human review.
use super::Inputs;
use crate::model::Stat;
use crate::session::{EditSession, TreeRef};
use crate::value::FieldValue;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assertion {
    pub path: String,
    pub equals: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckResult {
    pub path: String,
    pub expected: Value,
    pub actual: Option<Value>,
    pub passed: bool,
}

pub fn check(observed: &Value, assertions: &[Assertion]) -> Result<Vec<CheckResult>, String> {
    if assertions.len() > 64 {
        return Err("At most 64 assertions per draft.".into());
    }
    assertions
        .iter()
        .map(|a| {
            if !a.path.starts_with('/') || a.path.len() > 512 {
                return Err("Use a JSON pointer into the returned facts.".into());
            }
            let actual = observed.pointer(&a.path);
            let passed = actual.is_some_and(|actual| {
                actual == &a.equals
                    || (actual.is_number()
                        && a.equals.is_number()
                        && actual
                            .to_string()
                            .parse::<crate::Decimal>()
                            .is_ok_and(|n| a.equals.to_string().parse::<crate::Decimal>() == Ok(n)))
            });
            Ok(CheckResult { path: a.path.clone(), expected: a.equals.clone(), actual: actual.cloned(), passed })
        })
        .collect()
}

/// List changed result areas which lack an assertion on any of their changed values.
/// Conserved totals can be tested too, but cannot by themselves verify a redistribution.
pub fn uncovered(before: &Value, after: &Value, results: &[CheckResult]) -> Vec<String> {
    let mut scopes = Vec::new();
    for kind in ["skills", "stats", "groups", "summons"] {
        if let Some(entries) = after[kind].as_object() {
            scopes.extend(entries.keys().map(|id| format!("/{kind}/{id}")));
        }
    }
    scopes.extend(["/rows".to_owned(), "/icon".to_owned()]);
    scopes
        .into_iter()
        .filter(|scope| before.pointer(scope) != after.pointer(scope))
        .filter(|scope| {
            !results.iter().any(|r| {
                let in_scope =
                    r.path == *scope || r.path.strip_prefix(scope.as_str()).is_some_and(|s| s.starts_with('/'));
                in_scope && r.passed && before.pointer(&r.path) != r.actual.as_ref()
            })
        })
        .collect()
}

fn value(v: &FieldValue) -> Value {
    match v {
        FieldValue::Null => Value::Null,
        FieldValue::Bool(b) => json!(b),
        FieldValue::Text(s) => json!(s),
        FieldValue::Unsupported(_) => Value::Null,
        _ => serde_json::from_str(&v.to_string()).unwrap_or_else(|_| json!(v.to_string())),
    }
}

/// Read the resulting state. Operation arguments identify the scope, never the observed values.
pub fn facts(session: &EditSession, selected: TreeRef, inputs: &Inputs, ops: &[Value]) -> Value {
    let ids = |field: &str| -> BTreeSet<i32> {
        ops.iter().filter_map(|op| op[field].as_i64().and_then(|v| i32::try_from(v).ok())).collect()
    };
    let skill_ids = ids("skill_id");
    let groups = ids("group_id");
    let row_uids: BTreeSet<_> = ops.iter().filter_map(|op| op["uid"].as_u64()).collect();
    let mut skills = BTreeMap::new();
    for &id in &skill_ids {
        let record = session
            .pending_skill_record(id)
            .or_else(|| inputs.records.get(&id).cloned().map(|r| session.overlay_template(r)));
        if let Some(record) = record {
            let fields: BTreeMap<_, _> = record
                .fields
                .iter()
                .filter(|f| super::editable_by_assistant(f))
                .map(|f| (f.name.clone(), value(&f.value)))
                .collect();
            let name = session.skill_display(id).or_else(|| inputs.displays.get(&id)).map(|d| &d.skill_name);
            skills.insert(id, json!({"name":name,"fields":fields}));
        }
    }
    let group_members: BTreeMap<_, _> =
        groups.iter().filter_map(|id| session.overlay_group(*id).map(|g| (id, g.skill_ids()))).collect();
    let mut stats = BTreeMap::new();
    for db in &inputs.scaling {
        let scaled = session.pending_scaling(db);
        let base: BTreeMap<_, _> = Stat::ALL.into_iter().map(|s| (s.column(), scaled.base_stats.get(s))).collect();
        let growth: BTreeMap<_, _> = scaled
            .stage_bonuses
            .iter()
            .map(|r| {
                (
                    r.stage_index,
                    Stat::ALL
                        .into_iter()
                        .map(|s| (s.column(), value(&FieldValue::Decimal(r.get(s)))))
                        .collect::<BTreeMap<_, _>>(),
                )
            })
            .collect();
        stats.insert(
            db.summon_id,
            json!({"base":base,"total":base.values().copied().map(i64::from).sum::<i64>(),"growth":growth}),
        );
    }
    let mut rows = Vec::new();
    for stage in session.stages() {
        for tree in &stage.trees {
            for row in &tree.rows {
                let e = &row.entry;
                if skill_ids.contains(&e.skill_id) || groups.contains(&e.skill_group_id) || row_uids.contains(&row.uid)
                {
                    let mut result = json!({"stage":stage.stage,"slot":tree.tree.slot,"skill_id":e.skill_id,"group_id":e.skill_group_id,"level":e.lv,
                 "job_lv":e.job_lv,"min_skill_lv":e.min_skill_lv,"max_skill_lv":e.max_skill_lv});
                    for field in crate::model::EntryField::ALL {
                        use crate::model::EntryField::*;
                        if matches!(field, SkillId | SkillGroupId | Lv | JobLv | MinSkillLv | MaxSkillLv) {
                            continue;
                        }
                        let name = field.column();
                        let requested = ops.iter().any(|op| {
                            op["op"] == "edit_row"
                                && op["uid"].as_u64() == Some(row.uid)
                                && op["fields"].get(name).is_some()
                        });
                        if requested || e.get(field) != 0 {
                            result[name] = json!(e.get(field));
                        }
                    }
                    rows.push(result);
                }
            }
        }
    }
    let request = session.build_commit_request();
    let summons:BTreeMap<_,_>=request.summon_inserts.iter().map(|s|(s.spec.summon_id,json!({"name":s.spec.name,"template_id":s.source.summon_id,"card_id":s.card_id,
        "stat_id":s.stat_id,"trees":s.tree_ids,"copy_skills":s.spec.copy_skills,"skills":s.spec.skills.iter().map(|x|json!({"skill_id":x.skill_id,"slot":x.slot,"level":x.level,"job_lv":x.job_lv,"min_skill_lv":x.min_skill_lv,"max_skill_lv":x.max_skill_lv})).collect::<Vec<_>>()}))).collect();
    json!({"selected":{"stage":selected.stage,"slot":selected.slot},"stats":stats,"skills":skills,"groups":group_members,"summons":summons,"rows":rows})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_is_distinct_from_null_and_numeric_scale_is_immaterial() {
        let v = json!({"nil":null,"cost":30.0});
        let a = |p: &str, v: Value| Assertion { path: p.into(), equals: v };
        let results = check(
            &v,
            &[a("/nil", Value::Null), a("/missing", Value::Null), a("/cost", json!(30)), a("/cost", json!(31))],
        )
        .unwrap();
        assert_eq!(results.iter().map(|r| r.passed).collect::<Vec<_>>(), [true, false, true, false]);
    }
}
