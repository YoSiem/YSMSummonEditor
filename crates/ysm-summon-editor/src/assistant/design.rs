//! Tools available inside a conversation. All proposed operations run against a private edit session.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::mpsc::Sender;
use ysm_core::assistant::Inputs;
use ysm_core::session::{EditSession, TreeRef};

use super::{Update, art::Icon, preview::Preview, research, selection};
use crate::worker::AssistantReader;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Design {
    pub title: String,
    pub operations: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<Icon>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assertions: Vec<ysm_core::assistant::verification::Assertion>,
}

pub(super) struct Attachment {
    pub design: Design,
    pub preview: Preview,
}

impl Design {
    pub fn history(&self) -> Value {
        json!({"title":self.title,"operations":self.operations,"icon":self.icon.as_ref().map(|icon| &icon.name)})
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.title.trim().is_empty() || self.title.chars().count() > 160 {
            return Err("Give the proposed design a short title.".into());
        }
        if self.operations.len() > 64 || (self.operations.is_empty() && self.icon.is_none()) {
            return Err("Supply 1–64 proposed operations, or a new icon.".into());
        }
        if let Some(icon) = &self.icon {
            icon.png()?;
        }
        Ok(())
    }
}

pub(super) fn specs() -> Vec<Value> {
    let mut tools = research::specs();
    tools.push(selection::spec());
    tools.push(ysm_core::assistant::operation_help_tool());
    tools.push(json!({"name":"preview_changes","description":"Validate a complete concrete proposal on a private copy and display its temporary skills, real hover tooltips and before/after values inline in the chat. No editor or database writes. Submit all operations for the current design together; a later successful call in the same response replaces it.",
        "inputSchema":{"type":"object","additionalProperties":false,"required":["title","operations"],"properties":{
            "title":{"type":"string","description":"Short design name in the user's language."},
            "operations":{"type":"array","maxItems":64,"items":{"type":"object","properties":{"op":{"type":"string"}},"required":["op"],"additionalProperties":true},"description":"Ordered editor operations in the supplied grammar, with real IDs."},
            "icon":{"type":["object","null"],"properties":{"name":{"type":"string"},"palette":{"type":"array","items":{"type":"string"}},"rows":{"type":"array","items":{"type":"string"}}},"required":["name","palette","rows"],"additionalProperties":false}
        }}}));
    tools
}

pub(super) struct DesignTools<'a> {
    pub snapshot: Value,
    pub reader: &'a AssistantReader,
    pub session: &'a EditSession,
    pub tree: TreeRef,
    pub selected_id: i32,
    pub inputs: &'a mut Inputs,
    pub updates: &'a Sender<Update>,
    pub latest: Option<Design>,
}

impl DesignTools<'_> {
    pub fn call(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        #[cfg(debug_assertions)]
        if std::env::var_os("YSM_DEV_SCRIPT").is_some() {
            println!("assistant tool: {name}");
        }
        let _ = self.updates.send(Update::Tool(name.to_owned()));
        if name == "describe_operation" {
            return ysm_core::assistant::operation_help(args);
        }
        if name == "inspect_selection" {
            return selection::read(&self.snapshot, args);
        }
        if name == "preview_changes" {
            let design: Design = serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
            design.validate()?;
            let preview = Preview::build(self.session, self.tree, self.inputs, &json!(design.operations), |query| {
                let query = query.clone();
                self.reader.query(move |repo| repo.skill_tooltip_data(&query))
            })?;
            if preview.is_empty() && design.icon.is_none() {
                return Err("These operations do not change the current session. Show a concrete change or answer without proposing an edit.".into());
            }
            let answer =
                json!({"rendered":true,"title":design.title,"operation_count":design.operations.len(),"staged":false});
            self.latest = Some(design.clone());
            self.updates.send(Update::Design(Box::new(Attachment { design, preview }))).map_err(|_| "Chat closed.")?;
            return Ok(answer);
        }
        let name = name.to_owned();
        let args = args.clone();
        let selected_id = self.selected_id;
        let result = self.reader.query(move |repo| research::run(repo, &name, &args, selected_id))?;
        self.inputs.records.extend(result.records);
        self.inputs.displays.extend(result.displays);
        self.inputs.states.extend(result.states);
        Ok(result.data)
    }
}
