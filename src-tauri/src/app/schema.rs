use std::time::Duration;

use crate::app::App;
use crate::db::connection;
use crate::db::note::{self, TableNote};
use crate::drivers::session::Whose;
use crate::drivers::{Column, Index, SchemaDiagram, SchemaTree, TableDefinition, TableKeys};
use crate::error::AppError;

/// PostgreSQL locks a table to spell its indexes out, so they wait behind an
/// `ALTER TABLE` that the columns and keys do not.
const INDEXES_WAIT: Duration = Duration::from_secs(2);

pub struct TableDescription {
    pub columns: Vec<Column>,
    pub keys: TableKeys,
    /// `None` when they could not be read in time.
    pub indexes: Option<Vec<Index>>,
    /// Only those the reader approved.
    pub notes: Vec<TableNote>,
    /// The columns whose values an agent is not given.
    pub hidden: Vec<String>,
}

impl App {
    pub async fn schema_tree(
        &self,
        connection_id: &str,
        whose: Whose,
    ) -> Result<SchemaTree, AppError> {
        self.within(connection_id, whose, async {
            self.session_for(connection_id, whose)
                .await?
                .schema_tree()
                .await
        })
        .await
    }

    /// The patterns naming the tables the reader's tree leaves out, one a line.
    pub async fn hidden_tables(&self, connection_id: &str) -> Result<String, AppError> {
        connection::hidden_tables(&self.pool, connection_id)
            .await?
            .ok_or_else(|| AppError::NotFound(connection_id.into()))
    }

    pub async fn set_hidden_tables(
        &self,
        connection_id: &str,
        patterns: &str,
    ) -> Result<(), AppError> {
        if connection::set_hidden_tables(&self.pool, connection_id, patterns).await? {
            return Ok(());
        }
        Err(AppError::NotFound(connection_id.into()))
    }

    pub async fn schema_diagram(
        &self,
        connection_id: &str,
        schema: &str,
    ) -> Result<SchemaDiagram, AppError> {
        self.session(connection_id)
            .await?
            .schema_diagram(schema)
            .await
    }

    pub async fn table_columns(
        &self,
        connection_id: &str,
        schema: &str,
        table: &str,
    ) -> Result<Vec<Column>, AppError> {
        self.session(connection_id)
            .await?
            .columns(schema, table)
            .await
    }

    /// All an agent needs to join a table to others without guessing, in one
    /// answer: it would not know to ask for the rest.
    pub async fn describe_table(
        &self,
        connection_id: &str,
        schema: &str,
        table: &str,
    ) -> Result<TableDescription, AppError> {
        self.within(connection_id, Whose::Agent, async {
            let session = self.session_for(connection_id, Whose::Agent).await?;
            let (columns, keys) =
                tokio::try_join!(session.columns(schema, table), session.keys(schema, table))?;
            let indexes = session.indexes_within(schema, table, INDEXES_WAIT).await?;
            let notes = note::approved(&self.pool, connection_id, schema, table).await?;
            let hidden = self
                .hidden_columns(connection_id)
                .await?
                .into_iter()
                .filter(|hidden| hidden.of(schema, table))
                .map(|hidden| hidden.column)
                .collect();
            Ok(TableDescription {
                hidden,
                columns,
                keys,
                indexes,
                notes,
            })
        })
        .await
    }

    pub async fn table_indexes(
        &self,
        connection_id: &str,
        schema: &str,
        table: &str,
    ) -> Result<Vec<Index>, AppError> {
        self.session(connection_id)
            .await?
            .indexes(schema, table)
            .await
    }

    pub async fn table_keys(
        &self,
        connection_id: &str,
        schema: &str,
        table: &str,
    ) -> Result<TableKeys, AppError> {
        self.session(connection_id).await?.keys(schema, table).await
    }

    pub async fn table_definition(
        &self,
        connection_id: &str,
        schema: &str,
        table: &str,
    ) -> Result<TableDefinition, AppError> {
        self.session(connection_id)
            .await?
            .definition(schema, table)
            .await?
            .ok_or_else(|| AppError::NotFound(format!("{schema}.{table}")))
    }

    pub async fn routine_definition(
        &self,
        connection_id: &str,
        schema: &str,
        name: &str,
        arguments: &str,
    ) -> Result<String, AppError> {
        self.session(connection_id)
            .await?
            .routine_definition(schema, name, arguments)
            .await?
            .ok_or_else(|| AppError::NotFound(format!("{schema}.{name}({arguments})")))
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::app::tests::app_reaching_postgres;

    async fn run(app: &App, id: &str, sql: &str) -> Result<(), AppError> {
        app.execute_query(id, sql, &uuid::Uuid::new_v4().to_string())
            .await
            .map(|_| ())
    }

    /// Per test: they run side by side.
    async fn table(app: &App, id: &str) -> String {
        let name = format!("catalog_{}", uuid::Uuid::new_v4().simple());
        run(
            app,
            id,
            &format!("CREATE TABLE {name} (id integer PRIMARY KEY)"),
        )
        .await
        .unwrap();
        name
    }

    #[tokio::test]
    async fn the_catalog_answers_while_the_reader_s_transaction_has_failed() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };
        let name = table(&app, &id).await;

        run(&app, &id, "BEGIN").await.unwrap();
        run(&app, &id, "SELECT 1 / 0").await.unwrap_err();

        let tree = app.schema_tree(&id, Whose::Reader).await;
        let columns = app.table_columns(&id, "public", &name).await;
        let shape = app.table_shape(&id, "public", &name).await;
        let definition = app.table_definition(&id, "public", &name).await;
        run(&app, &id, "ROLLBACK").await.unwrap();
        run(&app, &id, &format!("DROP TABLE {name}")).await.unwrap();

        assert!(tree.is_ok(), "{tree:?}");
        assert_eq!(columns.unwrap().len(), 1);
        assert_eq!(shape.unwrap().primary_key, ["id"]);
        assert!(definition.is_ok(), "{definition:?}");
    }

    #[tokio::test]
    async fn the_catalog_answers_while_the_reader_s_query_runs() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };

        // Named, so that the server can say when this one is running rather
        // than another test's.
        let marker = format!("waiting_{}", uuid::Uuid::new_v4().simple());
        let sleep = format!("SELECT pg_sleep(2) AS {marker}");
        let (query, waited) = tokio::join!(run(&app, &id, &sleep), async {
            // The tree is timed from the moment the server is running the
            // reader's query, which is when the reader's connection is taken.
            // The agent asks, since its session is not the one being held.
            let running = format!(
                "SELECT 1 FROM pg_stat_activity WHERE state = 'active' AND query LIKE '%{marker}%' AND pid <> pg_backend_pid()"
            );
            // Well inside the two seconds the query sleeps for: a query that
            // ended before it was seen is a failure to report, not a wait.
            let seen = tokio::time::timeout(Duration::from_secs(1), async {
                while app
                    .run_agent_query(&id, &running)
                    .await
                    .unwrap()
                    .rows
                    .is_empty()
                {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            });
            seen.await
                .expect("the reader's query was never seen running");
            let started = Instant::now();
            app.schema_tree(&id, Whose::Reader).await.unwrap();
            started.elapsed()
        });

        query.unwrap();
        assert!(
            waited < Duration::from_secs(1),
            "the tree waited {waited:?} for the reader's query"
        );
    }

    #[tokio::test]
    async fn a_locked_table_is_described_without_its_indexes() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };
        let name = table(&app, &id).await;

        run(&app, &id, "BEGIN").await.unwrap();
        run(
            &app,
            &id,
            &format!("LOCK TABLE {name} IN ACCESS EXCLUSIVE MODE"),
        )
        .await
        .unwrap();
        let locked = app.describe_table(&id, "public", &name).await;
        let waiting = app
            .execute_query(
                &id,
                &format!(
                    "SELECT 1 FROM pg_locks WHERE NOT granted AND relation = '{name}'::regclass"
                ),
                "waiting",
            )
            .await;
        run(&app, &id, "ROLLBACK").await.unwrap();
        let free = app.describe_table(&id, "public", &name).await;
        run(&app, &id, &format!("DROP TABLE {name}")).await.unwrap();

        let locked = locked.unwrap();
        assert_eq!(locked.columns.len(), 1);
        assert_eq!(locked.keys.primary_key, ["id"]);
        assert!(locked.indexes.is_none());
        assert!(
            waiting.unwrap().rows.is_empty(),
            "still queued for the lock"
        );
        assert_eq!(free.unwrap().indexes.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn an_agent_reads_the_catalog_on_a_session_of_its_own() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };

        app.schema_tree(&id, Whose::Agent).await.unwrap();

        assert!(app.sessions.is_open(&id, Whose::Agent));
        assert!(!app.sessions.is_open(&id, Whose::Reader));
    }
}
