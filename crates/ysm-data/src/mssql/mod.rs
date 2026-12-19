//! SQL Server and MariaDB implementations of [`SummonRepository`].
//!
//! The repository owns a single-threaded tokio runtime and one lazily opened
//! connection, so its blocking methods can be called from a plain worker
//! thread. A connection that failed or sat idle is transparently reopened.

mod cells;
mod commit;
mod queries;
mod read;

#[cfg(test)]
mod mariadb_tests;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use tiberius::{AuthMethod, Client, Config, EncryptionLevel};
use tokio::net::TcpStream;
use tokio::runtime::Runtime;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};
use ysm_core::commit::{CommitRequest, CommitResult, is_updatable_skill_column, tree_slot_column};
use ysm_core::model::{
    CreatureEnhance, LevelBonusUsage, RandomGroupUsage, SkillDisplay, SkillTreeEntry, SkillUsage, StatScalingSnapshot,
    StatUsage, SummonListFilter, SummonListItem, TreeUsage,
};
use ysm_core::random_group::RandomSkillGroup;
use ysm_core::value::SkillRecord;

use self::read::{ReadClient, connect_mariadb, mariadb_error};
use crate::settings::{DatabaseEngine, DbSettings};
use crate::skill_tooltips::{SkillTooltipData, SkillTooltipQuery};
use crate::{DataError, Result, SummonRepository};

type SqlClient = Client<Compat<TcpStream>>;
type SqlResult<T> = std::result::Result<T, tiberius::error::Error>;

/// A connection unused for this long is checked before being trusted again.
const IDLE_CHECK_AFTER: Duration = Duration::from_secs(30);

/// How long the repository waits for the server before giving up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timeouts {
    /// Opening the TCP connection, and separately the TDS login.
    pub connect: Duration,
    /// Each server round-trip of a query or statement.
    pub command: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self { connect: Duration::from_secs(10), command: Duration::from_secs(30) }
    }
}

pub struct SqlRepository {
    runtime: Runtime,
    settings: DbSettings,
    timeouts: Timeouts,
    client: Option<ReadClient>,
    last_used: Instant,
    guarded: bool,
}

pub type MssqlRepository = SqlRepository;

impl SqlRepository {
    /// Creates the repository. No connection is opened until the first query.
    pub fn new(settings: DbSettings) -> Result<Self> {
        Self::with_timeouts(settings, Timeouts::default())
    }

    pub fn with_timeouts(settings: DbSettings, timeouts: Timeouts) -> Result<Self> {
        if !settings.is_configured() {
            return Err(DataError::NotConfigured);
        }
        let runtime = tokio::runtime::Builder::new_current_thread().enable_io().enable_time().build()?;
        Ok(Self { runtime, settings, timeouts, client: None, last_used: Instant::now(), guarded: false })
    }

    /// Runs one database operation, opening the connection first when needed.
    fn run<T>(&mut self, operation: impl AsyncFnOnce(&mut ReadClient) -> Result<T>) -> Result<T> {
        let Self { runtime, settings, timeouts, client, last_used, guarded } = self;
        runtime.block_on(async {
            if let Some(existing) = client.as_mut()
                && !*guarded
                && last_used.elapsed() > IDLE_CHECK_AFTER
                && !existing.is_alive().await
            {
                *client = None;
            }

            let connection = match client {
                Some(connection) => connection,
                None => {
                    if *guarded {
                        return Err(DataError::Connection("The reviewed transaction lost its connection.".into()));
                    }
                    let connection = match settings.engine {
                        DatabaseEngine::SqlServer => {
                            ReadClient::SqlServer(Box::new(connect(settings, *timeouts).await?), timeouts.command)
                        }
                        DatabaseEngine::MariaDb => ReadClient::MariaDb(Box::new(connect_mariadb(settings, *timeouts)?)),
                    };
                    client.insert(connection)
                }
            };
            let outcome = operation(connection).await;
            *last_used = Instant::now();

            outcome.inspect_err(|failure| {
                // Errors reported by the server leave the connection usable. After anything
                // else it is out of sync with the server and must not be reused.
                if failure.is_connection_problem() {
                    *client = None;
                }
            })
        })
    }
}

/// Sorts a driver error into "the server said no" versus "the connection is gone".
fn classify(error: &tiberius::error::Error, command_timeout: Duration) -> DataError {
    use tiberius::error::Error;
    match error {
        Error::Server(_) => DataError::Query(describe(error)),
        Error::Io { kind: std::io::ErrorKind::TimedOut, .. } => {
            DataError::Timeout(format!("no response within {} s; the connection was closed", command_timeout.as_secs()))
        }
        _ => DataError::Connection(describe(error)),
    }
}

async fn connect(settings: &DbSettings, timeouts: Timeouts) -> Result<SqlClient> {
    let host = normalize_host(&settings.server);
    let mut config = Config::new();
    config.host(&host);
    config.port(settings.effective_port());
    config.database(settings.database.trim());
    config.authentication(AuthMethod::sql_server(settings.user_id.trim(), &settings.password));
    config.application_name("YSM Summon Editor");
    config.command_timeout(Some(timeouts.command));
    // True plaintext. `EncryptionLevel::Off` still TLS-wraps the login packet, which
    // fails on macOS against many LAN SQL Server installs (`connection closed via error`).
    config.encryption(EncryptionLevel::NotSupported);
    if settings.trust_server_certificate {
        config.trust_cert();
    }

    let address = config.get_addr();
    let tcp = tokio::time::timeout(timeouts.connect, TcpStream::connect(&address))
        .await
        .map_err(|_| DataError::Connection(format!("timed out connecting to {address}")))?
        .map_err(|error| DataError::Connection(format!("{address}: {error}")))?;
    tcp.set_nodelay(true).map_err(|error| DataError::Connection(error.to_string()))?;

    tokio::time::timeout(timeouts.connect, Client::connect(config, tcp.compat_write()))
        .await
        .map_err(|_| DataError::Connection(format!("timed out logging in to {address}")))?
        .map_err(|error| DataError::Connection(describe(&error)))
}

/// Strips the parts of an ADO server name that only make sense to SqlClient.
///
/// The port is always given explicitly, so an instance name is redundant.
fn normalize_host(server: &str) -> String {
    let server = server.trim();
    let server = server.strip_prefix("tcp:").unwrap_or(server);
    let host = server.split(['\\', ',']).next().unwrap_or(server).trim();
    match host {
        "." | "(local)" | "" => "localhost".to_owned(),
        other => other.to_owned(),
    }
}

fn describe(error: &tiberius::error::Error) -> String {
    match error {
        tiberius::error::Error::Server(token) => {
            format!("{} (SQL error {}, line {})", token.message(), token.code(), token.line())
        }
        other => other.to_string(),
    }
}

/// Rejects requests that cannot be expressed in SQL before a transaction is opened.
fn validate(request: &CommitRequest) -> Result<()> {
    for insert in &request.skill_inserts {
        insert.validate().map_err(DataError::Invalid)?;
    }
    match request.trees.iter().find(|t| t.clone_if_shared && tree_slot_column(t.slot).is_none()) {
        Some(tree) => Err(DataError::Invalid(format!("Tree slot must be in range 1..5, got {}.", tree.slot))),
        None => Ok(()),
    }
}

impl SummonRepository for SqlRepository {
    fn target_label(&self) -> String {
        format!("{} {}", self.settings.engine.label(), self.settings.display_target())
    }

    fn commit_reviewed(
        &mut self,
        prepare: &mut dyn FnMut(&mut dyn SummonRepository) -> Result<CommitRequest>,
    ) -> Result<CommitResult> {
        self.run(async |c| {
            c.simple_query("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE").await?;
            c.simple_query(if c.is_mariadb() { "START TRANSACTION" } else { "BEGIN TRANSACTION" }).await?;
            Ok(())
        })?;
        self.guarded = true;
        let result = prepare(self).and_then(|request| self.commit(&request)).and_then(|result| {
            self.run(async |c| {
                c.simple_query("COMMIT").await?;
                Ok(())
            })?;
            Ok(result)
        });
        if result.is_err() && self.client.is_some() {
            let rollback = self.run(async |c| {
                c.simple_query("ROLLBACK").await?;
                Ok(())
            });
            if rollback.is_err() {
                self.client = None;
            }
        }
        self.guarded = false;
        // SQL Server's isolation level survives COMMIT. Release this connection after a guarded write.
        if self.settings.engine == DatabaseEngine::SqlServer {
            self.client = None;
        }
        result
    }
    fn test_connection(&mut self) -> Result<String> {
        self.run(async |c| queries::server_version(c).await)
    }

    fn summon_by_id(&mut self, summon_id: i32) -> Result<Option<SummonListItem>> {
        self.run(async |c| queries::summon_by_id(c, summon_id).await)
    }

    fn summon_creation_context(
        &mut self,
        template_id: i32,
    ) -> Result<ysm_core::summon_creation::SummonCreationContext> {
        self.run(async |c| queries::summon_creation_context(c, template_id).await)
    }

    fn summons_by_card_id(&mut self, card_id: i32) -> Result<Vec<SummonListItem>> {
        self.run(async |c| queries::summons_by_card_id(c, card_id).await)
    }

    fn search_summons(&mut self, filter: &SummonListFilter) -> Result<Vec<SummonListItem>> {
        self.run(async |c| queries::search_summons(c, filter).await)
    }

    fn growth_model(&self) -> ysm_core::scaling::GrowthModel {
        match self.settings.engine {
            DatabaseEngine::MariaDb => ysm_core::scaling::GrowthModel::Aurumis,
            DatabaseEngine::SqlServer => ysm_core::scaling::GrowthModel::Legacy,
        }
    }

    fn summon_profiles(&mut self, id: Option<i32>) -> Result<Vec<crate::repository::SummonProfile>> {
        self.run(async |c| queries::summon_profiles(c, id).await)
    }

    fn skill_tree_entries(&mut self, skill_tree_id: i32) -> Result<Vec<SkillTreeEntry>> {
        self.run(async |c| queries::skill_tree_entries(c, skill_tree_id).await)
    }

    fn stat_scaling(&mut self, summon_id: i32) -> Result<StatScalingSnapshot> {
        self.run(async |c| queries::stat_scaling(c, summon_id).await)?
            .ok_or_else(|| DataError::NotFound(format!("Summon {summon_id}")))
    }

    fn creature_enhance(&mut self) -> Result<Vec<CreatureEnhance>> {
        self.run(async |c| queries::creature_enhance(c).await)
    }

    fn skill_record(&mut self, skill_id: i32) -> Result<SkillRecord> {
        self.run(async |c| queries::skill_record(c, skill_id).await)?
            .ok_or_else(|| DataError::NotFound(format!("Skill {skill_id}")))
    }

    fn skill_edit_record(&mut self, skill_id: i32) -> Result<SkillRecord> {
        self.run(async |client| queries::editable_skill(client, skill_id, false).await)?
            .ok_or_else(|| DataError::NotFound(format!("Skill {skill_id}")))
    }

    fn skill_tooltip_data(&mut self, query: &SkillTooltipQuery) -> Result<SkillTooltipData> {
        self.run(async |client| queries::skill_tooltip_data(client, query).await)
    }
    fn string_values(&mut self, codes: &[i32]) -> Result<HashMap<i32, String>> {
        if codes.is_empty() {
            return Ok(HashMap::new());
        }
        self.run(async |client| queries::tooltip_strings(client, codes.to_vec()).await)
    }

    fn skill_template(&mut self, skill_id: i32) -> Result<SkillRecord> {
        self.run(async |c| queries::skill_template(c, skill_id).await)?
            .ok_or_else(|| DataError::NotFound(format!("Skill template {skill_id}")))
    }

    fn skill_display(&mut self, skill_ids: &[i32]) -> Result<HashMap<i32, SkillDisplay>> {
        if skill_ids.is_empty() {
            return Ok(HashMap::new());
        }
        self.run(async |c| queries::skill_display(c, skill_ids).await)
    }

    fn search_skills(&mut self, text: &str, limit: usize) -> Result<Vec<SkillDisplay>> {
        self.search_skill_donors(text, None, limit)
    }

    fn search_skill_donors(&mut self, text: &str, effect_type: Option<i32>, limit: usize) -> Result<Vec<SkillDisplay>> {
        self.run(async |c| queries::search_skills(c, text, effect_type, limit).await)
    }

    fn random_groups(&mut self, group_ids: &[i32]) -> Result<HashMap<i32, RandomSkillGroup>> {
        if group_ids.is_empty() {
            return Ok(HashMap::new());
        }
        self.run(async |c| queries::random_groups(c, group_ids).await)
    }

    fn next_assistant_ids(&mut self) -> Result<(i32, i32)> {
        self.run(async |c| queries::next_assistant_ids(c).await)
    }

    fn next_random_group_id(&mut self) -> Result<i32> {
        self.run(async |c| queries::next_random_group_id(c).await)
    }

    fn skill_usage(&mut self, skill_ids: &[i32]) -> Result<Vec<SkillUsage>> {
        if skill_ids.is_empty() {
            return Ok(Vec::new());
        }
        self.run(async |c| queries::skill_usage(c, skill_ids).await)
    }

    fn tree_usage(&mut self, skill_tree_ids: &[i32]) -> Result<Vec<TreeUsage>> {
        if skill_tree_ids.is_empty() {
            return Ok(Vec::new());
        }
        self.run(async |c| queries::tree_usage(c, skill_tree_ids).await)
    }

    fn stat_usage(&mut self, stat_ids: &[i32]) -> Result<Vec<StatUsage>> {
        if stat_ids.is_empty() {
            return Ok(Vec::new());
        }
        self.run(async |c| queries::stat_usage(c, stat_ids).await)
    }

    fn level_bonus_usage(&mut self, bonus_ids: &[i32]) -> Result<Vec<LevelBonusUsage>> {
        if bonus_ids.is_empty() {
            return Ok(Vec::new());
        }
        self.run(async |c| queries::level_bonus_usage(c, bonus_ids).await)
    }

    fn random_group_usage(&mut self, group_ids: &[i32]) -> Result<Vec<RandomGroupUsage>> {
        if group_ids.is_empty() {
            return Ok(Vec::new());
        }
        self.run(async |c| queries::random_group_usage(c, group_ids).await)
    }

    fn commit(&mut self, request: &CommitRequest) -> Result<CommitResult> {
        use mysql::prelude::Queryable;

        validate(request)?;
        let guarded = self.guarded;
        self.run(async |client| match client {
            ReadClient::SqlServer(client, timeout) => {
                let result =
                    if guarded { commit::apply(client, request).await } else { commit::commit(client, request).await };
                result.map_err(|error| classify(&error, *timeout))
            }
            ReadClient::MariaDb(client) => {
                let sql = ysm_core::sql_script::mariadb_write_block(request, !guarded);
                client.query_drop(sql).map_err(mariadb_error)?;
                Ok(CommitResult {
                    inserted_summons: request.summon_inserts.len(),
                    inserted_strings: request.string_inserts.len(),
                    updated_trees: request.trees.len(),
                    inserted_skills: request.skill_inserts.len(),
                    updated_skills: request
                        .skills
                        .iter()
                        .filter(|skill| skill.changes.iter().any(is_updatable_skill_column))
                        .count(),
                    updated_random_groups: request.random_groups.iter().filter(|group| group.group_id > 0).count(),
                })
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ysm_core::commit::TreeCommit;

    #[test]
    fn host_is_normalized_for_a_plain_tcp_connection() {
        assert_eq!(normalize_host(" 10.0.0.5 "), "10.0.0.5");
        assert_eq!(normalize_host("tcp:db.example,1433"), "db.example");
        assert_eq!(normalize_host("HOST\\SQLEXPRESS"), "HOST");
        assert_eq!(normalize_host("."), "localhost");
        assert_eq!(normalize_host("(local)"), "localhost");
    }

    #[test]
    fn unconfigured_settings_are_rejected_without_connecting() {
        assert!(matches!(MssqlRepository::new(DbSettings::default()), Err(DataError::NotConfigured)));
    }

    #[test]
    fn clone_into_an_invalid_slot_is_rejected_up_front() {
        let tree = |slot, clone| TreeCommit {
            summon_id: 1,
            slot,
            original_tree_id: 1,
            entries: Vec::new(),
            clone_if_shared: clone,
        };
        assert!(validate(&CommitRequest { trees: vec![tree(5, true)], ..Default::default() }).is_ok());
        assert!(validate(&CommitRequest { trees: vec![tree(6, false)], ..Default::default() }).is_ok());
        assert!(validate(&CommitRequest { trees: vec![tree(6, true)], ..Default::default() }).is_err());
    }

    fn settings_for(port: u16) -> DbSettings {
        DbSettings {
            server: "127.0.0.1".into(),
            port: i32::from(port),
            database: "db".into(),
            user_id: "user".into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_server_that_never_answers_is_a_connection_problem_within_the_timeout() {
        // Accepts the TCP connection and then stays silent, like a hung server.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let timeouts = Timeouts { connect: Duration::from_millis(300), command: Duration::from_millis(300) };
        let mut repo = MssqlRepository::with_timeouts(settings_for(port), timeouts).unwrap();

        let started = Instant::now();
        let error = repo.test_connection().unwrap_err();

        assert!(error.is_connection_problem(), "{error}");
        assert!(error.to_string().contains("timed out logging in"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(5), "gave up after {:?}", started.elapsed());
        drop(listener);
    }

    #[test]
    fn a_closed_port_is_a_connection_problem() {
        // Bind and immediately release a port so nothing is listening on it.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut repo = MssqlRepository::new(settings_for(port)).unwrap();

        let error = repo.search_summons(&SummonListFilter::default()).unwrap_err();
        assert!(matches!(error, DataError::Connection(_)), "{error}");
    }

    #[test]
    fn driver_errors_are_classified() {
        let timed_out = tiberius::error::Error::Io { kind: std::io::ErrorKind::TimedOut, message: "deadline".into() };
        let broken = tiberius::error::Error::Io { kind: std::io::ErrorKind::ConnectionReset, message: "reset".into() };
        let protocol = tiberius::error::Error::Protocol("bad token".into());
        let command = Duration::from_secs(30);

        assert!(matches!(classify(&timed_out, command), DataError::Timeout(message) if message.contains("30 s")));
        assert!(matches!(classify(&broken, command), DataError::Connection(_)));
        assert!(matches!(classify(&protocol, command), DataError::Connection(_)));
    }

    /// Smoke test against a real database. Run with
    /// `YSM_MSSQL_TEST_CONNECTION="Server=...;Database=...;User Id=...;Password=..." cargo test -- --ignored`.
    #[test]
    #[ignore = "needs a live MSSQL database"]
    fn live_database_smoke_test() {
        let connection_string =
            std::env::var("YSM_MSSQL_TEST_CONNECTION").expect("set YSM_MSSQL_TEST_CONNECTION to run this test");
        let settings = crate::env_local::parse_connection_string(&connection_string).expect("valid connection string");
        let mut repo = MssqlRepository::new(settings).unwrap();

        println!("server: {}", repo.test_connection().unwrap());
        let summons = repo.search_summons(&SummonListFilter::default()).unwrap();
        assert!(!summons.is_empty());

        let bundle = crate::loader::load_chain(&mut repo, &summons[0]).unwrap();
        println!("chain: {:?}", bundle.chain.summon_ids());
        assert!(repo.next_random_group_id().unwrap() >= 1);
        assert!(!repo.search_skills("", 5).unwrap().is_empty());
    }
}
