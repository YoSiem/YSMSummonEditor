//! Versioned draft exchange between the native editor and agent clients.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ysm_core::assistant::{Inputs, verification::Assertion};
use ysm_core::model::{EntryField, SkillTreeEntry};
use ysm_core::session::{EditSession, TreeRef};
use ysm_data::SummonRepository;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DraftFile {
    pub version: u8,
    pub summon_id: i32,
    pub stage: u8,
    pub slot: u8,
    pub title: String,
    pub operations: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assertions: Vec<Assertion>,
}

impl DraftFile {
    fn artwork(&self) -> Result<crate::art::Icon, String> {
        let value = self.icon.as_ref().ok_or("The draft contains no client icon.")?;
        serde_json::from_value(value.clone()).map_err(|e| e.to_string())
    }

    pub fn icon_png(&self) -> Result<(String, Vec<u8>), String> {
        self.validate_header()?;
        let art = self.artwork()?;
        let png = art.png()?;
        Ok((format!("{}.png", art.name), png))
    }

    pub fn validate(&self) -> Result<(), String> {
        self.validate_header()?;
        if self.icon.is_some() {
            self.artwork()?.png()?;
        }
        Ok(())
    }

    fn validate_header(&self) -> Result<(), String> {
        if self.version != 1 {
            return Err(format!("Unsupported draft version {}.", self.version));
        }
        if self.summon_id <= 0 || !(1..=3).contains(&self.stage) || !(1..=5).contains(&self.slot) {
            return Err("Invalid summon, stage or slot in draft.".into());
        }
        if self.title.trim().is_empty()
            || self.title.chars().count() > 160
            || self.operations.len() > 64
            || (self.operations.is_empty() && self.icon.is_none())
        {
            return Err("A draft needs a title (1–160 characters) and 1–64 operations or an icon.".into());
        }
        Ok(())
    }

    pub fn tree(&self) -> TreeRef {
        TreeRef::new(self.stage, self.slot)
    }

    fn check_target(&self, session: &EditSession) -> Result<(), String> {
        self.validate()?;
        if session.chain().and_then(|c| c.stage(self.stage)).is_none_or(|s| s.summon_id != self.summon_id) {
            return Err(format!(
                "Draft targets summon {} in stage {}. Select that form first.",
                self.summon_id, self.stage
            ));
        }
        Ok(())
    }

    /// Convert session-local row UIDs into exact, durable selectors before saving a file.
    pub fn bound(&self, session: &EditSession) -> Result<Self, String> {
        self.check_target(session)?;
        let mut result = self.clone();
        for operation in &mut result.operations {
            if operation["op"] != "edit_row" {
                continue;
            }
            let tree = row_tree(operation, self.tree())?;
            let t = session.tree(tree).ok_or("Missing target tree.")?;
            if operation.get("match_row").is_none() {
                let uid =
                    operation["uid"].as_u64().ok_or("Row editing needs an inspected UID or a match_row selector.")?;
                let row = t.row(uid).ok_or("Row UID is stale. Inspect the selected tree again.")?;
                let twins: Vec<_> = t.rows.iter().filter(|candidate| candidate.entry == row.entry).collect();
                let key = row_key(&row.entry);
                operation["match_row"] = if twins.len() > 1 {
                    let position = twins.iter().position(|r| r.uid == uid).ok_or("Tree row is unavailable.")?;
                    json!({"entry":key,"position":position,"count":twins.len()})
                } else {
                    key
                };
            }
            operation.as_object_mut().ok_or("Expected a row operation.")?.remove("uid");
        }
        result.resolved_operations(session)?;
        Ok(result)
    }

    /// Bind portable row selectors to the current session. Reject stale or ambiguous source rows.
    pub fn resolved_operations(&self, session: &EditSession) -> Result<Vec<Value>, String> {
        self.check_target(session)?;
        let mut result = self.operations.clone();
        for operation in &mut result {
            if operation["op"] != "edit_row" {
                continue;
            }
            let tree = row_tree(operation, self.tree())?;
            let key = operation
                .get("match_row")
                .ok_or("A portable edit_row needs match_row. Export the draft from its original session.")?;
            let t = session.tree(tree).ok_or("Missing target tree.")?;
            let (entry, position, count) = if let Some(entry) = key.get("entry") {
                let index = key["position"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or("Invalid row match position.")?;
                let count =
                    key["count"].as_u64().and_then(|n| usize::try_from(n).ok()).ok_or("Invalid row match count.")?;
                (entry, index, count)
            } else {
                (key, 0, 1)
            };
            let matches: Vec<_> = t.rows.iter().filter(|r| row_key(&r.entry) == *entry).collect();
            if matches.len() != count {
                return Err("The original tree row changed, was removed, or its duplicate count changed.".into());
            }
            let uid = matches.get(position).ok_or("Tree row match is unavailable.")?.uid;
            operation.as_object_mut().ok_or("Expected a row operation.")?.remove("match_row");
            operation["uid"] = json!(uid);
        }
        Ok(result)
    }
}

fn row_tree(op: &Value, default: TreeRef) -> Result<TreeRef, String> {
    let coord = |key: &str, default: u8| {
        op.get(key).map_or(Ok(default), |v| serde_json::from_value(v.clone()).map_err(|e| e.to_string()))
    };
    Ok(TreeRef::new(coord("stage", default.stage)?, coord("slot", default.slot)?))
}

pub(crate) fn row_key(e: &SkillTreeEntry) -> Value {
    let mut values = json!({"tree_id":e.skill_tree_id,"jp_ratio":e.jp_ratio.normalize().to_string()});
    for f in EntryField::ALL {
        values[f.column()] = json!(e.get(f));
    }
    values
}

pub fn load_draft(
    session: &EditSession,
    tree: TreeRef,
    draft: &DraftFile,
    repo: &mut dyn SummonRepository,
) -> Result<Inputs, String> {
    draft.check_target(session)?;
    if tree != draft.tree() {
        return Err("Select the stage and tree slot specified in the draft.".into());
    }
    let aurumis = repo.growth_model() == ysm_core::scaling::GrowthModel::Aurumis;
    let mut context =
        crate::context::ContextRequest::new(session, tree, None, aurumis, &draft.title).ok_or("No selected form.")?;
    context.include_operations(&draft.operations);
    context.load(repo).map_err(|e| e.to_string())
}
