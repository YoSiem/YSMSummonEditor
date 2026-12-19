//! Read-only game-data tools used by the model during a discussion or proposal.
use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::Deserialize;
use serde_json::{Value, json};
use ysm_core::assistant::Inputs;
use ysm_core::model::{STAT_COUNT, SkillDisplay, Stat};
use ysm_core::scaling::{GrowthModel, ScalingInput};
use ysm_core::skill_tooltip::skill_tooltip_state_ids;
use ysm_core::value::SkillRecord;
use ysm_data::repository::SummonProfile;
use ysm_data::skill_tooltips::SkillTooltipQuery;
use ysm_data::{DataError, Result, SummonRepository};

#[derive(Debug, Default)]
pub struct ResearchResult {
    pub data: Value,
    pub records: BTreeMap<i32, SkillRecord>,
    pub displays: BTreeMap<i32, SkillDisplay>,
    pub states: BTreeMap<i32, (String, SkillRecord)>,
}

pub fn specs() -> Vec<Value> {
    let integer = json!({"type":"integer","minimum":1});
    let tool = |name, description, properties, required: Vec<&str>| {
        json!({
            "name":name,"description":description,"inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}
        })
    };
    vec![
        tool(
            "find_summons",
            "Find comparable combat pets across the entire connected database. Omit filters to compare the selected pet against its form and rarity. Returns base-stat medians, match counts and representative peers covering a strength range. Use inspect_summon for their actual growth and skills.",
            json!({
                "reference_id":integer,"scope":{"type":"string","enum":["peers","catalog"]},"query":{"type":"string","description":"Optional name, ID substring, or key words in the creature's localized feature text."},
                "role":{"type":"string","description":"Words from the role/feature description, e.g. 'magic attack' or 'physical defense'."},
                "tier":{"type":"integer","description":"Numeric SummonResource.rate from the database."},"form":{"type":"integer"},
                "creature_type":{"type":"integer","description":"SummonResource.type, the family code."},"limit":{"type":"integer","minimum":1,"maximum":12},
                "offset":{"type":"integer","minimum":0,"description":"Use catalog scope and offset 0 for the first full catalog page. Then use next_offset."}
            }),
            vec![],
        ),
        tool(
            "inspect_summon",
            "Read a pet's stats, growth coefficients, model-based level projection and skill tree (including random groups). For comparison call with up to four IDs. With no slot see representative rows at different levels; with slot and offset page through that exact tree. Database values exclude unsaved edits.",
            json!({
                "summon_ids":{"type":"array","items":integer,"minItems":1,"maxItems":4},
                "level":{"type":"integer","minimum":1,"maximum":350},"slot":{"type":"integer","minimum":1,"maximum":5},"offset":{"type":"integer","minimum":0}
            }),
            vec![],
        ),
        tool(
            "search_skills",
            "Search SkillResource for donors by localized name/ID or numeric effect_type, across all summons. Returns matching skill IDs. Use inspect_skills to load full templates, effects and states for design.",
            json!({
                "query":{"type":"string"},"effect_type":{"type":"integer"},"limit":{"type":"integer","minimum":1,"maximum":16}
            }),
            vec![],
        ),
        tool(
            "inspect_skills",
            "Load up to six actual donor SkillResource rows, including typed editable columns, nonzero values, effect formulas, parameter masks and referenced StateResource definitions. Makes those donors available for a proposal.",
            json!({
                "skill_ids":{"type":"array","items":integer,"minItems":1,"maxItems":6}
            }),
            vec!["skill_ids"],
        ),
    ]
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Find {
    reference_id: Option<i32>,
    scope: Option<Scope>,
    query: String,
    role: String,
    tier: Option<i32>,
    form: Option<i32>,
    creature_type: Option<i32>,
    limit: Option<usize>,
    offset: Option<usize>,
}

#[derive(Deserialize, PartialEq, Copy, Clone)]
#[serde(rename_all = "lowercase")]
enum Scope {
    Peers,
    Catalog,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct InspectSummon {
    summon_ids: Option<Vec<i32>>,
    level: Option<i32>,
    slot: Option<usize>,
    offset: usize,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Search {
    query: String,
    effect_type: Option<i32>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InspectSkills {
    skill_ids: Vec<i32>,
}

fn invalid(message: impl Into<String>) -> DataError {
    DataError::Invalid(message.into())
}

fn args<T: serde::de::DeserializeOwned>(v: &Value) -> Result<T> {
    serde_json::from_value(v.clone()).map_err(|e| invalid(format!("Invalid tool arguments: {e}")))
}

pub fn run(repo: &mut dyn SummonRepository, name: &str, arguments: &Value, selected_id: i32) -> Result<ResearchResult> {
    let data = match name {
        "find_summons" => find(repo, args(arguments)?, selected_id)?,
        "inspect_summon" => return inspect_summon(repo, args(arguments)?, selected_id),
        "search_skills" => {
            let search: Search = args(arguments)?;
            if search.query.trim().is_empty() && search.effect_type.is_none() {
                return Err(invalid("Supply a name, ID, or effect_type."));
            }
            let limit = search.limit.unwrap_or(10).clamp(1, 16);
            let found = repo.search_skill_donors(&search.query, search.effect_type, limit + 1)?;
            let more = found.len() > limit;
            let displays: BTreeMap<_, _> = found.into_iter().take(limit).map(|d| (d.skill_id, d)).collect();
            return Ok(ResearchResult {
                data: json!({"more_matches":more,"skills":displays.values().map(|d|json!({"id":d.skill_id,"name":d.skill_name})).collect::<Vec<_>>() }),
                displays,
                ..Default::default()
            });
        }
        "inspect_skills" => return inspect_skills(repo, args::<InspectSkills>(arguments)?.skill_ids),
        _ => return Err(invalid(format!("Unknown research tool {name}."))),
    };
    Ok(ResearchResult { data, ..Default::default() })
}

fn clipped(value: &str, limit: usize) -> String {
    value.chars().take(limit).collect()
}

fn profile(p: &SummonProfile) -> Value {
    json!({"id":p.id,"name":p.name,"card_id":p.card_id,"form":p.form,"tier_rate":p.rate,"family_type":p.creature_type,
        "magic_type":p.element,"weapon_type":p.weapon_type,"attack_range":p.attack_range.map(|v|v.normalize().to_string()),
        "feature":p.feature.as_deref().map(|s|clipped(s,175)),"roles_inferred_from_feature":roles(p.feature.as_deref().unwrap_or("")),"base":p.base})
}

// Optional hints derived from localized descriptions; raw family/rarity codes are never guessed.
fn roles(feature: &str) -> Vec<&'static str> {
    let text = feature.to_lowercase();
    let mut tags = Vec::new();
    for (role, words) in [
        ("defense", &["defens", "defenc", "tank", "block rate", "obron"][..]),
        ("healing", &["heal", "recover", "revive", "lecz"][..]),
        ("melee attack", &["melee", "physical attack", "atak fizycz"][..]),
        ("ranged attack", &["ranged", "long range", "from a distance", "dystans"][..]),
        ("control", &["curses", "disturbance", "control", "klątw"][..]),
    ] {
        if words.iter().any(|w| text.contains(w)) {
            tags.push(role);
        }
    }
    if ["magic", "mystic", "magicz"].iter().any(|w| text.contains(w))
        && ["attack", "damage", "destruct", "atak", "obraż"].iter().any(|w| text.contains(w))
    {
        tags.push("magic attack");
    }
    tags
}

fn median_base(items: &[&SummonProfile]) -> Option<[f64; STAT_COUNT]> {
    let count = items.len();
    (!items.is_empty()).then(|| {
        std::array::from_fn(|i| {
            let mut column: Vec<_> = items.iter().map(|p| p.base[i]).collect();
            column.sort_unstable();
            (f64::from(column[(count - 1) / 2]) + f64::from(column[count / 2])) / 2.0
        })
    })
}

fn sum(stats: &[i32; STAT_COUNT]) -> i64 {
    stats.iter().copied().map(i64::from).sum()
}

/// Stat proportions measure role similarity irrespective of total strength.
fn stat_shape(p: &SummonProfile, reference: &SummonProfile) -> i64 {
    let normalize = |s: &[i32; STAT_COUNT]| {
        let total = sum(s).max(1);
        s.map(|x| i64::from(x) * 10000 / total)
    };
    normalize(&p.base).into_iter().zip(normalize(&reference.base)).map(|(a, b)| (a - b).abs()).sum()
}

fn spread<T>(items: &[T], limit: usize) -> Vec<&T> {
    if items.len() <= limit {
        return items.iter().collect();
    }
    if limit == 1 {
        return vec![&items[items.len() / 2]];
    }
    (0..limit).map(|i| &items[i * (items.len() - 1) / (limit - 1)]).collect()
}

fn find(repo: &mut dyn SummonRepository, filter: Find, selected_id: i32) -> Result<Value> {
    let all = repo.summon_profiles(None)?;
    let id = filter.reference_id.unwrap_or(selected_id);
    let reference = all.iter().find(|p| p.id == id);
    let query = filter.query.trim().to_lowercase();
    let role = filter.role.trim().to_lowercase();
    let role_filter = roles(&role);
    let peers = filter.scope.unwrap_or(if query.is_empty() { Scope::Peers } else { Scope::Catalog }) == Scope::Peers;
    if peers && filter.offset.is_some() {
        return Err(invalid("Use catalog scope to enumerate results by offset."));
    }
    if peers && reference.is_none() {
        return Err(DataError::NotFound(format!("Combat summon {id}")));
    }
    let form = filter.form.or_else(|| reference.filter(|_| peers).map(|p| p.form));
    let tier = filter.tier.or_else(|| reference.filter(|_| peers).and_then(|p| p.rate));
    let mut matched: Vec<_> = all
        .iter()
        .filter(|p| {
            if (peers && p.id == id)
                || form.is_some_and(|n| p.form != n)
                || tier.is_some_and(|n| p.rate != Some(n))
                || filter.creature_type.is_some_and(|n| p.creature_type != Some(n))
            {
                return false;
            }
            let feature = p.feature.as_deref().unwrap_or("").to_lowercase();
            let haystack = format!("{} {} {feature}", p.id, p.name.to_lowercase());
            query.split_whitespace().all(|w| haystack.contains(w))
                && (role.split_whitespace().all(|w| feature.contains(w))
                    || (!role_filter.is_empty() && role_filter.iter().all(|tag| roles(&feature).contains(tag))))
        })
        .collect();
    let count = matched.len();
    let medians = median_base(&matched);
    let target_roles = reference.map(|r| roles(r.feature.as_deref().unwrap_or(""))).unwrap_or_default();
    let same_role =
        |p: &SummonProfile| roles(p.feature.as_deref().unwrap_or("")).iter().any(|r| target_roles.contains(r));
    let same_role_pool: Vec<_> = matched.iter().copied().filter(|p| same_role(p)).collect();
    let role_medians = median_base(&same_role_pool);
    let limit = filter.limit.unwrap_or(6).clamp(1, 12);
    let selected = if peers {
        let r = reference.ok_or_else(|| invalid("No peer reference."))?;
        if !same_role_pool.is_empty() {
            matched = same_role_pool.clone();
        }
        matched.sort_by_cached_key(|p| {
            (p.creature_type != r.creature_type, p.weapon_type != r.weapon_type, stat_shape(p, r), p.id)
        });
        // Different colors/skins can have identical stats and jobs. Choose mechanically distinct representatives.
        let mut seen = HashSet::new();
        matched.retain(|p| seen.insert((p.base, p.creature_type, p.weapon_type, p.element, p.feature.as_deref())));
        matched.truncate(limit * 3);
        matched.sort_by_key(|p| (sum(&p.base), p.id));
        spread(&matched, limit).into_iter().map(|p| profile(p)).collect::<Vec<_>>()
    } else if !query.is_empty() {
        matched.sort_by_key(|p| {
            (
                p.id.to_string() != query && p.name.to_lowercase() != query,
                !p.name.to_lowercase().starts_with(&query),
                p.id,
            )
        });
        matched.iter().skip(filter.offset.unwrap_or_default()).take(limit).map(|p| profile(p)).collect()
    } else if let Some(offset) = filter.offset {
        matched.sort_by_key(|p| p.id);
        matched.iter().skip(offset).take(limit).map(|p| profile(p)).collect()
    } else {
        matched.sort_by_key(|p| (p.rate, p.creature_type, sum(&p.base), p.id));
        spread(&matched, limit).into_iter().map(|p| profile(p)).collect()
    };
    let paged = !peers && (filter.offset.is_some() || !query.is_empty());
    let next = filter.offset.unwrap_or_default().saturating_add(limit);
    Ok(json!({"scope":if peers{"peers"}else{"catalog"},"reference":reference.map(profile),"matching_forms":count,
        "next_offset":(paged && next<count).then_some(next),
        "filters":{"form":form,"tier_rate":tier,"family_type":filter.creature_type,"role":filter.role},
        "stat_order":Stat::ALL.map(Stat::label),"matching_base_median":medians,
        "matching_reference_role":same_role_pool.len(),"role_base_median":role_medians,"summons":selected,
        "broaden_search":(peers && same_role_pool.len()<3).then_some("For more comparisons, search scope=catalog with the same form and role but omit tier. Distinguish other tiers from direct peers.")}))
}

fn check_ids(ids: &[i32], max: usize) -> Result<()> {
    if ids.is_empty() || ids.len() > max || ids.iter().any(|id| *id <= 0) {
        return Err(invalid(format!("Supply 1–{max} positive IDs.")));
    }
    Ok(())
}

fn inspect_summon(repo: &mut dyn SummonRepository, opts: InspectSummon, selected_id: i32) -> Result<ResearchResult> {
    let ids = opts.summon_ids.unwrap_or_else(|| vec![selected_id]);
    check_ids(&ids, 4)?;
    if opts.slot.is_some_and(|s| !(1..=5).contains(&s)) || (opts.offset > 0 && opts.slot.is_none()) {
        return Err(invalid("Use a slot from 1 through 5 when paging tree rows."));
    }
    let model = repo.growth_model();
    let mut summons = Vec::new();
    let mut displays = BTreeMap::new();
    for id in ids {
        let s = repo.summon_by_id(id)?.ok_or_else(|| DataError::NotFound(format!("Summon {id}")))?;
        let mut snap = repo.stat_scaling(id)?;
        if model == GrowthModel::Aurumis {
            snap.stage_bonuses.retain(|b| b.lookup_id == id);
        }
        let levels = match opts.level {
            Some(n) if (1..=model.max_level()).contains(&n) => vec![n],
            Some(_) => return Err(invalid(format!("Supported levels are 1–{}.", model.max_level()))),
            None => match s.form {
                0 | 1 => vec![1, 50],
                2 => vec![50, 100],
                _ => vec![100, 150, 200],
            },
        };
        let projection: BTreeMap<_, _> = levels
            .into_iter()
            .map(|level| {
                let result = model.calculate(&ScalingInput {
                    level,
                    enhance_stage: 0,
                    enhance_amplify: &Default::default(),
                    snapshot: &snap,
                });
                (level, result.rows.iter().map(|row| row.final_value).collect::<Vec<_>>())
            })
            .collect();
        let growth: BTreeMap<_, _> = snap
            .stage_bonuses
            .iter()
            .map(|row| (row.stage_index, row.values.map(|n| n.normalize().to_string())))
            .collect();
        let mut trees = Vec::new();
        let mut skill_ids = BTreeSet::new();
        let mut group_ids = BTreeSet::new();
        for (i, tree) in s
            .skill_tree_ids
            .into_iter()
            .enumerate()
            .filter(|(i, tree)| *tree > 0 && opts.slot.is_none_or(|s| s == i + 1))
        {
            let rows = repo.skill_tree_entries(tree)?;
            let sampled =
                if opts.slot.is_some() { rows.iter().skip(opts.offset).take(24).collect() } else { spread(&rows, 5) };
            let rows_out: Vec<_> = sampled
                .into_iter()
                .map(|r| {
                    skill_ids.insert(r.skill_id);
                    if r.skill_group_id > 0 {
                        group_ids.insert(r.skill_group_id);
                    }
                    json!([r.skill_id, r.lv, r.job_lv, r.min_skill_lv, r.max_skill_lv, r.skill_group_id])
                })
                .collect();
            trees.push(json!({"slot":i+1,"tree_id":tree,"total_rows":rows.len(),"rows":rows_out}));
        }
        let groups = repo.random_groups(&group_ids.into_iter().collect::<Vec<_>>())?;
        let mut candidates = BTreeMap::new();
        for (id, group) in groups {
            let available = group.skill_ids();
            let sample = if opts.slot.is_some() {
                available.to_vec()
            } else {
                spread(available, 4).into_iter().copied().collect()
            };
            skill_ids.extend(&sample);
            candidates.insert(id, json!({"count":available.len(),"skill_ids":sample}));
        }
        let found = repo.skill_display(&skill_ids.into_iter().filter(|n| *n > 0).collect::<Vec<_>>())?;
        let names: BTreeMap<_, _> = found.iter().map(|(id, s)| (*id, s.skill_name.clone())).collect();
        displays.extend(found);
        let p = repo.summon_profiles(Some(id))?.into_iter().next();
        summons.push(json!({"id":id,"name":s.summon_name,"profile":p.as_ref().map(profile),
            "card_id":s.card_id,"evolve_target":s.evolve_target,"base":snap.base_stats.values,"growth":growth,
            "projected_stats":projection,"trees":trees,"groups":candidates,"skill_names":names}));
    }
    Ok(ResearchResult {
        data: json!({"growth_model":format!("{model:?}"),"projection":"Unenhanced stats for this form, excluding equipment and skills.",
        "stat_order":Stat::ALL.map(Stat::label),"row_order":["skill_id","required_level","job_level","min_skill_level","max_skill_level","group_id"],"summons":summons}),
        displays,
        ..Default::default()
    })
}

fn inspect_skills(repo: &mut dyn SummonRepository, ids: Vec<i32>) -> Result<ResearchResult> {
    check_ids(&ids, 6)?;
    let mut input = Inputs::default();
    input.displays.extend(repo.skill_display(&ids)?);
    let mut states = BTreeSet::new();
    for id in ids.into_iter().collect::<BTreeSet<_>>() {
        let record = repo.skill_template(id)?;
        states.extend(skill_tooltip_state_ids(&record));
        input.records.insert(id, record);
    }
    if !states.is_empty() {
        input.states.extend(
            repo.skill_tooltip_data(&SkillTooltipQuery { states: states.into_iter().collect(), ..Default::default() })?
                .states,
        );
    }
    let data = ysm_core::assistant::donor_details(&input);
    Ok(ResearchResult { data, records: input.records, displays: input.displays, states: input.states })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ysm_data::{InMemoryRepository, SettingsStore, SqlRepository};

    #[test]
    fn demo_research_discovers_real_peers_and_loads_donors_and_trees() {
        let mut repo = InMemoryRepository::demo();
        let peers = run(&mut repo, "find_summons", &json!({}), 1013).unwrap().data;
        assert!(peers["matching_forms"].as_u64().unwrap() > 1);
        assert!(peers["summons"].as_array().unwrap().iter().all(|s| s["id"] != 1013 && s["form"] == 3));
        assert_eq!(peers["matching_base_median"].as_array().unwrap().len(), 7);
        let inspect = run(&mut repo, "inspect_summon", &json!({"summon_ids":[1013,1023],"slot":1,"level":120}), 1013)
            .unwrap()
            .data;
        assert_eq!(inspect["summons"][0]["projected_stats"]["120"].as_array().unwrap().len(), 7);
        assert_eq!(inspect["summons"][1]["trees"][0]["slot"], 1);
        let effects = run(&mut repo, "search_skills", &json!({"effect_type":107}), 1013).unwrap();
        assert!(!effects.displays.is_empty());
        let result = run(&mut repo, "inspect_skills", &json!({"skill_ids":[40023]}), 1013).unwrap();
        assert!(result.records.contains_key(&40023));
        assert!(result.data["skills"][0]["mechanics"].is_string());
        assert!(!result.data.to_string().contains("script_text"));
        assert!(run(&mut repo, "inspect_skills", &json!({"skill_ids":[40023],"sql":"SELECT 1"}), 1013).is_err());
    }

    #[test]
    #[ignore = "reads real combat profiles, skill donors, growth and tree rows from local MariaDB"]
    fn live_research_finds_same_tier_peers_and_their_mechanics() {
        let mut repo = SqlRepository::new(SettingsStore::at_default_location().load().unwrap().database).unwrap();
        let peers = run(&mut repo, "find_summons", &json!({"reference_id":3603}), 3603).unwrap().data;
        let rows = peers["summons"].as_array().unwrap();
        assert!(rows.len() >= 3);
        assert!(rows.iter().all(|s| s["form"] == 3 && s["tier_rate"] == 3 && s["id"] != 3603));
        assert!(
            rows.iter().all(|s| s["roles_inferred_from_feature"].as_array().unwrap().contains(&json!("magic attack")))
        );
        let avalanche = run(&mut repo, "find_summons", &json!({"reference_id":1803}), 1803).unwrap().data;
        let closest = &avalanche["summons"][0];
        assert!(closest["roles_inferred_from_feature"].as_array().unwrap().contains(&json!("defense")));
        let tanks = run(&mut repo, "find_summons", &json!({"scope":"catalog","form":3,"role":"tank","limit":4}), 1803)
            .unwrap()
            .data;
        let tanks = tanks["summons"].as_array().unwrap();
        assert!(
            tanks.len() >= 2
                && tanks
                    .iter()
                    .all(|s| s["roles_inferred_from_feature"].as_array().unwrap().contains(&json!("defense")))
        );
        eprintln!(
            "Avalanche peers: {}",
            avalanche["summons"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|s| s["name"].as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
        let id = rows.last().unwrap()["id"].as_i64().unwrap();
        let inspect = run(&mut repo, "inspect_summon", &json!({"summon_ids":[3603,id],"level":175}), 3603).unwrap();
        assert_eq!(inspect.data["growth_model"], "Aurumis");
        assert_ne!(inspect.data["summons"][0]["projected_stats"]["175"], Value::Null);
        let search = run(&mut repo, "search_skills", &json!({"query":"Unity","limit":3}), 3603).unwrap();
        let donors: Vec<i32> = search.displays.keys().copied().take(2).collect();
        assert_eq!(donors.len(), 2);
        let skills = run(&mut repo, "inspect_skills", &json!({"skill_ids":donors}), 3603).unwrap();
        assert_eq!(skills.records.len(), 2);
        assert!(!skills.states.is_empty());
        let effect = skills
            .records
            .values()
            .next()
            .unwrap()
            .field("effect_type")
            .unwrap()
            .value
            .to_string()
            .parse::<i32>()
            .unwrap();
        let by_effect = run(&mut repo, "search_skills", &json!({"effect_type":effect,"limit":3}), 3603).unwrap();
        assert!(!by_effect.displays.is_empty());
        eprintln!(
            "Naga: {} matching tier 3 form 3 peers, sampled {:?}; resolved {} Unity states.",
            peers["matching_forms"],
            rows.iter().map(|s| s["name"].as_str()).collect::<Vec<_>>(),
            skills.states.len()
        );
    }
}
