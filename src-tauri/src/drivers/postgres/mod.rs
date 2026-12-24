mod ddl;
mod diagram;
mod edit;
mod explain;
mod hidden;
mod keys;
mod preview;
mod query;
mod risks;
mod schema;
#[cfg(test)]
pub(crate) mod testing;
mod transaction;
mod trial;
mod value;

use std::time::{Duration, Instant};

use sqlx::postgres::PgConnectOptions;
use sqlx::{ConnectOptions, Connection, Executor, PgConnection};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::db::limits::HiddenColumn;
pub use crate::drivers::postgres::edit::{Edits, Plan};
pub use crate::drivers::postgres::explain::statement as explain_statement;
pub(crate) use crate::drivers::postgres::hidden::gone;
pub use crate::drivers::postgres::risks::risks;
use crate::drivers::{
    Column, DriverError, Index, Preview, QueryPlan, QueryResult, SchemaDiagram, SchemaTree,
    TableDefinition, TableKeys, TablePage, TableShape, TransactionState, Trial,
};
use crate::error::AppError;
use crate::sql_text::{quote_name, Dialect};

/// Bounds opening a connection, and the whole of `test`, against a server that
/// accepts and then stalls.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Bounds asking where the reader's transaction stands. Not cancellable: a
/// cancel landing after the statement finished would drop the connection and
/// roll back the transaction the reader was told succeeded.
const STATE_TIMEOUT: Duration = Duration::from_secs(10);

/// The SQLSTATE of a statement that `lock_timeout` ended.
const LOCK_NOT_AVAILABLE: &str = "55P03";

/// Says whether what answers at a session's address may be used.
pub type Gate = Box<dyn Fn() -> Result<(), AppError> + Send + Sync>;

/// One PostgreSQL session, reused so that `BEGIN`, `SET` and temporary tables
/// outlive the statement that made them. Queries on it run one at a time.
pub struct PostgresSession {
    options: PgConnectOptions,
    gate: Option<Gate>,
    conn: Mutex<Option<PgConnection>>,
    /// Catalog reads need none of the reader's `BEGIN` or `SET`, and on the
    /// reader's connection they would wait behind their longest query and fail
    /// inside their failed transaction.
    catalog: Mutex<Option<PgConnection>>,
    /// Of `conn`, as it was left by the last statement on it.
    transaction: std::sync::Mutex<TransactionState>,
}

impl PostgresSession {
    pub fn new(host: &str, port: u16, database: &str, username: &str, password: &str) -> Self {
        Self {
            options: PgConnectOptions::new()
                .host(host)
                .port(port)
                .database(database)
                .username(username)
                .password(password),
            gate: None,
            conn: Mutex::new(None),
            catalog: Mutex::new(None),
            transaction: std::sync::Mutex::default(),
        }
    }

    /// Asks `gate` around every connection this session opens. A session opens
    /// one long after it was handed out, when what stands at its address may
    /// have changed.
    pub fn gated(self, gate: Gate) -> Self {
        Self {
            gate: Some(gate),
            ..self
        }
    }

    /// Only a default, which a statement can turn off; `execute_reading` is
    /// what holds an agent to reading.
    pub fn reading_only(self) -> Self {
        Self {
            options: self
                .options
                .options([("default_transaction_read_only", "on")]),
            ..self
        }
    }

    /// On a connection of its own, so an open session cannot make an
    /// unreachable server look fine.
    pub async fn test(&self) -> Result<(), AppError> {
        let attempt = async {
            let mut conn = self.connect().await?;
            let result = conn.execute("SELECT 1").await;
            let _ = conn.close().await;
            result?;
            Ok(())
        };
        tokio::time::timeout(CONNECT_TIMEOUT, attempt)
            .await
            .map_err(|_| AppError::Timeout)?
    }

    pub async fn execute(
        &self,
        sql: &str,
        row_limit: usize,
        cancel: &CancellationToken,
    ) -> Result<QueryResult, AppError> {
        let started = Instant::now();
        self.with_connection(cancel, async |conn| {
            Ok(query::execute(conn, sql, row_limit, started).await?)
        })
        .await
    }

    /// For a caller that may only read, and is not given the `hidden` columns.
    /// A transaction begun `READ ONLY` cannot be made anything else, and the
    /// server enforces it down to a function called from a `SELECT`; a session
    /// default could be `SET` off.
    pub async fn execute_reading(
        &self,
        sql: &str,
        hidden: &[HiddenColumn],
        row_limit: usize,
        cancel: &CancellationToken,
    ) -> Result<QueryResult, AppError> {
        let started = Instant::now();
        self.reading(cancel, async |conn| {
            let kept = hidden::rewrite(conn, sql, hidden).await?;
            query::execute(conn, &kept.sql, row_limit, started)
                .await
                .map_err(|e| hidden::explained(e, &kept.hidden))
        })
        .await
    }

    /// `sql`'s plan, for the same caller.
    pub async fn explain_reading(
        &self,
        sql: &str,
        analyze: bool,
        hidden: &[HiddenColumn],
        cancel: &CancellationToken,
    ) -> Result<QueryPlan, AppError> {
        let started = Instant::now();
        self.reading(cancel, async |conn| {
            let kept = hidden::rewrite(conn, sql, hidden).await?;
            let plan = explain::plan(conn, &explain::statement(&kept.sql, analyze))
                .await
                .map_err(|e| hidden::explained(e, &kept.hidden))?;
            Ok(QueryPlan {
                plan,
                elapsed_ms: started.elapsed().as_millis().try_into().unwrap_or(u32::MAX),
            })
        })
        .await
    }

    /// See `hidden::returned`.
    pub async fn returned(
        &self,
        sql: &str,
        hidden: &[HiddenColumn],
    ) -> Result<(Vec<String>, Vec<String>), AppError> {
        self.reading(&CancellationToken::new(), async |conn| {
            hidden::returned(conn, sql, hidden).await
        })
        .await
    }

    async fn reading<T>(
        &self,
        cancel: &CancellationToken,
        work: impl AsyncFnOnce(&mut PgConnection) -> Result<T, DriverError>,
    ) -> Result<T, AppError> {
        self.with_connection(cancel, async |conn| {
            conn.execute("BEGIN READ ONLY").await?;
            let result = work(conn).await;
            // A transaction that will not end leaves a connection in an unknown
            // state, so it is dropped.
            match (result, conn.execute("ROLLBACK").await) {
                (result, Ok(_)) => result,
                (result, Err(ending)) => {
                    Err(DriverError::Broken(match result.map_err(AppError::from) {
                        Ok(_) => format!("the read-only transaction would not end: {ending}"),
                        Err(e) => format!("{e}, and the transaction would not end: {ending}"),
                    }))
                }
            }
        })
        .await
    }

    /// `statement` is an `EXPLAIN`; see `explain_statement`. It runs on the
    /// reader's session, so the plan is the one their `SET` and temporary
    /// tables make.
    pub async fn explain(
        &self,
        statement: &str,
        cancel: &CancellationToken,
    ) -> Result<QueryPlan, AppError> {
        let started = Instant::now();
        self.with_connection(cancel, async |conn| {
            let plan = explain::run(conn, statement).await?;
            Ok(QueryPlan {
                plan,
                elapsed_ms: started.elapsed().as_millis().try_into().unwrap_or(u32::MAX),
            })
        })
        .await
    }

    /// On the reader's session, so a name in `sql` means what it will mean when
    /// they run it.
    pub async fn try_change(
        &self,
        sql: &str,
        cancel: &CancellationToken,
    ) -> Result<Trial, AppError> {
        self.with_connection(cancel, async |conn| trial::trial(conn, sql).await)
            .await
    }

    pub async fn preview(
        &self,
        request: &Preview<'_>,
        cancel: &CancellationToken,
    ) -> Result<TablePage, AppError> {
        self.with_connection(cancel, async |conn| {
            Ok(preview::preview(conn, request).await?)
        })
        .await
    }

    pub async fn shape(&self, schema: &str, table: &str) -> Result<TableShape, AppError> {
        self.on_catalog(async |conn| Ok(edit::shape(conn, schema, table).await?))
            .await
    }

    /// `None` when the schema holds no such relation.
    pub async fn definition(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<Option<TableDefinition>, AppError> {
        self.on_catalog(async |conn| Ok(ddl::definition(conn, schema, table).await?))
            .await
    }

    /// The shape is read on the catalog's connection.
    pub async fn plan_edits(
        &self,
        schema: &str,
        table: &str,
        edits: Edits<'_>,
    ) -> Result<Plan, AppError> {
        let shape = self.shape(schema, table).await?;
        Ok(edit::plan(&shape, schema, table, edits)?)
    }

    /// Resolves to how many rows changed, which is how a stale row is noticed.
    pub async fn apply_plan(&self, plan: &Plan) -> Result<u32, AppError> {
        self.with_connection(&CancellationToken::new(), async |conn| {
            edit::apply(conn, plan).await
        })
        .await
    }

    pub async fn schema_tree(&self) -> Result<SchemaTree, AppError> {
        self.on_catalog(async |conn| Ok(schema::tree(conn).await?))
            .await
    }

    pub async fn schema_diagram(&self, schema: &str) -> Result<SchemaDiagram, AppError> {
        self.on_catalog(async |conn| Ok(diagram::read(conn, schema).await?))
            .await
    }

    pub async fn keys(&self, schema: &str, table: &str) -> Result<TableKeys, AppError> {
        self.on_catalog(async |conn| Ok(keys::of_table(conn, schema, table).await?))
            .await
    }

    pub async fn routine_definition(
        &self,
        schema: &str,
        name: &str,
        arguments: &str,
    ) -> Result<Option<String>, AppError> {
        self.on_catalog(async |conn| {
            Ok(schema::routine_definition(conn, schema, name, arguments).await?)
        })
        .await
    }

    pub async fn indexes(&self, schema: &str, table: &str) -> Result<Vec<Index>, AppError> {
        self.on_catalog(async |conn| Ok(schema::indexes(conn, schema, table).await?))
            .await
    }

    /// `None` when a lock on the table outlasts `wait`. The server ends the
    /// wait: a client that only stops listening leaves its statement queued for
    /// the lock, holding a connection until the lock is released.
    pub async fn indexes_within(
        &self,
        schema: &str,
        table: &str,
        wait: Duration,
    ) -> Result<Option<Vec<Index>>, AppError> {
        self.on_catalog(async |conn| {
            conn.execute("BEGIN READ ONLY").await?;
            let limited = sqlx::query("SELECT set_config('lock_timeout', $1, true)")
                .bind(wait.as_millis().to_string())
                .execute(&mut *conn)
                .await;
            let result = match limited {
                Ok(_) => schema::indexes(conn, schema, table).await,
                Err(e) => Err(e),
            };
            conn.execute("ROLLBACK")
                .await
                .map_err(|e| DriverError::Broken(format!("the transaction would not end: {e}")))?;
            match result {
                Err(sqlx::Error::Database(e))
                    if e.code().as_deref() == Some(LOCK_NOT_AVAILABLE) =>
                {
                    Ok(None)
                }
                result => Ok(Some(result?)),
            }
        })
        .await
    }

    pub async fn columns(&self, schema: &str, table: &str) -> Result<Vec<Column>, AppError> {
        self.on_catalog(async |conn| Ok(schema::columns(conn, schema, table).await?))
            .await
    }

    pub fn transaction_state(&self) -> TransactionState {
        *self.transaction.lock().unwrap()
    }

    async fn with_connection<T>(
        &self,
        cancel: &CancellationToken,
        work: impl AsyncFnOnce(&mut PgConnection) -> Result<T, DriverError>,
    ) -> Result<T, AppError> {
        self.run_on(&self.conn, Some(&self.transaction), cancel, work)
            .await
    }

    async fn on_catalog<T>(
        &self,
        work: impl AsyncFnOnce(&mut PgConnection) -> Result<T, DriverError>,
    ) -> Result<T, AppError> {
        self.run_on(&self.catalog, None, &CancellationToken::new(), work)
            .await
    }

    /// `transaction`, when given, is kept up to date with where the connection
    /// was left.
    async fn run_on<T>(
        &self,
        slot: &Mutex<Option<PgConnection>>,
        transaction: Option<&std::sync::Mutex<TransactionState>>,
        cancel: &CancellationToken,
        work: impl AsyncFnOnce(&mut PgConnection) -> Result<T, DriverError>,
    ) -> Result<T, AppError> {
        let mut held = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(AppError::Cancelled),
            held = slot.lock() => held,
        };

        let mut conn = match held.take() {
            Some(conn) => conn,
            None => self.connect().await?,
        };
        let outcome = tokio::select! {
            biased;
            () = cancel.cancelled() => None,
            result = work(&mut conn) => Some(result),
        };

        let keep = match &outcome {
            // Abandoned mid-protocol: the connection cannot be trusted.
            None => false,
            Some(Ok(_)) => true,
            // An error the server reported keeps the session, so the reader
            // sees their aborted transaction; so does a refusal that never
            // reached the wire.
            Some(Err(e)) => matches!(
                e,
                DriverError::Sql(sqlx::Error::Database(_))
                    | DriverError::Refused(_)
                    | DriverError::InTransaction(_)
            ),
        };
        if keep {
            *held = Some(conn);
        }
        if let Some(transaction) = transaction {
            let state = match held.as_mut() {
                Some(conn) => tokio::time::timeout(STATE_TIMEOUT, transaction::state(conn))
                    .await
                    .ok()
                    .and_then(Result::ok),
                None => Some(TransactionState::Idle),
            };
            // A connection that cannot say where it stands is dropped, and the
            // server rolls back whatever it held.
            if state.is_none() {
                *held = None;
            }
            *transaction.lock().unwrap() = state.unwrap_or_default();
        }

        match outcome {
            None => Err(AppError::Cancelled),
            Some(result) => result.map_err(AppError::from),
        }
    }

    /// The gate is asked before, so the password goes to nobody it need not,
    /// and again once connected, since only then is it settled who answered.
    /// Its answer comes before a failure to connect, which another database's
    /// refusal of the password would be.
    async fn connect(&self) -> Result<PgConnection, AppError> {
        let ask = || self.gate.as_ref().map_or(Ok(()), |gate| gate());
        ask()?;
        let connected = tokio::time::timeout(CONNECT_TIMEOUT, self.options.connect()).await;
        ask()?;
        connected
            .map_err(|_| AppError::Timeout)?
            .map_err(AppError::from)
    }
}

pub fn select_all(schema: &str, table: &str) -> String {
    format!("SELECT * FROM {}.{}", quote(schema), quote(table))
}

pub fn quote(identifier: &str) -> String {
    quote_name(identifier, Dialect::Postgres)
}

/// What only a PostgreSQL can say; see `testing` for which one, and when it is skipped.
#[cfg(test)]
mod live {
    use std::time::Duration;

    use serde_json::json;
    use tokio_util::sync::CancellationToken;

    use crate::drivers::postgres::testing::*;

    use crate::error::AppError;

    #[tokio::test(flavor = "multi_thread")]
    async fn a_session_outlives_the_statement_that_set_it_up() {
        let Some(session) = session_or_skip().await else {
            return;
        };

        run(&session, "CREATE TEMPORARY TABLE scratch (n int)")
            .await
            .unwrap();
        run(&session, "INSERT INTO scratch VALUES (1), (2)")
            .await
            .unwrap();

        let result = run(&session, "SELECT count(*) FROM scratch").await.unwrap();

        assert_eq!(result.rows, vec![vec![json!(2)]]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_session_that_only_reads_refuses_a_write_nothing_else_stopped() {
        let Some(session) = session_or_skip().await else {
            return;
        };

        let refused = run(&session.reading_only(), "CREATE TABLE never (n int)").await;

        assert!(
            matches!(&refused, Err(AppError::Database(message)) if message.contains("read-only")),
            "{refused:?}"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_rejected_statement_leaves_the_session_usable() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        run(&session, "CREATE TEMPORARY TABLE scratch (n int)")
            .await
            .unwrap();

        let err = run(&session, "SELEC 1").await.unwrap_err();

        assert!(matches!(err, AppError::Database(_)), "{err}");
        let result = run(&session, "SELECT count(*) FROM scratch").await.unwrap();
        assert_eq!(result.rows, vec![vec![json!(0)]]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_cancelled_query_stops_and_the_next_one_reconnects() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        let cancel = CancellationToken::new();
        let waiting = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            waiting.cancel();
        });

        let err = session
            .execute("SELECT pg_sleep(30)", ROW_LIMIT, &cancel)
            .await
            .unwrap_err();

        assert!(matches!(err, AppError::Cancelled), "{err}");
        // The cancelled connection was thrown away, so this opens a new one.
        let result = run(&session, "SELECT 1 AS one").await.unwrap();
        assert_eq!(result.rows, vec![vec![json!(1)]]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_cancelled_query_does_not_disturb_the_one_waiting_behind_it() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        let session = std::sync::Arc::new(session);
        let cancel = CancellationToken::new();

        let slow = tokio::spawn({
            let session = session.clone();
            let cancel = cancel.clone();
            async move {
                session
                    .execute("SELECT pg_sleep(5)", ROW_LIMIT, &cancel)
                    .await
            }
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        let waiting = tokio::spawn({
            let session = session.clone();
            async move {
                session
                    .execute(
                        "SELECT 'behind' AS marker",
                        ROW_LIMIT,
                        &CancellationToken::new(),
                    )
                    .await
            }
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        cancel.cancel();

        assert!(matches!(
            slow.await.unwrap().unwrap_err(),
            AppError::Cancelled
        ));
        let behind = waiting.await.unwrap().unwrap();
        assert_eq!(behind.rows, vec![vec![json!("behind")]]);
    }
}
