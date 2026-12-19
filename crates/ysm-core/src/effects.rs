//! Skill and state parameter metadata from the AurumisRZ Skill & State Editor.
//!
//! The embedded catalog is kept in the source editor's JSON format so future
//! updates can be imported directly. The AurumisRZ supplement covers additional
//! types from the client and local database. An empty mapping is distinct from
//! an effect with no known mapping.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::Deserialize;

#[derive(Debug)]
pub struct EffectDefinition {
    /// Effect type for normal entries, or skill ID for skill-specific overrides.
    pub id: i32,
    pub enum_name: Option<String>,
    pub label: String,
    pub description: String,
    pub vars: Option<Vec<EffectVariable>>,
}

#[derive(Debug, PartialEq)]
pub struct EffectVariable {
    pub column: String,
    pub label: String,
    pub boolean: bool,
    pub buff_reference: bool,
    pub time_storage_per_second: Option<f64>,
    pub options: Vec<EffectOption>,
    pub mask: Vec<EffectBit>,
    pub title: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(from = "(i64, String, String)")]
pub struct EffectOption {
    pub value: i64,
    pub label: String,
    pub description: String,
}

impl From<(i64, String, String)> for EffectOption {
    fn from((value, label, description): (i64, String, String)) -> Self {
        Self { value, label, description }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectBit {
    pub value: i64,
    pub label: String,
}

type Effects = BTreeMap<i32, EffectDefinition>;

#[derive(Debug)]
pub struct EffectCatalog {
    skills: Effects,
    buffs: Effects,
    skill_overrides: Effects,
    options: BTreeMap<String, Vec<EffectOption>>,
    masks: BTreeMap<String, Vec<EffectBit>>,
}

impl EffectCatalog {
    pub fn get() -> &'static Self {
        static CATALOG: OnceLock<EffectCatalog> = OnceLock::new();
        CATALOG.get_or_init(|| {
            Self::load(include_str!("effects/catalog.json"), include_str!("effects/aurumis_legacy.json"))
                .expect("invalid embedded Skill & State Editor catalog")
        })
    }

    pub fn skills(&self) -> impl ExactSizeIterator<Item = &EffectDefinition> + Clone {
        self.skills.values()
    }

    pub fn buffs(&self) -> impl ExactSizeIterator<Item = &EffectDefinition> + Clone {
        self.buffs.values()
    }

    pub fn skill_overrides(&self) -> impl ExactSizeIterator<Item = &EffectDefinition> + Clone {
        self.skill_overrides.values()
    }

    /// Skill ID handlers override the generic description and parameter map,
    /// since the native server looks up those parameters by ID.
    pub fn skill(&self, effect_type: i32, skill_id: i32) -> Option<&EffectDefinition> {
        self.skill_overrides.get(&skill_id).or_else(|| self.skills.get(&effect_type))
    }

    pub fn buff(&self, effect_type: i32) -> Option<&EffectDefinition> {
        self.buffs.get(&effect_type)
    }

    pub fn options(&self, name: &str) -> &[EffectOption] {
        self.options.get(name).map_or(&[], Vec::as_slice)
    }

    pub fn mask(&self, name: &str) -> &[EffectBit] {
        self.masks.get(name).map_or(&[], Vec::as_slice)
    }

    fn load(source: &str, supplement: &str) -> Result<Self, String> {
        let mut raw: RawCatalog = serde_json::from_str(source).map_err(|error| error.to_string())?;
        let supplement: RawEffectSupplement = serde_json::from_str(supplement).map_err(|error| error.to_string())?;
        raw.skill.extend(supplement.skill);
        raw.buff.extend(supplement.buff);
        let masks = raw.masks.into_iter().map(|(name, labels)| {
            let bits = labels
                .into_iter()
                .enumerate()
                .filter_map(|(bit, label)| label.map(|label| EffectBit { value: 1 << bit, label }))
                .collect();
            (name, bits)
        });

        let mut catalog = Self {
            skills: Effects::new(),
            buffs: Effects::new(),
            skill_overrides: Effects::new(),
            options: raw.options,
            masks: masks.collect(),
        };
        catalog.skills = catalog.read_effects(&raw.skill)?;
        catalog.buffs = catalog.read_effects(&raw.buff)?;
        catalog.skill_overrides = catalog.read_effects(&raw.skill_ids)?;
        Ok(catalog)
    }

    fn read_effects(&self, entries: &BTreeMap<i32, RawEffect>) -> Result<Effects, String> {
        entries
            .iter()
            .map(|(&id, entry)| {
                let (enum_name, label) = match entry.label.split_once(" - ") {
                    Some((name, label)) if name.starts_with("EF_") => (Some(name.to_owned()), label.to_owned()),
                    _ => (None, entry.label.clone()),
                };
                let vars = match entry.vars_like {
                    Some(alias) => Some(
                        entries
                            .get(&alias)
                            .and_then(|entry| entry.vars.as_ref())
                            .ok_or_else(|| format!("effect {id} refers to undefined variables for {alias}"))?,
                    ),
                    None => entry.vars.as_ref(),
                };
                let vars = vars.map(|vars| self.read_variables(vars)).transpose()?;
                Ok((id, EffectDefinition { id, enum_name, label, description: entry.tooltip.clone(), vars }))
            })
            .collect()
    }

    fn read_variables(&self, vars: &BTreeMap<String, RawVariable>) -> Result<Vec<EffectVariable>, String> {
        let mut variables = Vec::with_capacity(vars.len());
        for (column, raw) in vars {
            let field = match raw {
                RawVariable::Label(label) => EffectVariable {
                    column: column.clone(),
                    label: label.clone(),
                    boolean: false,
                    buff_reference: false,
                    time_storage_per_second: None,
                    options: Vec::new(),
                    mask: Vec::new(),
                    title: None,
                },
                RawVariable::Details(details) => EffectVariable {
                    column: column.clone(),
                    label: details.label.clone(),
                    boolean: details.boolean,
                    buff_reference: details.buff_reference,
                    time_storage_per_second: details.time,
                    options: metadata_values(&self.options, details.pick.as_deref())?,
                    mask: metadata_values(&self.masks, details.mask.as_deref())?,
                    title: details.title.clone(),
                },
            };
            variables.push(field);
        }
        variables.sort_by_key(|field| {
            field.column.trim_start_matches(|c: char| !c.is_ascii_digit()).parse::<u8>().unwrap_or(u8::MAX)
        });
        Ok(variables)
    }
}

fn metadata_values<T: Clone>(sets: &BTreeMap<String, Vec<T>>, name: Option<&str>) -> Result<Vec<T>, String> {
    match name {
        Some(name) => sets.get(name).cloned().ok_or_else(|| format!("unknown metadata set {name}")),
        None => Ok(Vec::new()),
    }
}

#[derive(Deserialize)]
struct RawCatalog {
    masks: BTreeMap<String, Vec<Option<String>>>,
    options: BTreeMap<String, Vec<EffectOption>>,
    skill: BTreeMap<i32, RawEffect>,
    buff: BTreeMap<i32, RawEffect>,
    #[serde(rename = "skillIds")]
    skill_ids: BTreeMap<i32, RawEffect>,
}

#[derive(Deserialize)]
struct RawEffectSupplement {
    skill: BTreeMap<i32, RawEffect>,
    buff: BTreeMap<i32, RawEffect>,
}

#[derive(Deserialize)]
struct RawEffect {
    label: String,
    tooltip: String,
    vars: Option<BTreeMap<String, RawVariable>>,
    #[serde(rename = "varsLike")]
    vars_like: Option<i32>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawVariable {
    Label(String),
    Details(RawVariableDetails),
}

#[derive(Deserialize)]
struct RawVariableDetails {
    label: String,
    #[serde(rename = "bool", default)]
    boolean: bool,
    #[serde(rename = "ref", default)]
    buff_reference: bool,
    time: Option<f64>,
    pick: Option<String>,
    mask: Option<String>,
    title: Option<String>,
}
