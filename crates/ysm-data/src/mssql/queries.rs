//! Read queries shared by the SQL Server and MariaDB repositories.

use std::collections::{HashMap, HashSet};

use rust_decimal::Decimal;
use ysm_core::evolution::growth_depth;
use ysm_core::model::{
    CreatureEnhance, LevelBonusStage, LevelBonusUsage, RandomGroupUsage, STAT_COUNT, SkillDisplay, SkillTreeEntry,
    SkillUsage, StatBlock, StatScalingSnapshot, StatUsage, SummonListFilter, SummonListItem, TreeUsage,
};
use ysm_core::random_group::RandomSkillGroup;
use ysm_core::skill_tooltip::{
    FORMULA_OFFSET, TOOLTIP_STRING_IDS, TooltipResourceKind, formula_string_ids, state_tooltip_reference_id,
};
use ysm_core::value::{FieldKind, SkillField, SkillRecord};

use super::cells::{Cells, cell_field, cell_string};
use super::read::{ReadClient, ReadRow};
use crate::Result;
use crate::skill_tooltips::{SkillTooltipData, SkillTooltipQuery};

const SUMMON_PROJECTION: &str = "
    SELECT
        s.[id] AS SummonId,
        COALESCE(sn.[value], CONCAT('Summon ', s.[id])) AS SummonName,
        cn.[value] AS CardName,
        s.[card_id] AS CardId,
        s.[evolve_target] AS EvolveTarget,
        s.[form] AS Form,
        s.[is_riding_only] AS IsRidingOnly,
        s.[face_file_name] AS FaceFileName,
        s.[illust_file_name] AS IllustFileName,
        sf.[value] AS FeatureText,
        s.[stat_id] AS StatId,
        s.[skill_tree1_id] AS SkillTree1Id,
        s.[skill_tree2_id] AS SkillTree2Id,
        s.[skill_tree3_id] AS SkillTree3Id,
        s.[skill_tree4_id] AS SkillTree4Id,
        s.[skill_tree5_id] AS SkillTree5Id
    FROM [SummonResource] s
    LEFT JOIN [StringResource] sn ON s.[name_id] = sn.[code]
    LEFT JOIN [StringResource] sf ON s.[text_feature_id] = sf.[code]
    LEFT JOIN [ItemResource] ir ON s.[card_id] = ir.[id]
    LEFT JOIN [StringResource] cn ON ir.[name_id] = cn.[code]
";

const SUMMON_SLOTS: &str = "
    SELECT id, name_id, skill_tree1_id AS skill_tree_id, 1 AS slot_index FROM SummonResource
    UNION ALL SELECT id, name_id, skill_tree2_id, 2 FROM SummonResource
    UNION ALL SELECT id, name_id, skill_tree3_id, 3 FROM SummonResource
    UNION ALL SELECT id, name_id, skill_tree4_id, 4 FROM SummonResource
    UNION ALL SELECT id, name_id, skill_tree5_id, 5 FROM SummonResource
";

/// Renders IDs as a literal list for `IN (...)`. Safe: the values are integers.
pub(super) fn in_list(ids: &[i32]) -> String {
    ids.iter().map(i32::to_string).collect::<Vec<_>>().join(", ")
}

fn summon(row: ReadRow) -> SummonListItem {
    let mut c = Cells::new(row.values.into_iter());
    SummonListItem {
        summon_id: c.i32(),
        summon_name: c.string(),
        card_name: c.opt_string(),
        card_id: c.i32(),
        evolve_target: c.i32(),
        form: c.i32(),
        is_riding_only: c.bool(),
        face_file_name: c.opt_string(),
        illust_file_name: c.opt_string(),
        feature_text: c.opt_string(),
        stat_id: c.i32(),
        skill_tree_ids: std::array::from_fn(|_| c.i32()),
    }
}

pub(super) async fn server_version(client: &mut ReadClient) -> Result<String> {
    let row = client.simple_query("SELECT @@VERSION;").await?.into_iter().next();
    let version = row.map(|row| Cells::new(row.values.into_iter()).string()).unwrap_or_default();
    Ok(version.lines().next().unwrap_or("SQL Server").trim().to_owned())
}

pub(super) async fn summon_by_id(client: &mut ReadClient, summon_id: i32) -> Result<Option<SummonListItem>> {
    let sql = format!("{SUMMON_PROJECTION} WHERE s.[id] = @P1;");
    Ok(client.query(sql, &[&summon_id]).await?.into_iter().next().map(summon))
}

pub(super) async fn summons_by_card_id(client: &mut ReadClient, card_id: i32) -> Result<Vec<SummonListItem>> {
    let sql = format!("{SUMMON_PROJECTION} WHERE s.[card_id] = @P1 ORDER BY s.[id] ASC;");
    let rows = client.query(sql, &[&card_id]).await?;
    Ok(rows.into_iter().map(summon).collect())
}

pub(super) async fn summon_profiles(
    client: &mut ReadClient,
    id: Option<i32>,
) -> Result<Vec<crate::repository::SummonProfile>> {
    let schema = template_columns(client, "SummonResource").await?;
    let fields = ["rate", "type", "magic_type", "weapon_type", "attack_range"]
        .map(|col| {
            if schema.iter().any(|name| name.eq_ignore_ascii_case(col)) { format!("s.[{col}]") } else { "NULL".into() }
        })
        .join(", ");
    let stats = ysm_core::model::Stat::ALL.map(|s| format!("st.[{}]", s.column())).join(", ");
    let filter = id.map(|id| format!(" AND s.[id] = {id}")).unwrap_or_default();
    let sql = format!(
        "SELECT s.[id], COALESCE(n.[value], CONCAT('Summon ',s.[id])), s.[card_id], s.[form], f.[value],
        {fields}, {stats} FROM SummonResource s LEFT JOIN StringResource n ON n.[code] = s.[name_id]
        LEFT JOIN StringResource f ON f.[code] = s.[text_feature_id] LEFT JOIN StatResource st ON st.[id] = s.[stat_id]
        WHERE s.[is_riding_only] = 0{filter} ORDER BY s.[id]"
    );
    Ok(client
        .simple_query(sql)
        .await?
        .into_iter()
        .map(|row| {
            let mut c = Cells::new(row.values.into_iter());
            crate::repository::SummonProfile {
                id: c.i32(),
                name: c.string(),
                card_id: c.i32(),
                form: c.i32(),
                feature: c.opt_string(),
                rate: c.opt_i32(),
                creature_type: c.opt_i32(),
                element: c.opt_i32(),
                weapon_type: c.opt_i32(),
                attack_range: c.opt_decimal(),
                base: std::array::from_fn(|_| c.i32()),
            }
        })
        .collect())
}

pub(super) async fn search_summons(client: &mut ReadClient, filter: &SummonListFilter) -> Result<Vec<SummonListItem>> {
    // @P1 IncludeNonForm1, @P2 IncludeRidingOnly, @P3 ShowAllEvolutions,
    // @P4 SearchText, @P5 ExactSummonId, @P6 SearchLike
    // A match on an earlier stage also counts for the final stage of its three-stage chain.
    let sql = format!(
        "WITH PreviousMatches AS (
            SELECT COALESCE(NULLIF(next_stage.[evolve_target], 0), next_stage.[id]) AS FinalId,
                   previous.[card_id] AS CardId,
                   MAX(CASE WHEN previous.[id] = @P5 THEN 1 ELSE 0 END) AS ExactMatch
            FROM [SummonResource] previous
            INNER JOIN [SummonResource] next_stage
                ON previous.[evolve_target] = next_stage.[id] AND previous.[card_id] = next_stage.[card_id]
            LEFT JOIN [StringResource] previous_name ON previous.[name_id] = previous_name.[code]
            WHERE @P3 = 0 AND @P4 <> '' AND previous.[evolve_target] <> 0
              AND (
                previous.[id] = @P5
                OR CAST(previous.[id] AS nvarchar(32)) LIKE @P6
                OR COALESCE(previous_name.[value], '') LIKE @P6
              )
            GROUP BY COALESCE(NULLIF(next_stage.[evolve_target], 0), next_stage.[id]), previous.[card_id]
        )
        {SUMMON_PROJECTION}
        LEFT JOIN PreviousMatches pm ON pm.FinalId = s.[id] AND pm.CardId = s.[card_id]
        WHERE (@P1 = 1 OR s.[form] = 1)
          AND (@P2 = 1 OR s.[is_riding_only] = 0)
          AND (@P3 = 1 OR s.[evolve_target] = 0)
          AND (
            @P4 = ''
            OR (@P5 IS NOT NULL AND s.[id] = @P5)
            OR CAST(s.[id] AS nvarchar(32)) LIKE @P6
            OR COALESCE(sn.[value], '') LIKE @P6
            OR COALESCE(cn.[value], '') LIKE @P6
            OR pm.FinalId IS NOT NULL
          )
        ORDER BY
            CASE WHEN s.[id] = @P5 OR pm.ExactMatch = 1 THEN 0 ELSE 1 END,
            s.[id] ASC;"
    );

    let search = filter.search_text.trim();
    let exact_id: Option<i32> = search.parse().ok();
    let like = format!("%{search}%");
    let rows = client
        .query(
            sql,
            &[
                &filter.include_non_form1,
                &filter.include_riding_only,
                &filter.show_all_evolutions,
                &search,
                &exact_id,
                &like.as_str(),
            ],
        )
        .await?;
    Ok(rows.into_iter().map(summon).collect())
}

pub(super) async fn skill_tree_entries(client: &mut ReadClient, skill_tree_id: i32) -> Result<Vec<SkillTreeEntry>> {
    const SQL: &str = "
        SELECT
            skill_tree_id AS SkillTreeId,
            skill_id AS SkillId,
            skill_group_id AS SkillGroupId,
            min_skill_lv AS MinSkillLv,
            max_skill_lv AS MaxSkillLv,
            lv AS Lv,
            job_lv AS JobLv,
            need_skill_id_1 AS NeedSkillId1,
            need_skill_lv_1 AS NeedSkillLv1,
            need_skill_id_2 AS NeedSkillId2,
            need_skill_lv_2 AS NeedSkillLv2,
            need_skill_id_3 AS NeedSkillId3,
            need_skill_lv_3 AS NeedSkillLv3,
            cenhance_min AS CEnhanceMin,
            cenhance_max AS CEnhanceMax,
            {jp_ratio} AS JpRatio
        FROM SkillTreeResource
        WHERE skill_tree_id = @P1
        ORDER BY lv ASC, skill_id ASC;";

    let jp_ratio = if client.is_mariadb() { "jp_ratio" } else { "1" };
    let rows = client.query(SQL.replace("{jp_ratio}", jp_ratio), &[&skill_tree_id]).await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let mut c = Cells::new(row.values.into_iter());
            let mut entry = SkillTreeEntry {
                skill_tree_id: c.i32(),
                skill_id: c.i32(),
                skill_group_id: c.i32(),
                min_skill_lv: c.i32(),
                max_skill_lv: c.i32(),
                lv: c.i32(),
                job_lv: c.i32(),
                need_skill_id: [0; 3],
                need_skill_lv: [0; 3],
                cenhance_min: 0,
                cenhance_max: 0,
                jp_ratio: Decimal::ONE,
            };
            for i in 0..3 {
                entry.need_skill_id[i] = c.i32();
                entry.need_skill_lv[i] = c.i32();
            }
            entry.cenhance_min = c.i32();
            entry.cenhance_max = c.i32();
            entry.jp_ratio = c.decimal();
            entry
        })
        .collect())
}

/// Returns `None` when the summon does not exist.
pub(super) async fn stat_scaling(client: &mut ReadClient, summon_id: i32) -> Result<Option<StatScalingSnapshot>> {
    const SUMMON_SQL: &str = "
        SELECT TOP 1
            s.[id] AS SummonId,
            s.[stat_id] AS StatId,
            s.[form] AS EvolveType
        FROM [SummonResource] s
        WHERE s.[id] = @P1;";

    const STAT_SQL: &str = "
        SELECT TOP 1
            sr.[id] AS Id,
            sr.[str] AS Str,
            sr.[vit] AS Vit,
            sr.[dex] AS Dex,
            sr.[agi] AS Agi,
            sr.[int] AS [Int],
            sr.[men] AS Men,
            sr.[luk] AS Luk
        FROM [StatResource] sr
        WHERE sr.[id] = @P1;";

    let Some(row) = client.query(SUMMON_SQL, &[&summon_id]).await?.into_iter().next() else {
        return Ok(None);
    };
    let mut c = Cells::new(row.values.into_iter());
    let (summon_id, stat_id, evolve_type) = (c.i32(), c.i32(), c.i32());
    let depth = growth_depth(evolve_type);
    let lookup_ids: Vec<i32> = (1..=depth).map(|stage_index| summon_id - (depth - stage_index)).collect();

    let base_stats = match client.query(STAT_SQL, &[&stat_id]).await?.into_iter().next() {
        Some(row) => {
            let mut c = Cells::new(row.values.into_iter());
            StatBlock { id: c.i32(), values: std::array::from_fn(|_| c.i32()) }
        }
        None => StatBlock::zero(stat_id),
    };

    let bonus_sql = format!(
        "
        SELECT
            b.[id] AS LookupId,
            CAST(b.[str] AS decimal(18,6)) AS Str,
            CAST(b.[vit] AS decimal(18,6)) AS Vit,
            CAST(b.[dex] AS decimal(18,6)) AS Dex,
            CAST(b.[agi] AS decimal(18,6)) AS Agi,
            CAST(b.[int] AS decimal(18,6)) AS [Int],
            CAST(b.[men] AS decimal(18,6)) AS Men,
            CAST(b.[luk] AS decimal(18,6)) AS Luk
        FROM [CreatureLevelBonus] b
        WHERE b.[id] IN ({});",
        in_list(&lookup_ids)
    );
    let mut bonuses: HashMap<i32, [Decimal; STAT_COUNT]> = HashMap::new();
    for row in client.simple_query(bonus_sql).await? {
        let mut c = Cells::new(row.values.into_iter());
        bonuses.insert(c.i32(), std::array::from_fn(|_| c.decimal()));
    }

    let stage_bonuses = (1..=depth)
        .zip(lookup_ids)
        .map(|(stage_index, lookup_id)| {
            let stored = bonuses.get(&lookup_id);
            LevelBonusStage {
                stage_index,
                lookup_id,
                values: stored.copied().unwrap_or([Decimal::ZERO; STAT_COUNT]),
                exists_in_db: stored.is_some(),
            }
        })
        .collect();

    Ok(Some(StatScalingSnapshot { summon_id, stat_id, evolve_type, growth_depth: depth, base_stats, stage_bonuses }))
}

pub(super) async fn creature_enhance(client: &mut ReadClient) -> Result<Vec<CreatureEnhance>> {
    const SQL: &str = "
        SELECT
            ce.[enhance_level] AS EnhanceLevel,
            CAST(ce.[stat_amplify] AS decimal(18,6)) AS StatAmplify,
            ce.[card_durability] AS CardDurability,
            ce.[slot_amount] AS SlotAmount,
            ce.[jp_addition] AS JpAddition
        FROM [CreatureEnhance] ce
        ORDER BY ce.[enhance_level] ASC;";

    let rows = client.simple_query(SQL).await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let mut c = Cells::new(row.values.into_iter());
            CreatureEnhance { enhance_level: c.i32(), stat_amplify: c.decimal() }
        })
        .collect())
}

/// Returns `None` when the skill does not exist.
pub(super) async fn skill_record(client: &mut ReadClient, skill_id: i32) -> Result<Option<SkillRecord>> {
    const SQL: &str = "SELECT TOP 1 * FROM SkillResource WHERE id = @P1;";

    let Some(row) = client.query(SQL, &[&skill_id]).await?.into_iter().next() else {
        return Ok(None);
    };
    Ok(Some(resource_record(row, skill_id)))
}

fn resource_record(row: ReadRow, id: i32) -> SkillRecord {
    let fields = row
        .names
        .into_iter()
        .zip(row.values)
        .map(|(name, cell)| {
            let (kind, value) = cell_field(&cell);
            SkillField { name, kind, value }
        })
        .collect();
    SkillRecord { skill_id: id, fields }
}

pub(super) async fn tooltip_strings(client: &mut ReadClient, mut ids: Vec<i32>) -> Result<HashMap<i32, String>> {
    ids.retain(|id| *id > 0);
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let sql = format!("SELECT [code], [value] FROM [StringResource] WHERE [code] IN ({})", in_list(&ids));
    let rows = client.simple_query(sql).await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let mut cells = Cells::new(row.values.into_iter());
            let id = cells.i32();
            cells.opt_string().map(|text| (id, text))
        })
        .collect())
}

async fn state_row(client: &mut ReadClient, id: i32) -> Result<Option<SkillRecord>> {
    let rows = client.query("SELECT TOP 1 * FROM [StateResource] WHERE [state_id] = @P1", &[&id]).await?;
    Ok(rows.into_iter().next().map(|row| resource_record(row, id)))
}

async fn find_name_id(client: &mut ReadClient, kind: TooltipResourceKind, id: i32) -> Result<Option<i32>> {
    let sql = match kind {
        TooltipResourceKind::Item => "SELECT TOP 1 [name_id] FROM [ItemResource] WHERE [id] = @P1",
        TooltipResourceKind::Skill => "SELECT TOP 1 [text_id] FROM [SkillResource] WHERE [id] = @P1",
        TooltipResourceKind::State => "SELECT TOP 1 [text_id] FROM [StateResource] WHERE [state_id] = @P1",
    };
    let rows = client.query(sql, &[&id]).await?;
    Ok(rows.into_iter().next().map(|row| Cells::new(row.values.into_iter()).i32()).filter(|id| *id > 0))
}

pub(super) async fn skill_tooltip_data(client: &mut ReadClient, query: &SkillTooltipQuery) -> Result<SkillTooltipData> {
    let mut data = SkillTooltipData::default();
    let mut string_ids = TOOLTIP_STRING_IDS.to_vec();
    string_ids.extend([query.template_id, query.name_id]);
    string_ids.extend(query.extra_strings.iter().copied());
    if query.enchant_skill_id > 0 {
        data.enchant_skill = skill_record(client, query.enchant_skill_id).await?;
    }
    let effect_ids = std::iter::once(query.effect_type).chain(data.enchant_skill.as_ref().map(|record| {
        record.field("effect_type").and_then(|field| field.value.to_string().parse().ok()).unwrap_or_default()
    }));
    let formulas: Vec<_> =
        effect_ids.filter(|effect| *effect >= 0).filter_map(|effect| FORMULA_OFFSET.checked_add(effect)).collect();
    string_ids.extend(formulas.iter().copied());

    let mut references = query.formula_resources.clone();
    if query.item_id > 0 && !references.contains(&(TooltipResourceKind::Item, query.item_id)) {
        references.push((TooltipResourceKind::Item, query.item_id));
    }
    for (kind, id) in references {
        if let Some(name_id) = find_name_id(client, kind, id).await? {
            data.formula_name_ids.insert((kind, id), name_id);
            string_ids.push(name_id);
        }
    }

    let mut pending_states = query.states.clone();
    let mut seen = HashSet::new();
    let mut states = Vec::new();
    while let Some(id) = pending_states.pop() {
        if id > 0
            && seen.insert(id)
            && let Some(record) = state_row(client, id).await?
        {
            pending_states.extend(state_tooltip_reference_id(&record));
            let name_id = record.field("text_id").and_then(|field| field.value.to_string().parse().ok()).unwrap_or(0);
            let tip_id = record.field("tooltip_id").and_then(|field| field.value.to_string().parse().ok()).unwrap_or(0);
            string_ids.extend([name_id, tip_id]);
            states.push((id, name_id, record));
        }
    }

    data.strings = tooltip_strings(client, string_ids).await?;
    let formula_labels = formulas
        .iter()
        .filter_map(|id| data.strings.get(id))
        .flat_map(|formula| formula_string_ids(formula))
        .filter(|id| !data.strings.contains_key(id))
        .collect();
    data.strings.extend(tooltip_strings(client, formula_labels).await?);
    for (id, name_id, record) in states {
        let name = data.strings.get(&name_id).cloned().unwrap_or_else(|| format!("State {id}"));
        data.states.insert(id, (name, record));
    }
    data.item_name = data
        .formula_name_ids
        .get(&(TooltipResourceKind::Item, query.item_id))
        .and_then(|id| data.strings.get(id))
        .cloned();
    if query.include_state_index {
        let rows = client
            .simple_query(
                "SELECT s.[state_id], sr.[value] FROM [StateResource] s
             LEFT JOIN [StringResource] sr ON sr.[code] = s.[text_id] ORDER BY s.[state_id]",
            )
            .await?;
        data.state_names = rows
            .into_iter()
            .map(|row| {
                let mut cells = Cells::new(row.values.into_iter());
                let id = cells.i32();
                let name = cells.opt_string().unwrap_or_else(|| format!("State {id}"));
                (id, name)
            })
            .collect();
    }
    Ok(data)
}

pub(super) async fn skill_template(client: &mut ReadClient, skill_id: i32) -> Result<Option<SkillRecord>> {
    editable_skill(client, skill_id, true).await
}

pub(super) async fn editable_skill(
    client: &mut ReadClient,
    skill_id: i32,
    for_insert: bool,
) -> Result<Option<SkillRecord>> {
    let Some(mut record) = skill_record(client, skill_id).await? else {
        return Ok(None);
    };
    let metadata: HashMap<_, _> = if client.is_mariadb() {
        client
            .simple_query("SHOW COLUMNS FROM SkillResource;")
            .await?
            .iter()
            .filter_map(|row| {
                let name = cell_string(row.values.first()?)?.to_ascii_lowercase();
                let column_type = cell_string(row.values.get(1)?)?;
                let extra = cell_string(row.values.get(5)?)?.to_ascii_uppercase();
                let generated = extra.contains(" GENERATED") || extra.contains("AUTO_INCREMENT");
                let decimal = column_type.strip_prefix("decimal(").and_then(|suffix| {
                    let (size, _) = suffix.split_once(')')?;
                    let (precision, scale) = size.split_once(',')?;
                    Some(FieldKind::FixedDecimal { precision: precision.parse().ok()?, scale: scale.parse().ok()? })
                });
                Some((name, (generated, decimal)))
            })
            .collect()
    } else {
        client
            .simple_query(
                "SELECT [name], [precision], [scale], CASE WHEN is_computed = 1 OR is_identity = 1
                 OR generated_always_type <> 0 OR system_type_id = 189 THEN 1 ELSE 0 END
                 FROM sys.columns WHERE object_id = OBJECT_ID(N'SkillResource');",
            )
            .await?
            .into_iter()
            .map(|row| {
                let mut cells = Cells::new(row.values.into_iter());
                let name = cells.string().to_ascii_lowercase();
                let precision = cells.i32() as u8;
                let scale = cells.i32() as u8;
                (name, (cells.bool(), Some(FieldKind::FixedDecimal { precision, scale })))
            })
            .collect()
    };
    record.fields.retain_mut(|field| {
        let Some(&(generated, decimal)) = metadata.get(&field.name.to_ascii_lowercase()) else { return true };
        if generated && !field.name.eq_ignore_ascii_case("id") {
            field.kind = FieldKind::Unsupported;
            return !for_insert;
        }
        if let Some(kind) = decimal
            && field.kind == FieldKind::Decimal
        {
            field.kind = kind;
        }
        true
    });
    Ok(Some(record))
}

fn skill_display_row(row: ReadRow) -> SkillDisplay {
    let mut c = Cells::new(row.values.into_iter());
    SkillDisplay {
        skill_id: c.i32(),
        skill_name: c.string(),
        icon_file_name: c.opt_string(),
        tooltip_markup: c.opt_string(),
    }
}

pub(super) async fn skill_display(client: &mut ReadClient, skill_ids: &[i32]) -> Result<HashMap<i32, SkillDisplay>> {
    if skill_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let sql = format!(
        "
        SELECT
            s.id AS SkillId,
            COALESCE(name_sr.value, CONCAT('Skill ', s.id)) AS SkillName,
            NULLIF(LTRIM(RTRIM(s.icon_file_name)), '') AS IconFileName,
            tip_sr.value AS TooltipMarkup
        FROM SkillResource s
        LEFT JOIN StringResource name_sr ON s.text_id = name_sr.code
        LEFT JOIN StringResource tip_sr ON s.tooltip_id = tip_sr.code
        WHERE s.id IN ({});",
        in_list(skill_ids)
    );
    let rows = client.simple_query(sql).await?;
    Ok(rows.into_iter().map(skill_display_row).map(|d| (d.skill_id, d)).collect())
}

pub(super) async fn search_skills(
    client: &mut ReadClient,
    text: &str,
    effect_type: Option<i32>,
    limit: usize,
) -> Result<Vec<SkillDisplay>> {
    // @P1 Limit, @P2 SearchText, @P3 ExactSkillId, @P4 SearchLike
    const SQL: &str = "
        SELECT TOP (@P1)
            s.[id] AS SkillId,
            COALESCE(name_sr.[value], CONCAT('Skill ', s.[id])) AS SkillName,
            NULLIF(LTRIM(RTRIM(s.[icon_file_name])), '') AS IconFileName,
            tip_sr.[value] AS TooltipMarkup
        FROM [SkillResource] s
        LEFT JOIN [StringResource] name_sr ON s.[text_id] = name_sr.[code]
        LEFT JOIN [StringResource] tip_sr ON s.[tooltip_id] = tip_sr.[code]
        WHERE
            (@P5 IS NULL OR s.[effect_type] = @P5) AND (@P2 = ''
            OR (@P3 IS NOT NULL AND s.[id] = @P3)
            OR CAST(s.[id] AS nvarchar(32)) LIKE @P4
            OR COALESCE(name_sr.[value], '') LIKE @P4)
        ORDER BY
            CASE WHEN @P3 IS NOT NULL AND s.[id] = @P3 THEN 0 ELSE 1 END,
            s.[id] ASC;";

    let search = text.trim();
    let exact_id: Option<i32> = search.parse().ok();
    let like = format!("%{search}%");
    let limit = limit.clamp(1, crate::repository::SKILL_SEARCH_LIMIT) as i32;
    let rows = client.query(SQL, &[&limit, &search, &exact_id, &like.as_str(), &effect_type]).await?;
    Ok(rows.into_iter().map(skill_display_row).collect())
}

pub(super) async fn random_groups(
    client: &mut ReadClient,
    group_ids: &[i32],
) -> Result<HashMap<i32, RandomSkillGroup>> {
    if group_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let sql = format!(
        "
        SELECT
            r.[sid] AS GroupId,
            r.[use_code] AS UseCode,
            r.[skill_id_1] AS SkillId1,
            r.[skill_id_2] AS SkillId2,
            r.[skill_id_3] AS SkillId3,
            r.[skill_id_4] AS SkillId4,
            r.[skill_id_5] AS SkillId5,
            r.[skill_id_6] AS SkillId6,
            r.[skill_id_7] AS SkillId7,
            r.[skill_id_8] AS SkillId8,
            r.[skill_id_9] AS SkillId9,
            r.[skill_id_10] AS SkillId10,
            r.[skill_id_11] AS SkillId11,
            r.[skill_id_12] AS SkillId12,
            r.[skill_id_13] AS SkillId13,
            r.[skill_id_14] AS SkillId14,
            r.[skill_id_15] AS SkillId15
        FROM [SummonRandomSkillResource] r
        WHERE r.[sid] IN ({});",
        in_list(group_ids)
    );
    let rows = client.simple_query(sql).await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let mut c = Cells::new(row.values.into_iter());
            let (group_id, use_code) = (c.i32(), c.i32());
            let group = RandomSkillGroup::from_db_row(group_id, use_code, std::array::from_fn(|_| c.i32()));
            (group_id, group)
        })
        .collect())
}

pub(super) async fn next_assistant_ids(client: &mut ReadClient) -> Result<(i32, i32)> {
    let sql = "SELECT (SELECT COALESCE(MAX([id]),0) FROM [SkillResource]), (SELECT COALESCE(MAX([code]),0) FROM [StringResource]);";
    let row = client
        .simple_query(sql)
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| crate::DataError::Invalid("No ID ranges available".into()))?;
    let mut cells = Cells::new(row.values.into_iter());
    let next = |id: i32| {
        id.max(0).checked_add(1).ok_or_else(|| crate::DataError::Invalid("Resource ID range exhausted".into()))
    };
    Ok((next(cells.i32())?, next(cells.i32())?))
}

pub(super) async fn next_random_group_id(client: &mut ReadClient) -> Result<i32> {
    const SQL: &str = "
        SELECT COALESCE(MAX(v.[id]), 0) + 1
        FROM (
            SELECT r.[sid] AS [id] FROM [SummonRandomSkillResource] r
            UNION ALL
            SELECT s.[skill_group_id] AS [id]
            FROM [SkillTreeResource] s
            WHERE s.[skill_group_id] > 0
        ) v;";

    let row = client.simple_query(SQL).await?.into_iter().next();
    Ok(row.map(|row| Cells::new(row.values.into_iter()).i32()).unwrap_or(1).max(1))
}

pub(super) async fn skill_usage(client: &mut ReadClient, skill_ids: &[i32]) -> Result<Vec<SkillUsage>> {
    if skill_ids.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "
        SELECT
            st.skill_id AS SkillId,
            st.skill_tree_id AS SkillTreeId,
            s.id AS SummonId,
            COALESCE(sr.value, CONCAT('Summon ', s.id)) AS SummonName
        FROM SkillTreeResource st
        INNER JOIN SummonResource s
            ON st.skill_tree_id IN (s.skill_tree1_id, s.skill_tree2_id, s.skill_tree3_id, s.skill_tree4_id, s.skill_tree5_id)
        LEFT JOIN StringResource sr ON s.name_id = sr.code
        WHERE st.skill_id IN ({})
        ORDER BY st.skill_id, s.id;",
        in_list(skill_ids)
    );
    let rows = client.simple_query(sql).await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let mut c = Cells::new(row.values.into_iter());
            SkillUsage { skill_id: c.i32(), skill_tree_id: c.i32(), summon_id: c.i32(), summon_name: c.string() }
        })
        .collect())
}

pub(super) async fn tree_usage(client: &mut ReadClient, skill_tree_ids: &[i32]) -> Result<Vec<TreeUsage>> {
    if skill_tree_ids.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "
        SELECT slots.id AS SummonId,
               COALESCE(sr.value, CONCAT('Summon ', slots.id)) AS SummonName,
               slots.skill_tree_id AS SkillTreeId,
               slots.slot_index AS TreeSlotIndex
        FROM ({SUMMON_SLOTS}) slots
        LEFT JOIN StringResource sr ON slots.name_id = sr.code
        WHERE slots.skill_tree_id IN ({})
        ORDER BY slots.skill_tree_id, slots.id;",
        in_list(skill_tree_ids)
    );
    let rows = client.simple_query(sql).await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let mut c = Cells::new(row.values.into_iter());
            let (summon_id, summon_name) = (c.i32(), c.string());
            TreeUsage { skill_tree_id: c.i32(), summon_id, summon_name, tree_slot: c.i32() }
        })
        .collect())
}

pub(super) async fn stat_usage(client: &mut ReadClient, stat_ids: &[i32]) -> Result<Vec<StatUsage>> {
    if stat_ids.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "
        SELECT
            s.[stat_id] AS StatId,
            s.[id] AS SummonId,
            COALESCE(sr.[value], CONCAT('Summon ', s.[id])) AS SummonName
        FROM [SummonResource] s
        LEFT JOIN [StringResource] sr ON s.[name_id] = sr.[code]
        WHERE s.[stat_id] IN ({})
        ORDER BY s.[stat_id], s.[id];",
        in_list(stat_ids)
    );
    let rows = client.simple_query(sql).await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let mut c = Cells::new(row.values.into_iter());
            StatUsage { stat_id: c.i32(), summon_id: c.i32(), summon_name: c.string() }
        })
        .collect())
}

pub(super) async fn level_bonus_usage(client: &mut ReadClient, bonus_ids: &[i32]) -> Result<Vec<LevelBonusUsage>> {
    if bonus_ids.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "
        SELECT b.bonus_id, b.id, COALESCE(sr.[value], CONCAT('Summon ', b.id)), b.stage_index
        FROM (
            SELECT depth_map.id, depth_map.name_id, stages.stage_index,
                   depth_map.id - (depth_map.growth_depth - stages.stage_index) AS bonus_id
            FROM (
                SELECT id, name_id,
                       CASE WHEN form <= 1 THEN 1 WHEN form = 2 THEN 2 ELSE 3 END AS growth_depth
                FROM SummonResource
            ) depth_map
            CROSS JOIN (SELECT 1 AS stage_index UNION ALL SELECT 2 UNION ALL SELECT 3) stages
            WHERE stages.stage_index <= depth_map.growth_depth
        ) b
        LEFT JOIN StringResource sr ON b.name_id = sr.code
        WHERE b.bonus_id IN ({})
        ORDER BY b.bonus_id, b.id, b.stage_index;",
        in_list(bonus_ids)
    );
    let rows = client.simple_query(sql).await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let mut c = Cells::new(row.values.into_iter());
            LevelBonusUsage { bonus_id: c.i32(), summon_id: c.i32(), summon_name: c.string(), stage_index: c.i32() }
        })
        .collect())
}

pub(super) async fn random_group_usage(client: &mut ReadClient, group_ids: &[i32]) -> Result<Vec<RandomGroupUsage>> {
    if group_ids.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "
        SELECT
            s.[skill_group_id] AS GroupId,
            s.[skill_tree_id] AS SkillTreeId,
            slots.id AS SummonId,
            COALESCE(sr.[value], CONCAT('Summon ', slots.id)) AS SummonName,
            slots.slot_index AS TreeSlotIndex
        FROM SkillTreeResource s
        INNER JOIN ({SUMMON_SLOTS}) slots ON slots.skill_tree_id = s.skill_tree_id
        LEFT JOIN StringResource sr ON slots.name_id = sr.code
        WHERE s.skill_group_id IN ({})
        ORDER BY s.skill_group_id, slots.id, slots.slot_index;",
        in_list(group_ids)
    );
    let rows = client.simple_query(sql).await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let mut c = Cells::new(row.values.into_iter());
            RandomGroupUsage {
                group_id: c.i32(),
                skill_tree_id: c.i32(),
                summon_id: c.i32(),
                summon_name: c.string(),
                tree_slot: c.i32(),
            }
        })
        .collect())
}

pub(super) async fn summon_creation_context(
    client: &mut ReadClient,
    template_id: i32,
) -> Result<ysm_core::summon_creation::SummonCreationContext> {
    use ysm_core::summon_creation::{SummonColumns, SummonCreationContext};
    let template = summon_by_id(client, template_id)
        .await?
        .ok_or_else(|| crate::DataError::NotFound(format!("Summon template {template_id}")))?;
    let mut tree_max = String::from("SELECT MAX(skill_tree_id) AS n FROM SkillTreeResource");
    for slot in 1..=5 {
        tree_max.push_str(&format!(" UNION ALL SELECT MAX(skill_tree{slot}_id) FROM SummonResource"));
    }
    let sql=format!("SELECT
      (SELECT MAX(n) FROM (SELECT MAX(id) AS n FROM SummonResource UNION ALL SELECT MAX(id) FROM CreatureLevelBonus UNION ALL SELECT MAX(evolve_target) FROM SummonResource) ids),
      (SELECT MAX(n) FROM (SELECT MAX(id) AS n FROM ItemResource UNION ALL SELECT MAX(card_id) FROM SummonResource) cards),
      (SELECT MAX(n) FROM (SELECT MAX(id) AS n FROM StatResource UNION ALL SELECT MAX(stat_id) FROM SummonResource) stats),
      (SELECT MAX(n) FROM ({tree_max}) trees), (SELECT MAX(code) FROM StringResource)");
    let row = client
        .simple_query(sql)
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| crate::DataError::Invalid("Summon ID ranges unavailable.".into()))?;
    let mut cells = Cells::new(row.values.into_iter());
    let mut next = || {
        cells
            .i32()
            .max(0)
            .checked_add(1)
            .ok_or_else(|| crate::DataError::Invalid("Resource ID range exhausted.".into()))
    };
    Ok(SummonCreationContext {
        next_summon_id: next()?,
        next_card_id: next()?,
        next_stat_id: next()?,
        next_tree_id: next()?,
        next_string_code: next()?,
        columns: SummonColumns {
            summon: template_columns(client, "SummonResource").await?,
            card: if template.card_id > 0 { template_columns(client, "ItemResource").await? } else { Vec::new() },
            tree: template_columns(client, "SkillTreeResource").await?,
        },
        template,
    })
}

// Only fixed application table names reach this query. Generated values are supplied by the database.
async fn template_columns(client: &mut ReadClient, table: &'static str) -> Result<Vec<String>> {
    if client.is_mariadb() {
        let rows = client.simple_query(format!("SHOW COLUMNS FROM {table}")).await?;
        Ok(rows
            .iter()
            .filter_map(|row| {
                let extra = cell_string(row.values.get(5)?)?.to_ascii_uppercase();
                (!extra.contains(" GENERATED") && !extra.contains("AUTO_INCREMENT"))
                    .then(|| cell_string(row.values.first()?))
                    .flatten()
            })
            .collect())
    } else {
        let sql = format!(
            "SELECT name FROM sys.columns WHERE object_id = OBJECT_ID(N'{table}') AND is_computed = 0 AND is_identity = 0 AND generated_always_type = 0 AND system_type_id <> 189 ORDER BY column_id"
        );
        Ok(client.simple_query(sql).await?.iter().filter_map(|row| cell_string(row.values.first()?)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_lists_are_rendered_as_plain_integers() {
        assert_eq!(in_list(&[3, -1, 40062]), "3, -1, 40062");
        assert_eq!(in_list(&[]), "");
    }
}
