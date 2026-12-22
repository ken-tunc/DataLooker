mod api;
mod credentials;
mod estimate;
mod hidden;
mod preview;
mod query;
mod risks;
mod schema;
#[cfg(test)]
mod testing;
#[cfg(test)]
pub(crate) use testing::credentials_for_tests;
mod value;

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use futures_util::future::try_join_all;
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;

use crate::db::connection::BigQueryCredentials;
use crate::db::limits::HiddenColumn;
use crate::drivers::{
    Column, Preview, QueryResult, Reading, Risk, Scan, SchemaTree, TableKeys, TablePage,
};
use crate::error::AppError;
use api::{Client, Plan, Query, TableReference};
pub use estimate::Estimate;

/// Bounds `test` and the dry run before a statement: neither the OAuth
/// exchange nor the job has a deadline.
const UNWATCHED: Duration = Duration::from_secs(20);

/// How long a table's partitioning is trusted: `CREATE OR REPLACE` can make
/// the table again, partitioned otherwise.
const PARTITIONS_KEPT: Duration = Duration::from_secs(60);

/// Reads no table, so it is billed nothing.
const NOTHING_AT_ALL: &str = "SELECT 1";

/// A table's partition columns, or `None` for none, and when that was asked.
type Asked = (Instant, Option<Vec<String>>);

/// What the dry run said a statement would read.
fn scan(planned: &Plan) -> Scan {
    Scan {
        bytes: planned
            .total_bytes_processed
            .as_deref()
            .and_then(|bytes| bytes.parse().ok())
            .unwrap_or_default(),
        at_most: matches!(
            planned.total_bytes_processed_accuracy.as_deref(),
            Some("PRECISE" | "UPPER_BOUND")
        ),
    }
}

fn viewed(table: &api::Table) -> bool {
    matches!(table.kind.as_deref(), Some("VIEW" | "MATERIALIZED_VIEW"))
}

/// What a dry run said of a statement.
pub struct Planned {
    /// Its `statementType`: `SELECT`, `INSERT`, `DROP_TABLE`, `SCRIPT`.
    pub kind: String,
    /// The table a DDL statement makes, changes or drops, as `dataset.table`.
    pub target: Option<String>,
}

/// Every statement is a job of its own, so there is no session to hold; what
/// is kept is the client, because building one is an OAuth exchange.
pub struct BigQuerySession {
    project_id: String,
    location: String,
    credentials: BigQueryCredentials,
    client: OnceCell<Client>,
    /// Each table's partition columns and when they were asked: an estimate is
    /// asked for on keystrokes.
    partitions: Mutex<HashMap<String, Asked>>,
}

impl BigQuerySession {
    pub fn new(project_id: &str, location: &str, credentials: BigQueryCredentials) -> Self {
        Self {
            project_id: project_id.to_string(),
            location: location.to_string(),
            credentials,
            client: OnceCell::new(),
            partitions: Mutex::default(),
        }
    }

    /// Built on first use, so credentials that cannot be used are a failure
    /// to connect, which is where the reader looks.
    async fn client(&self) -> Result<&Client, AppError> {
        self.client
            .get_or_try_init(|| Client::new(&self.credentials))
            .await
    }

    /// What BigQuery says `sql` is, asked of a dry run: this app has no parser
    /// for BigQuery's dialect, and there is no read-only connection to hold a
    /// caller to.
    pub async fn plan(&self, sql: &str, cancel: &CancellationToken) -> Result<Planned, AppError> {
        let query = self.dry_run(sql, cancel).await?;
        let target = query
            .ddl_target_table
            .as_ref()
            .map(|table| format!("{}.{}", table.dataset_id, table.table_id));
        let kind = query.statement_type.ok_or_else(|| {
            AppError::Database("BigQuery did not say what the statement is".to_string())
        })?;
        Ok(Planned { kind, target })
    }

    /// What to ask the reader about before `sql` runs. BigQuery is asked only
    /// about one statement whose words look easy to regret, or any one on
    /// `production`, where every write asks: most need not wait for a dry run.
    pub async fn risks(&self, sql: &str, production: bool) -> Result<Vec<Risk>, AppError> {
        if !production && !risks::suspect(sql) {
            return Ok(Vec::new());
        }
        // A dry run of a script says only that it is one, so none is asked for.
        let planned = if risks::script(sql) {
            Planned {
                kind: "SCRIPT".to_string(),
                target: None,
            }
        } else {
            // Nobody holds this to cancel it, so it has a deadline.
            tokio::time::timeout(UNWATCHED, self.plan(sql, &CancellationToken::new()))
                .await
                .map_err(|_| AppError::Timeout)??
        };
        Ok(risks::risks(sql, &planned, production))
    }

    pub async fn estimate(
        &self,
        sql: &str,
        cancel: &CancellationToken,
    ) -> Result<Estimate, AppError> {
        let planned = self.dry_run(sql, cancel).await?;
        let bytes = scan(&planned).bytes;

        let tables = planned.referenced_tables.unwrap_or_default();
        let asked = try_join_all(tables.iter().map(|table| self.partitioning(table)));
        let partitioned = tokio::select! {
            partitioned = asked => partitioned?,
            () = cancel.cancelled() => return Err(AppError::Cancelled),
        };
        let read: Vec<_> = tables
            .into_iter()
            .zip(partitioned)
            .filter_map(|(table, columns)| Some((table, columns?)))
            .collect();

        Ok(Estimate {
            bytes,
            at_least: risks::dynamic(sql),
            unpruned: estimate::unpruned(sql, &read),
        })
    }

    /// Holds an agent to reading, and keeps the `hidden` columns out of what it
    /// reads: this says what to run in the place of `sql`, or refuses it.
    pub async fn prepare_reading(
        &self,
        sql: &str,
        hidden: &[HiddenColumn],
        cancel: &CancellationToken,
    ) -> Result<Reading, AppError> {
        let (sql, planned) = self.kept(sql, hidden, cancel).await?;
        Ok(Reading {
            sql,
            scan: Some(scan(&planned)),
        })
    }

    async fn kept(
        &self,
        sql: &str,
        hidden: &[HiddenColumn],
        cancel: &CancellationToken,
    ) -> Result<(String, Plan), AppError> {
        let tables = tokio::select! {
            tables = self.covered(hidden) => tables?,
            () = cancel.cancelled() => return Err(AppError::Cancelled),
        };
        let kept = hidden::rewrite(sql, &tables);
        let planned = self
            .dry_run(&kept.probe, cancel)
            .await
            .map_err(|e| hidden::explained(e, &kept.hidden))?;
        let kind = planned.statement_type.as_deref().unwrap_or("unknown");
        if kind != "SELECT" {
            return Err(AppError::Unsupported(format!(
                "An agent may only read here, and BigQuery calls this a {kind} statement."
            )));
        }
        if !tables.is_empty() {
            hidden::check(&planned, &tables.iter().collect::<Vec<_>>())?;
        }
        // The probe does not read what it replaced either, and a view with
        // hidden columns may give those of another table in its other ones.
        for named in &kept.named {
            let others: Vec<_> = tables
                .iter()
                .filter(|table| !std::ptr::eq(*table, *named))
                .collect();
            if !others.is_empty() && self.is_view(&named.dataset, &named.table).await? {
                let planned = self.dry_run(&named.rows(), cancel).await?;
                hidden::check(&planned, &others)?;
            }
        }
        // The probe reads none of the tables it replaced, so what they cost is
        // asked for too.
        let planned = if kept.sql == kept.probe {
            planned
        } else {
            self.dry_run(&kept.sql, cancel)
                .await
                .map_err(|e| hidden::explained(e, &kept.hidden))?
        };
        Ok((kept.sql, planned))
    }

    async fn is_view(&self, dataset: &str, table: &str) -> Result<bool, AppError> {
        let client = self.client().await?;
        let found = client.table(&self.project_id, dataset, table).await?;
        Ok(viewed(&found))
    }

    /// Every table with a hidden column, as it is now.
    async fn covered(&self, hidden: &[HiddenColumn]) -> Result<Vec<hidden::Covered>, AppError> {
        let mut tables: Vec<(&str, &str)> = hidden
            .iter()
            .map(|h| (h.schema.as_str(), h.table.as_str()))
            .collect();
        tables.sort_unstable();
        tables.dedup();
        try_join_all(tables.into_iter().map(|(dataset, table)| async move {
            let columns = self.described(&self.project_id, dataset, table).await?;
            hidden::Covered::new(&self.project_id, dataset, table, columns, hidden)
        }))
        .await
    }

    /// The names of the columns `sql` returns, as it is written and with the
    /// hidden ones kept out.
    pub async fn returned(
        &self,
        sql: &str,
        hidden: &[HiddenColumn],
    ) -> Result<(Vec<String>, Vec<String>), AppError> {
        let names = |planned: Plan| -> Vec<String> {
            let fields = planned.schema.map(|schema| schema.fields);
            fields
                .unwrap_or_default()
                .into_iter()
                .map(|field| field.name)
                .collect()
        };
        let cancel = CancellationToken::new();
        let (kept, visible) = self.kept(sql, hidden, &cancel).await?;
        if kept != sql && hidden::takes_a_row(sql, &self.covered(hidden).await?) {
            return Err(AppError::Conflict(
                "the statement may use a whole row of a table with hidden columns as one value"
                    .into(),
            ));
        }
        let all = self.dry_run(sql, &cancel).await?;
        Ok((names(all), names(visible)))
    }

    /// `returned`, of a table read whole. Only a view is asked about with a
    /// statement: a table may refuse one that has no filter.
    pub async fn returned_by_table(
        &self,
        dataset: &str,
        table: &str,
        hidden: &[HiddenColumn],
    ) -> Result<(Vec<String>, Vec<String>), AppError> {
        let found = self
            .client()
            .await?
            .table(&self.project_id, dataset, table)
            .await?;
        if viewed(&found) {
            let sql = format!(
                "SELECT * FROM {}.{}",
                hidden::quote(dataset),
                hidden::quote(table)
            );
            return self.returned(&sql, hidden).await;
        }
        let all: Vec<String> = found
            .schema
            .map(|schema| schema.fields)
            .unwrap_or_default()
            .into_iter()
            .map(|field| field.name)
            .collect();
        let is_hidden = |name: &String| {
            hidden
                .iter()
                .any(|h| h.of(dataset, table) && h.column.eq_ignore_ascii_case(name))
        };
        let visible = all
            .iter()
            .filter(|name| !is_hidden(name))
            .cloned()
            .collect();
        Ok((all, visible))
    }

    async fn partitioning(&self, table: &TableReference) -> Result<Option<Vec<String>>, AppError> {
        let key = format!(
            "{}.{}.{}",
            table.project_id, table.dataset_id, table.table_id
        );
        if let Some((asked, known)) = self.partitions.lock().unwrap().get(&key) {
            if asked.elapsed() < PARTITIONS_KEPT {
                return Ok(known.clone());
            }
        }
        let found = estimate::partitioning(self.client().await?, table).await?;
        self.partitions
            .lock()
            .unwrap()
            .insert(key, (Instant::now(), found.clone()));
        Ok(found)
    }

    /// BigQuery plans the statement and says what it would do, billing nothing.
    async fn dry_run(&self, sql: &str, cancel: &CancellationToken) -> Result<Plan, AppError> {
        let client = tokio::select! {
            client = self.client() => client?,
            () = cancel.cancelled() => return Err(AppError::Cancelled),
        };
        tokio::select! {
            planned = client.dry_run(&self.project_id, &self.location, sql) => Ok(planned?),
            () = cancel.cancelled() => Err(AppError::Cancelled),
        }
    }

    pub async fn execute(
        &self,
        sql: &str,
        row_limit: usize,
        cancel: &CancellationToken,
    ) -> Result<QueryResult, AppError> {
        // The first query's time includes the OAuth exchange.
        let started = Instant::now();
        // The OAuth exchange is raced against cancellation too; dropping it
        // leaves the client for the next query to build.
        let client = tokio::select! {
            client = self.client() => client?,
            () = cancel.cancelled() => return Err(AppError::Cancelled),
        };
        query::execute(
            client,
            &self.project_id,
            &self.location,
            sql,
            row_limit,
            cancel,
            started,
        )
        .await
    }

    pub async fn schema_tree(&self) -> Result<SchemaTree, AppError> {
        schema::tree(self.client().await?, &self.project_id, &self.location).await
    }

    pub async fn routine_definition(
        &self,
        dataset: &str,
        name: &str,
    ) -> Result<Option<String>, AppError> {
        schema::routine_definition(
            self.client().await?,
            &self.project_id,
            &self.location,
            dataset,
            name,
        )
        .await
    }

    pub async fn columns(&self, dataset: &str, table: &str) -> Result<Vec<Column>, AppError> {
        schema::columns(
            self.client().await?,
            &self.project_id,
            &self.location,
            dataset,
            table,
        )
        .await
    }

    pub async fn keys(&self, dataset: &str, table: &str) -> Result<TableKeys, AppError> {
        schema::keys(self.client().await?, &self.project_id, dataset, table).await
    }

    pub async fn described(
        &self,
        project_id: &str,
        dataset: &str,
        table: &str,
    ) -> Result<Option<Vec<Column>>, AppError> {
        schema::described(self.client().await?, project_id, dataset, table).await
    }

    pub async fn preview(
        &self,
        request: &Preview<'_>,
        cancel: &CancellationToken,
    ) -> Result<TablePage, AppError> {
        let client = tokio::select! {
            client = self.client() => client?,
            () = cancel.cancelled() => return Err(AppError::Cancelled),
        };
        preview::preview(client, &self.project_id, &self.location, request, cancel).await
    }

    /// Only what a query would scan: a page that can be listed costs nothing,
    /// and one read in the past is always a query.
    pub async fn preview_cost(
        &self,
        request: &Preview<'_>,
        cancel: &CancellationToken,
    ) -> Result<u64, AppError> {
        if request.as_of.is_some() {
            let client = tokio::select! {
                client = self.client() => client?,
                () = cancel.cancelled() => return Err(AppError::Cancelled),
            };
            tokio::select! {
                kept = preview::keeps_its_past(client, &self.project_id, request) => kept?,
                () = cancel.cancelled() => return Err(AppError::Cancelled),
            }
        }
        let planned = self
            .dry_run(&preview::preview_sql(&self.project_id, request), cancel)
            .await?;
        planned
            .total_bytes_processed
            .and_then(|bytes| bytes.parse().ok())
            .ok_or_else(|| {
                AppError::Database("BigQuery did not say what it would scan".to_string())
            })
    }

    pub async fn test(&self) -> Result<(), AppError> {
        let attempt = async {
            let query = Query::new(NOTHING_AT_ALL, &self.location);
            self.client().await?.query(&self.project_id, &query).await?;
            Ok(())
        };
        tokio::time::timeout(UNWATCHED, attempt)
            .await
            .map_err(|_| AppError::Timeout)?
    }
}

/// What only a real BigQuery project can say; see `testing` for which one, and when it is skipped.
#[cfg(test)]
mod live {
    use tokio_util::sync::CancellationToken;

    use crate::drivers::bigquery::estimate::Unpruned;
    use crate::drivers::bigquery::testing::*;
    use crate::drivers::bigquery::BigQuerySession;

    use crate::error::AppError;

    #[tokio::test]
    async fn a_project_that_is_there_can_be_reached() {
        let Some(session) = session_or_skip() else {
            return;
        };
        session.test().await.expect("BigQuery answered");
    }

    #[tokio::test]
    async fn a_project_nobody_has_is_not_reached() {
        let Some(_) = session_or_skip() else {
            return;
        };
        // The credentials are good; the project is not one they can read, which
        // is a failure Google reports rather than one the credentials do.
        let elsewhere =
            BigQuerySession::new("datalooker-no-such-project", "US", credentials_for_tests());

        let err = elsewhere
            .test()
            .await
            .expect_err("a project that is not there");

        assert!(matches!(err, AppError::Database(_)), "got {err}");
    }

    #[tokio::test]
    async fn an_estimate_names_a_partitioned_table_read_whole() {
        let Some(session) = session_or_skip() else {
            return;
        };
        let dataset = Dataset::make(session, "estimate").await;
        let events = format!("{}.events", dataset.name);
        dataset
            .run(&format!(
                "CREATE TABLE {events} PARTITION BY DATE(happened) AS \
                 SELECT TIMESTAMP_ADD(TIMESTAMP '2025-01-01', INTERVAL n HOUR) AS happened, n \
                 FROM UNNEST(GENERATE_ARRAY(1, 100)) AS n"
            ))
            .await;

        let cancel = CancellationToken::new();
        let whole = dataset
            .session
            .estimate(&format!("SELECT n FROM {events}"), &cancel)
            .await;
        let pruned = dataset
            .session
            .estimate(
                &format!("SELECT n FROM {events} WHERE DATE(happened) = '2025-01-02'"),
                &cancel,
            )
            .await;
        dataset.drop_it().await;

        let whole = whole.expect("an estimate of a whole table");
        assert!(whole.bytes > 0, "a table of a hundred rows reads nothing");
        assert_eq!(
            whole.unpruned,
            [Unpruned {
                table: format!("{}.{events}", dataset.session.project_id),
                column: "happened".to_string(),
            }]
        );
        let pruned = pruned.expect("an estimate of one day");
        assert!(pruned.unpruned.is_empty());
        assert!(pruned.bytes < whole.bytes);
    }

    #[tokio::test]
    async fn a_statement_bigquery_cannot_plan_is_refused_in_its_own_words() {
        let Some(session) = session_or_skip() else {
            return;
        };

        let err = session
            .estimate("SELECT no_such_column", &CancellationToken::new())
            .await
            .expect_err("a column that is not there");

        let AppError::Database(message) = err else {
            panic!("got {err}");
        };
        assert!(message.contains("no_such_column"), "{message}");
        assert!(!message.contains("ResponseError"), "{message}");
    }
}
