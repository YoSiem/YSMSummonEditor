//! The conversation starts small. The model can expand specific parts of the staged selection on demand.
use serde::Deserialize;
use serde_json::{Value, json};

fn list<'a>(snapshot: &'a Value, key: &str) -> &'a [Value] {
    snapshot[key].as_array().map(Vec::as_slice).unwrap_or_default()
}

pub fn overview(snapshot: &Value) -> Value {
    let examples = list(snapshot, "skill_examples");
    let unity: Vec<_> = examples
        .iter()
        .filter(|e| e["name"].as_str().is_some_and(|n| n.to_lowercase().contains("unity")))
        .take(2)
        .collect();
    let donors: Vec<_> =
        examples.iter().map(|e| json!({"id":e["id"], "name":e["name"],"effect":e["effect"]})).collect();
    json!({"selected":snapshot["selected"],"stages":snapshot["stages"],"skills":snapshot["skills"],
        "loaded_templates":donors,"unity_examples":unity,"scaling":snapshot["scaling"],
        "growth_model":snapshot["growth_model"],"next_skill_id":snapshot["next_skill_id"],
        "next_group_id":snapshot["next_group_id"],"summon_creation":snapshot["summon_creation"],
        "staged_summons":snapshot["staged_summons"]})
}

pub fn spec() -> Value {
    json!({"name":"inspect_selection","description":"Read the open editor session including unsaved edits. Get actual tree row UIDs and levels, group candidates, or details of loaded/staged skill templates and their states. Use inspect_skills for other database donors.",
    "inputSchema":{"type":"object","additionalProperties":false,"required":["section"],"properties":{
        "section":{"type":"string","enum":["tree","skills","stats"]},"stage":{"type":"integer","minimum":1,"maximum":3},
        "slot":{"type":"integer","minimum":1,"maximum":5},"offset":{"type":"integer","minimum":0},
        "skill_ids":{"type":"array","items":{"type":"integer"},"maxItems":6}
    }}})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    section: String,
    stage: Option<u8>,
    slot: Option<u8>,
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    skill_ids: Vec<i32>,
}

pub fn read(snapshot: &Value, arguments: &Value) -> Result<Value, String> {
    let request: Selection = serde_json::from_value(arguments.clone()).map_err(|e| e.to_string())?;
    match request.section.as_str() {
        "stats" => Ok(json!({"scaling":snapshot["scaling"],"growth_model":snapshot["growth_model"]})),
        "skills" => {
            if request.skill_ids.len() > 6 {
                return Err("Request up to six templates.".into());
            }
            let examples: Vec<_> = list(snapshot, "skill_examples")
                .iter()
                .filter(|e| {
                    request.skill_ids.is_empty()
                        || e["id"].as_i64().is_some_and(|id| request.skill_ids.contains(&(id as i32)))
                })
                .take(6)
                .collect();
            let mut states = serde_json::Map::new();
            for id in examples.iter().flat_map(|e| list(e, "state_ids")).filter_map(Value::as_i64) {
                let key = id.to_string();
                if let Some(state) = snapshot["states"].get(&key) {
                    states.insert(key, state.clone());
                }
            }
            Ok(
                json!({"source":"editor session","skill_examples":examples,"states":states,"editable_columns":snapshot["editable_skill_columns"]}),
            )
        }
        "tree" => {
            let stage = request.stage.map(u64::from).or(snapshot["selected"]["stage"].as_u64());
            let slot = request.slot.map(u64::from).or(snapshot["selected"]["slot"].as_u64());
            if !matches!(stage, Some(1..=3)) || !matches!(slot, Some(1..=5)) {
                return Err("Use stage 1–3 and slot 1–5.".into());
            }
            let rows: Vec<_> = list(snapshot, "rows")
                .iter()
                .filter(|r| r["stage"].as_u64() == stage && r["slot"].as_u64() == slot)
                .collect();
            let page: Vec<_> = rows.iter().skip(request.offset).take(40).collect();
            let mut groups = serde_json::Map::new();
            for id in page.iter().filter_map(|r| r["fields"]["skill_group_id"].as_i64()) {
                let key = id.to_string();
                if let Some(group) = snapshot["random_groups"].get(&key) {
                    groups.insert(key, group.clone());
                }
            }
            Ok(
                json!({"source":"editor session","stage":stage,"slot":slot,"total_rows":rows.len(),"offset":request.offset,"rows":page,"random_groups":groups}),
            )
        }
        _ => Err("Choose tree, skills or stats.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_returns_only_requested_staged_tree_rows_and_their_groups() {
        let data = json!({"selected":{"stage":3,"slot":1},
            "rows":[{"stage":3,"slot":2,"uid":1,"fields":{"skill_group_id":9}},
                    {"stage":3,"slot":1,"uid":2,"fields":{"skill_group_id":5}}],
            "random_groups":{"5":[100,101],"9":[200]}});
        let output = read(&data, &json!({"section":"tree"})).unwrap();
        assert_eq!(output["total_rows"], 1);
        assert_eq!(output["rows"][0]["uid"], 2);
        assert_eq!(output["random_groups"], json!({"5":[100,101]}));
        assert!(read(&data, &json!({"section":"tree","slot":0})).is_err());
    }

    #[test]
    fn compact_brief_keeps_two_unities_and_detail_reads_resolve_referenced_states() {
        let data = json!({"skill_examples":[{"id":1,"name":"Unity: A","state_ids":[9]},
            {"id":2,"name":"Unity: B"},{"id":3,"name":"Unity: C"}],"states":{"9":"Dual mastery","7":"Unrelated"}});
        assert_eq!(overview(&data)["unity_examples"].as_array().unwrap().len(), 2);
        let out = read(&data, &json!({"section":"skills","skill_ids":[1]})).unwrap();
        assert_eq!(out["skill_examples"].as_array().unwrap().len(), 1);
        assert_eq!(out["states"], json!({"9":"Dual mastery"}));
    }
}
