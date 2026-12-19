use std::collections::HashMap;

use ysm_core::commit::{CommitRequest, CommitResult};
use ysm_core::model::{
    CreatureEnhance, LevelBonusUsage, RandomGroupUsage, SkillDisplay, SkillTreeEntry, SkillUsage, StatScalingSnapshot,
    StatUsage, SummonListFilter, SummonListItem, TreeUsage,
};
use ysm_core::random_group::RandomSkillGroup;
use ysm_core::value::SkillRecord;

use crate::Result;
use crate::skill_tooltips::{SkillTooltipData, SkillTooltipQuery};

/// Upper bound on skill search results.
pub const SKILL_SEARCH_LIMIT: usize = 300;

/// Comparable combat forms, with optional classifications read from SummonResource.
#[derive(Debug)]
pub struct SummonProfile {
    pub id: i32,
    pub name: String,
    pub card_id: i32,
    pub form: i32,
    pub feature: Option<String>,
    pub rate: Option<i32>,
    pub creature_type: Option<i32>,
    pub element: Option<i32>,
    pub weapon_type: Option<i32>,
    pub attack_range: Option<rust_decimal::Decimal>,
    pub base: [i32; ysm_core::model::STAT_COUNT],
}

/// Read and write access to summon data.
///
/// Methods block; callers run them off the UI thread. Lookups by a list of
/// IDs return an empty result for an empty list without touching the database.
pub trait SummonRepository: Send {
    fn target_label(&self) -> String {
        "in-memory".into()
    }

    /// Revalidate a reviewed request under the same transaction that writes it.
    fn commit_reviewed(
        &mut self,
        _prepare: &mut dyn FnMut(&mut dyn SummonRepository) -> Result<CommitRequest>,
    ) -> Result<CommitResult> {
        Err(crate::DataError::Invalid("Transactional review unavailable for this repository.".into()))
    }
    /// Verifies the connection and returns a short description of the server.
    fn test_connection(&mut self) -> Result<String>;

    fn summon_by_id(&mut self, summon_id: i32) -> Result<Option<SummonListItem>>;
    fn summon_creation_context(
        &mut self,
        _template_id: i32,
    ) -> Result<ysm_core::summon_creation::SummonCreationContext> {
        Err(crate::DataError::Invalid("Summon templates unavailable in this repository.".into()))
    }
    fn summons_by_card_id(&mut self, card_id: i32) -> Result<Vec<SummonListItem>>;
    fn search_summons(&mut self, filter: &SummonListFilter) -> Result<Vec<SummonListItem>>;

    fn growth_model(&self) -> ysm_core::scaling::GrowthModel {
        ysm_core::scaling::GrowthModel::Legacy
    }

    /// All combat forms (or only the specified ID), independent of UI search filters.
    fn summon_profiles(&mut self, id: Option<i32>) -> Result<Vec<SummonProfile>> {
        let summons = match id {
            Some(id) => self.summon_by_id(id)?.into_iter().collect(),
            None => self.search_summons(&SummonListFilter::default())?,
        };
        summons
            .into_iter()
            .filter(|s| !s.is_riding_only)
            .map(|s| {
                let stats = self.stat_scaling(s.summon_id)?;
                Ok(SummonProfile {
                    id: s.summon_id,
                    name: s.summon_name,
                    form: s.form,
                    card_id: s.card_id,
                    feature: s.feature_text,
                    rate: None,
                    creature_type: None,
                    element: None,
                    weapon_type: None,
                    attack_range: None,
                    base: stats.base_stats.values,
                })
            })
            .collect()
    }

    /// Rows of one skill tree, ordered by level then skill ID.
    fn skill_tree_entries(&mut self, skill_tree_id: i32) -> Result<Vec<SkillTreeEntry>>;

    fn stat_scaling(&mut self, summon_id: i32) -> Result<StatScalingSnapshot>;
    fn creature_enhance(&mut self) -> Result<Vec<CreatureEnhance>>;

    /// The full `SkillResource` row with column types.
    fn skill_record(&mut self, skill_id: i32) -> Result<SkillRecord>;
    fn skill_edit_record(&mut self, skill_id: i32) -> Result<SkillRecord> {
        self.skill_record(skill_id)
    }
    /// A source row suitable for insertion with a new ID, excluding generated columns.
    fn skill_template(&mut self, skill_id: i32) -> Result<SkillRecord> {
        self.skill_record(skill_id)
    }
    fn skill_display(&mut self, skill_ids: &[i32]) -> Result<HashMap<i32, SkillDisplay>>;
    fn skill_tooltip_data(&mut self, _query: &SkillTooltipQuery) -> Result<SkillTooltipData> {
        Ok(SkillTooltipData::default())
    }
    fn string_values(&mut self, codes: &[i32]) -> Result<HashMap<i32, String>> {
        Ok(self.skill_tooltip_data(&SkillTooltipQuery { extra_strings: codes.to_vec(), ..Default::default() })?.strings)
    }
    /// Skills whose ID or name contains `text`; an exact ID match comes first.
    fn search_skills(&mut self, text: &str, limit: usize) -> Result<Vec<SkillDisplay>>;

    /// Search donors by name/ID, optionally restricted to an actual effect handler.
    fn search_skill_donors(&mut self, text: &str, effect_type: Option<i32>, limit: usize) -> Result<Vec<SkillDisplay>> {
        if effect_type.is_some() {
            return Err(crate::DataError::Invalid("Skill effect search unavailable.".into()));
        }
        self.search_skills(text, limit)
    }

    fn random_groups(&mut self, group_ids: &[i32]) -> Result<HashMap<i32, RandomSkillGroup>>;
    /// One past the highest group ID used by any group or tree row.
    fn next_assistant_ids(&mut self) -> Result<(i32, i32)> {
        Err(crate::DataError::Invalid("Assistant ID allocation unavailable.".into()))
    }

    fn next_random_group_id(&mut self) -> Result<i32>;

    fn skill_usage(&mut self, skill_ids: &[i32]) -> Result<Vec<SkillUsage>>;
    fn tree_usage(&mut self, skill_tree_ids: &[i32]) -> Result<Vec<TreeUsage>>;
    fn stat_usage(&mut self, stat_ids: &[i32]) -> Result<Vec<StatUsage>>;
    fn level_bonus_usage(&mut self, bonus_ids: &[i32]) -> Result<Vec<LevelBonusUsage>>;
    fn random_group_usage(&mut self, group_ids: &[i32]) -> Result<Vec<RandomGroupUsage>>;

    /// Applies the whole request atomically.
    fn commit(&mut self, request: &CommitRequest) -> Result<CommitResult>;
}
