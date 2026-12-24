use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sqlx::SqlitePool;

use tokio_util::sync::CancellationToken;

use crate::db::connection::{self, ConnectionRecord, DriverConfig};
use crate::db::limits::HiddenColumn;
use crate::drivers::bigquery::{BigQuerySession, Estimate};
use crate::drivers::postgres::{Edits, Gate, Plan, PostgresSession};
use crate::drivers::{
    Column, Index, Preview, QueryPlan, QueryResult, Reading, Risk, SchemaDiagram, SchemaTree,
    TableDefinition, TableKeys, TablePage, TableShape, TransactionState, Trial,
};
use crate::error::AppError;
use crate::secrets::SecretStore;

/// An enum rather than a trait: the set of drivers is closed, and the compiler
/// says when one was left out of an operation.
pub enum Session {
    Postgres(PostgresSession),
    BigQuery(BigQuerySession),
}

/// What BigQuery does not do yet.
fn not_yet(what: &str) -> AppError {
    AppError::Unsupported(format!("BigQuery cannot {what} yet."))
}

/// What BigQuery will not do: a row is written by naming it with a key, and
/// BigQuery has none.
fn read_only(what: &str) -> AppError {
    AppError::Unsupported(format!("A BigQuery table cannot {what}."))
}

impl Session {
    pub async fn test(&self) -> Result<(), AppError> {
        match self {
            Session::Postgres(session) => session.test().await,
            Session::BigQuery(session) => session.test().await,
        }
    }

    pub async fn execute(
        &self,
        sql: &str,
        row_limit: usize,
        cancel: &CancellationToken,
    ) -> Result<QueryResult, AppError> {
        match self {
            Session::Postgres(session) => session.execute(sql, row_limit, cancel).await,
            Session::BigQuery(session) => session.execute(sql, row_limit, cancel).await,
        }
    }

    pub fn transaction_state(&self) -> TransactionState {
        match self {
            Session::Postgres(session) => session.transaction_state(),
            Session::BigQuery(_) => TransactionState::Idle,
        }
    }

    /// What `execute_reading` is to run for `sql`. BigQuery is asked here what
    /// the statement is and would scan; PostgreSQL is asked nothing until it
    /// runs, since only the transaction it runs in can hold it.
    pub async fn prepare_reading(
        &self,
        sql: &str,
        hidden: &[HiddenColumn],
        cancel: &CancellationToken,
    ) -> Result<Reading, AppError> {
        match self {
            Session::Postgres(_) => Ok(Reading {
                sql: sql.to_string(),
                scan: None,
            }),
            Session::BigQuery(session) => session.prepare_reading(sql, hidden, cancel).await,
        }
    }

    /// For a caller that may only read, and is not given the `hidden` columns.
    /// The database refuses a write, not this app: PostgreSQL through a
    /// read-only transaction, BigQuery through the dry run in
    /// `prepare_reading` that says what the statement is.
    pub async fn execute_reading(
        &self,
        reading: &Reading,
        hidden: &[HiddenColumn],
        row_limit: usize,
        cancel: &CancellationToken,
    ) -> Result<QueryResult, AppError> {
        match self {
            Session::Postgres(session) => {
                session
                    .execute_reading(&reading.sql, hidden, row_limit, cancel)
                    .await
            }
            Session::BigQuery(session) => session.execute(&reading.sql, row_limit, cancel).await,
        }
    }

    /// `explain`, for the same caller.
    pub async fn explain_reading(
        &self,
        sql: &str,
        analyze: bool,
        hidden: &[HiddenColumn],
        cancel: &CancellationToken,
    ) -> Result<QueryPlan, AppError> {
        match self {
            Session::Postgres(session) => {
                session.explain_reading(sql, analyze, hidden, cancel).await
            }
            Session::BigQuery(_) => Err(not_yet("explain a query")),
        }
    }

    /// The names of the columns `sql` returns, as it is written and with the
    /// hidden ones kept out. Refused where the hidden ones cannot be.
    pub async fn returned(
        &self,
        sql: &str,
        hidden: &[HiddenColumn],
    ) -> Result<(Vec<String>, Vec<String>), AppError> {
        match self {
            Session::Postgres(session) => session.returned(sql, hidden).await,
            Session::BigQuery(session) => session.returned(sql, hidden).await,
        }
    }

    /// `returned`, of a table read whole.
    pub async fn returned_by_table(
        &self,
        schema: &str,
        table: &str,
        hidden: &[HiddenColumn],
    ) -> Result<(Vec<String>, Vec<String>), AppError> {
        match self {
            Session::Postgres(session) => {
                let sql = crate::drivers::postgres::select_all(schema, table);
                session.returned(&sql, hidden).await
            }
            Session::BigQuery(session) => session.returned_by_table(schema, table, hidden).await,
        }
    }

    /// What `sql` would scan, which is what BigQuery bills. PostgreSQL bills
    /// nothing, and its plan says what it would read.
    pub async fn estimate(
        &self,
        sql: &str,
        cancel: &CancellationToken,
    ) -> Result<Estimate, AppError> {
        match self {
            Session::Postgres(_) => Err(AppError::Unsupported(
                "A PostgreSQL statement has no scan to estimate; explain it instead.".to_string(),
            )),
            Session::BigQuery(session) => session.estimate(sql, cancel).await,
        }
    }

    /// What to ask the reader about before `sql` runs.
    pub async fn risks(&self, sql: &str, production: bool) -> Result<Vec<Risk>, AppError> {
        match self {
            Session::Postgres(_) => Ok(crate::drivers::postgres::risks(sql, production)),
            Session::BigQuery(session) => session.risks(sql, production).await,
        }
    }

    /// The statement that asks for `sql`'s plan, and with `analyze` carries it
    /// out to time it.
    pub fn explain_statement(&self, sql: &str, analyze: bool) -> Result<String, AppError> {
        match self {
            Session::Postgres(_) => Ok(crate::drivers::postgres::explain_statement(sql, analyze)),
            Session::BigQuery(_) => Err(not_yet("explain a query")),
        }
    }

    /// Runs what `explain_statement` made, where it can change nothing.
    pub async fn explain(
        &self,
        statement: &str,
        cancel: &CancellationToken,
    ) -> Result<QueryPlan, AppError> {
        match self {
            Session::Postgres(session) => session.explain(statement, cancel).await,
            Session::BigQuery(_) => Err(not_yet("explain a query")),
        }
    }

    /// Carries out a statement that changes rows and takes it back, to say what
    /// it would change.
    pub async fn try_change(
        &self,
        sql: &str,
        cancel: &CancellationToken,
    ) -> Result<Trial, AppError> {
        match self {
            Session::Postgres(session) => session.try_change(sql, cancel).await,
            Session::BigQuery(_) => Err(not_yet("try a change")),
        }
    }

    pub async fn schema_tree(&self) -> Result<SchemaTree, AppError> {
        match self {
            Session::Postgres(session) => session.schema_tree().await,
            Session::BigQuery(session) => session.schema_tree().await,
        }
    }

    pub async fn schema_diagram(&self, schema: &str) -> Result<SchemaDiagram, AppError> {
        match self {
            Session::Postgres(session) => session.schema_diagram(schema).await,
            Session::BigQuery(_) => Err(not_yet("draw a dataset's keys")),
        }
    }

    pub async fn keys(&self, schema: &str, table: &str) -> Result<TableKeys, AppError> {
        match self {
            Session::Postgres(session) => session.keys(schema, table).await,
            Session::BigQuery(session) => session.keys(schema, table).await,
        }
    }

    /// The statement that would make the routine again. `arguments` is the
    /// tree's, and names one of PostgreSQL's overloads.
    pub async fn routine_definition(
        &self,
        schema: &str,
        name: &str,
        arguments: &str,
    ) -> Result<Option<String>, AppError> {
        match self {
            Session::Postgres(session) => session.routine_definition(schema, name, arguments).await,
            Session::BigQuery(session) => session.routine_definition(schema, name).await,
        }
    }

    /// BigQuery keeps no indexes a table is read by, so it has none to list.
    pub async fn indexes(&self, schema: &str, table: &str) -> Result<Vec<Index>, AppError> {
        match self {
            Session::Postgres(session) => session.indexes(schema, table).await,
            Session::BigQuery(_) => Ok(Vec::new()),
        }
    }

    /// `None` when a lock on the table outlasts `wait`.
    pub async fn indexes_within(
        &self,
        schema: &str,
        table: &str,
        wait: Duration,
    ) -> Result<Option<Vec<Index>>, AppError> {
        match self {
            Session::Postgres(session) => session.indexes_within(schema, table, wait).await,
            Session::BigQuery(_) => Ok(Some(Vec::new())),
        }
    }

    pub async fn columns(&self, schema: &str, table: &str) -> Result<Vec<Column>, AppError> {
        match self {
            Session::Postgres(session) => session.columns(schema, table).await,
            Session::BigQuery(session) => session.columns(schema, table).await,
        }
    }

    /// A table's columns with every type spelled out, for BigQuery completion;
    /// PostgreSQL is completed by its language server.
    pub async fn described(
        &self,
        project: &str,
        dataset: &str,
        table: &str,
    ) -> Result<Option<Vec<Column>>, AppError> {
        match self {
            Session::Postgres(_) => Err(AppError::Unsupported(
                "A PostgreSQL connection is completed by its language server.".to_string(),
            )),
            Session::BigQuery(session) => session.described(project, dataset, table).await,
        }
    }

    pub async fn definition(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<Option<TableDefinition>, AppError> {
        match self {
            Session::Postgres(session) => session.definition(schema, table).await,
            Session::BigQuery(_) => Err(not_yet("say how a table was made")),
        }
    }

    pub async fn preview(
        &self,
        request: &Preview<'_>,
        cancel: &CancellationToken,
    ) -> Result<TablePage, AppError> {
        match self {
            Session::Postgres(_) if request.as_of.is_some() => Err(AppError::Unsupported(
                "PostgreSQL keeps no past state of a table to read.".to_string(),
            )),
            Session::Postgres(session) => session.preview(request, cancel).await,
            Session::BigQuery(session) => session.preview(request, cancel).await,
        }
    }

    /// What reading `request` would be billed for, in bytes, asked without
    /// reading it.
    pub async fn preview_cost(
        &self,
        request: &Preview<'_>,
        cancel: &CancellationToken,
    ) -> Result<u64, AppError> {
        match self {
            Session::Postgres(_) => Err(AppError::Unsupported(
                "A PostgreSQL query is not billed by the bytes it reads.".to_string(),
            )),
            Session::BigQuery(session) => session.preview_cost(request, cancel).await,
        }
    }

    pub async fn shape(&self, schema: &str, table: &str) -> Result<TableShape, AppError> {
        match self {
            Session::Postgres(session) => session.shape(schema, table).await,
            Session::BigQuery(_) => Err(read_only("be edited")),
        }
    }

    pub async fn plan_edits(
        &self,
        schema: &str,
        table: &str,
        edits: Edits<'_>,
    ) -> Result<Plan, AppError> {
        match self {
            Session::Postgres(session) => session.plan_edits(schema, table, edits).await,
            Session::BigQuery(_) => Err(read_only("be edited")),
        }
    }

    pub async fn apply_plan(&self, plan: &Plan) -> Result<u32, AppError> {
        match self {
            Session::Postgres(session) => session.apply_plan(plan).await,
            // A plan is only ever made by a driver that can carry it out.
            Session::BigQuery(_) => Err(read_only("be edited")),
        }
    }
}

/// A reader and an agent never share a session: neither should find the
/// other's `BEGIN` or `SET` waiting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Whose {
    Reader,
    Agent,
}

/// The open session per connection and caller.
#[derive(Default)]
pub struct SessionRegistry(Mutex<Registry>);

#[derive(Default)]
struct Registry {
    open: HashMap<(String, Whose), Arc<Session>>,
    /// How often each connection has been closed. Opening happens outside the
    /// lock, and this says a `close` overtook it with new credentials.
    closes: HashMap<String, u64>,
}

impl SessionRegistry {
    /// `gate` makes the gate of a session opened here from the record it is
    /// opened with, so the two cannot disagree about where it goes.
    pub async fn get(
        &self,
        id: &str,
        whose: Whose,
        pool: &SqlitePool,
        secrets: &dyn SecretStore,
        gate: impl Fn(&ConnectionRecord) -> Gate,
    ) -> Result<Arc<Session>, AppError> {
        loop {
            let closes = {
                let registry = self.0.lock().unwrap();
                if let Some(session) = registry.open.get(&(id.to_string(), whose)) {
                    return Ok(session.clone());
                }
                registry.closes(id)
            };

            let session = Arc::new(self.open(id, whose, pool, secrets, &gate).await?);

            let mut registry = self.0.lock().unwrap();
            if registry.closes(id) != closes {
                continue;
            }
            // The first concurrent caller to land wins.
            return Ok(registry
                .open
                .entry((id.to_string(), whose))
                .or_insert(session)
                .clone());
        }
    }

    async fn open(
        &self,
        id: &str,
        whose: Whose,
        pool: &SqlitePool,
        secrets: &dyn SecretStore,
        gate: impl Fn(&ConnectionRecord) -> Gate,
    ) -> Result<Session, AppError> {
        let record = connection::find_by_id(pool, id)
            .await?
            .ok_or_else(|| AppError::NotFound(id.to_string()))?;
        let gate = gate(&record);
        match record.config {
            DriverConfig::Postgres {
                host,
                port,
                database,
                username,
            } => {
                let secret = secrets
                    .get(id)?
                    .ok_or_else(|| AppError::Secret(format!("no password stored for {id}")))?;
                let session =
                    PostgresSession::new(&host, port, &database, &username, &secret).gated(gate);
                // A default only; `execute_reading` is what enforces it.
                Ok(Session::Postgres(match whose {
                    Whose::Reader => session,
                    Whose::Agent => session.reading_only(),
                }))
            }
            DriverConfig::BigQuery {
                project_id,
                location,
                credentials,
            } => Ok(Session::BigQuery(BigQuerySession::new(
                &project_id,
                &location,
                credentials,
            ))),
        }
    }

    /// The session already open, without opening one.
    pub fn peek(&self, id: &str, whose: Whose) -> Option<Arc<Session>> {
        self.0
            .lock()
            .unwrap()
            .open
            .get(&(id.to_string(), whose))
            .cloned()
    }

    /// For a query given up on, which leaves its connection mid-answer.
    pub fn drop_one(&self, id: &str, whose: Whose) {
        self.0.lock().unwrap().open.remove(&(id.to_string(), whose));
    }

    /// For a connection edited or deleted, whose credentials are gone.
    pub fn close(&self, id: &str) {
        let mut registry = self.0.lock().unwrap();
        registry.open.retain(|(open, _), _| open != id);
        *registry.closes.entry(id.to_string()).or_default() += 1;
    }

    #[cfg(test)]
    pub fn is_open(&self, id: &str, whose: Whose) -> bool {
        self.0
            .lock()
            .unwrap()
            .open
            .contains_key(&(id.to_string(), whose))
    }
}

impl Registry {
    fn closes(&self, id: &str) -> u64 {
        self.closes.get(id).copied().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_in_memory;
    use crate::secrets::InMemorySecretStore;

    fn config() -> DriverConfig {
        DriverConfig::Postgres {
            host: "localhost".into(),
            port: 5432,
            database: "datalooker".into(),
            username: "admin".into(),
        }
    }

    fn fields(config: &DriverConfig) -> connection::ConnectionFields<'_> {
        connection::ConnectionFields {
            label: "Local",
            config,
            command: None,
            command_while_selected: false,
            production: false,
            open_to_agents: false,
            agent_scan_limit: None,
            time_zone: None,
        }
    }

    fn open_gate(_: &ConnectionRecord) -> Gate {
        Box::new(|| Ok(()))
    }

    #[tokio::test]
    async fn the_same_connection_id_gets_the_same_session() {
        let pool = open_in_memory().await.unwrap();
        let secrets = InMemorySecretStore::default();
        connection::insert(&pool, "id-1", fields(&config()))
            .await
            .unwrap();
        secrets.set("id-1", "hunter2").unwrap();
        let registry = SessionRegistry::default();

        let first = registry
            .get("id-1", Whose::Reader, &pool, &secrets, open_gate)
            .await
            .unwrap();
        let second = registry
            .get("id-1", Whose::Reader, &pool, &secrets, open_gate)
            .await
            .unwrap();
        assert!(Arc::ptr_eq(&first, &second));

        registry.close("id-1");
        let reopened = registry
            .get("id-1", Whose::Reader, &pool, &secrets, open_gate)
            .await
            .unwrap();
        assert!(!Arc::ptr_eq(&first, &reopened));
    }

    #[tokio::test]
    async fn close_forgets_the_session_and_counts_the_close() {
        let pool = open_in_memory().await.unwrap();
        let secrets = InMemorySecretStore::default();
        connection::insert(&pool, "id-1", fields(&config()))
            .await
            .unwrap();
        secrets.set("id-1", "hunter2").unwrap();
        let registry = SessionRegistry::default();
        registry
            .get("id-1", Whose::Reader, &pool, &secrets, open_gate)
            .await
            .unwrap();

        registry.close("id-1");

        let registry = registry.0.lock().unwrap();
        assert!(registry.open.is_empty());
        assert_eq!(registry.closes("id-1"), 1);
    }

    #[tokio::test]
    async fn an_unknown_connection_is_not_found() {
        let pool = open_in_memory().await.unwrap();
        let secrets = InMemorySecretStore::default();
        let registry = SessionRegistry::default();

        let Err(err) = registry
            .get("ghost", Whose::Reader, &pool, &secrets, open_gate)
            .await
        else {
            panic!("an unknown connection has no session to open");
        };

        assert!(matches!(err, AppError::NotFound(_)));
    }

    #[tokio::test]
    async fn a_connection_without_a_stored_password_fails() {
        let pool = open_in_memory().await.unwrap();
        let secrets = InMemorySecretStore::default();
        connection::insert(&pool, "id-1", fields(&config()))
            .await
            .unwrap();
        let registry = SessionRegistry::default();

        let Err(err) = registry
            .get("id-1", Whose::Reader, &pool, &secrets, open_gate)
            .await
        else {
            panic!("a connection without a password has no session to open");
        };

        assert!(matches!(err, AppError::Secret(_)));
    }
}
