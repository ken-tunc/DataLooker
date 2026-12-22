use std::future::Future;
use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;

use crate::app::App;
use crate::db::connection::{self, ConnectionRecord};
use crate::db::history::{HistoryEntry, Source, KEEP};
use crate::drivers::session::Whose;
use crate::drivers::{QueryPlan, QueryResult};
use crate::error::AppError;

/// Only an agent's results are cut short: a reader scrolls, an agent reads it
/// all into its context.
pub(super) const ROWS: usize = 1_000;

/// The reader's statements have no limit because they can cancel; nobody is
/// watching an agent's.
const WAIT: Duration = Duration::from_secs(60);

impl App {
    pub async fn agent_connections(&self) -> Result<Vec<ConnectionRecord>, AppError> {
        let mut records = connection::list_all(&self.pool).await?;
        records.retain(|record| record.open_to_agents);
        Ok(records)
    }

    /// Refuses a connection the reader has not opened to agents, in the same
    /// words as one that does not exist, so an agent cannot tell which it is.
    pub(super) async fn open_to_agents(&self, connection_id: &str) -> Result<(), AppError> {
        if self.is_open_to_agents(connection_id).await? {
            return Ok(());
        }
        Err(AppError::NotFound(format!(
            "no connection {connection_id} is open to agents; the reader opens one by editing it"
        )))
    }

    pub(super) async fn is_open_to_agents(&self, connection_id: &str) -> Result<bool, AppError> {
        let found = connection::find_by_id(&self.pool, connection_id).await?;
        Ok(found.is_some_and(|record| record.open_to_agents))
    }

    pub async fn run_agent_query(
        &self,
        connection_id: &str,
        sql: &str,
    ) -> Result<QueryResult, AppError> {
        let session = self.session_for(connection_id, Whose::Agent).await?;
        let cancel = CancellationToken::new();
        let started = Instant::now();

        let reading = async {
            let hidden = self.hidden_columns(connection_id).await?;
            let reading = session.prepare_reading(sql, &hidden, &cancel).await?;
            if let Some(scan) = reading.scan {
                self.take_scan(connection_id, scan).await?;
            }
            let result = session
                .execute_reading(&reading, &hidden, ROWS, &cancel)
                .await?;
            // The reader may have hidden a column while it ran.
            if self.hidden_columns(connection_id).await? != hidden {
                return Err(AppError::Conflict(
                    "what the reader hides from agents changed while this ran; run it again".into(),
                ));
            }
            Ok(result)
        };
        let result = tokio::select! {
            result = reading => result,
            () = tokio::time::sleep(WAIT) => {
                // What it left on the wire is why the session goes too.
                cancel.cancel();
                self.sessions.drop_one(connection_id, Whose::Agent);
                Err(AppError::Timeout)
            }
        };

        self.record_run(
            connection_id,
            sql,
            started.elapsed(),
            crate::app::history::rows_returned(&result),
            Source::Agent,
        )
        .await;
        result
    }

    /// Read-only as the reader's Explain is, and logged as an `EXPLAIN` of what
    /// the agent wrote.
    pub async fn explain_agent_query(
        &self,
        connection_id: &str,
        sql: &str,
        analyze: bool,
    ) -> Result<QueryPlan, AppError> {
        let session = self.session_for(connection_id, Whose::Agent).await?;
        let statement = session.explain_statement(sql, analyze)?;
        let started = Instant::now();

        let result = self
            .within(connection_id, Whose::Agent, async {
                let hidden = self.hidden_columns(connection_id).await?;
                session
                    .explain_reading(sql, analyze, &hidden, &CancellationToken::new())
                    .await
            })
            .await;

        self.record_run(
            connection_id,
            &statement,
            started.elapsed(),
            // `EXPLAIN` answers with one row.
            result.as_ref().map(|_| 1),
            Source::Agent,
        )
        .await;
        result
    }

    /// Nobody is watching an agent wait.
    pub(super) async fn within<T>(
        &self,
        connection_id: &str,
        whose: Whose,
        work: impl Future<Output = Result<T, AppError>>,
    ) -> Result<T, AppError> {
        match whose {
            Whose::Reader => work.await,
            Whose::Agent => tokio::time::timeout(WAIT, work).await.unwrap_or_else(|_| {
                self.sessions.drop_one(connection_id, Whose::Agent);
                Err(AppError::Timeout)
            }),
        }
    }

    /// Without the reader's own where a column is hidden: a statement, or what
    /// its failure said, may have the column's values written in it.
    pub async fn agent_query_history(
        &self,
        connection_id: &str,
        limit: u32,
    ) -> Result<Vec<HistoryEntry>, AppError> {
        self.open_to_agents(connection_id).await?;
        let mut entries = crate::db::history::list(&self.pool, connection_id, KEEP).await?;
        if !self.hidden_columns(connection_id).await?.is_empty() {
            entries.retain(|entry| entry.source == Source::Agent);
        }
        entries.truncate(limit as usize);
        Ok(entries)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{mpsc, Arc, Mutex};

    use super::*;
    use crate::app::connections::SaveConnectionInput;
    use crate::app::tests::app_reaching_postgres;
    use crate::db::connection::DriverConfig;
    use crate::secrets::{InMemorySecretStore, SecretStore};

    /// Stands in for macOS asking the reader whether the app may read the
    /// keychain: a read says it began, then waits to be answered.
    struct Asking {
        asked: tokio::sync::mpsc::UnboundedSender<()>,
        answered: Mutex<mpsc::Receiver<()>>,
        store: InMemorySecretStore,
    }

    impl SecretStore for Asking {
        fn get(&self, id: &str) -> Result<Option<String>, AppError> {
            let _ = self.asked.send(());
            let _ = self.answered.lock().unwrap().recv();
            self.store.get(id)
        }
        fn set(&self, id: &str, secret: &str) -> Result<(), AppError> {
            self.store.set(id, secret)
        }
        fn delete(&self, id: &str) -> Result<(), AppError> {
            self.store.delete(id)
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn refuses_a_connection_closed_while_the_keychain_waits_on_the_reader() {
        let (asked_tx, mut asked) = tokio::sync::mpsc::unbounded_channel();
        let (answer, answered) = mpsc::channel();
        // On disk, because the waiting read may still hold the only connection
        // a database in memory has.
        let dir = std::env::temp_dir().join(format!(
            "datalooker-asking-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let app = Arc::new(App::new(
            crate::db::open(&dir).await.unwrap(),
            dir.clone(),
            Box::new(Asking {
                asked: asked_tx,
                answered: Mutex::new(answered),
                store: InMemorySecretStore::default(),
            }),
        ));
        let input = |id: Option<String>, open_to_agents| SaveConnectionInput {
            secret: id.is_none().then(|| "opensesame".into()),
            id,
            label: "Shop".into(),
            config: DriverConfig::Postgres {
                host: "localhost".into(),
                port: 1,
                database: "shop".into(),
                username: "reader".into(),
            },
            command: None,
            command_while_selected: false,
            production: false,
            open_to_agents,
            agent_scan_limit: None,
            time_zone: None,
        };
        let id = app.save_connection(input(None, true)).await.unwrap();

        let reaching = tokio::spawn({
            let (app, id) = (Arc::clone(&app), id.clone());
            async move { app.session_for(&id, Whose::Agent).await.map(|_| ()) }
        });
        asked.recv().await.expect("the keychain asked");
        app.save_connection(input(Some(id), false)).await.unwrap();
        // Every read from here on is answered at once.
        drop(answer);

        let refusal = reaching.await.unwrap().unwrap_err().to_string();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(refusal.contains("open to agents"), "{refusal}");
    }

    #[tokio::test]
    async fn reads_for_an_agent_and_writes_for_nobody() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };

        let read = app.run_agent_query(&id, "SELECT 1 AS one").await;
        assert_eq!(read.expect("a statement that reads").rows.len(), 1);

        // Refused by the server.
        let written = app
            .run_agent_query(&id, "CREATE TABLE agent_was_here (id integer)")
            .await;
        let complaint = written.expect_err("a statement that writes").to_string();
        assert!(
            complaint.contains("read-only"),
            "{complaint} does not say why"
        );
    }

    #[tokio::test]
    async fn cannot_turn_the_reading_off_and_then_write() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };

        // Anyone may set this, but each statement begins its own read-only
        // transaction regardless.
        let _ = app
            .run_agent_query(
                &id,
                "SELECT set_config('default_transaction_read_only', 'off', false)",
            )
            .await;
        let _ = app
            .run_agent_query(&id, "SET default_transaction_read_only = off")
            .await;

        let written = app
            .run_agent_query(&id, "CREATE TABLE agent_turned_it_off (id integer)")
            .await
            .expect_err("a statement that writes");
        assert!(
            written.to_string().contains("read-only"),
            "{written} does not say why"
        );
    }

    #[tokio::test]
    async fn keeps_nothing_an_explained_statement_made() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };

        // Read-only does not stop this under EXPLAIN ANALYZE; the rollback does.
        app.run_agent_query(
            &id,
            "EXPLAIN ANALYZE CREATE TABLE agent_explained_into_being AS SELECT 1",
        )
        .await
        .expect("PostgreSQL lets it through");

        let left = app
            .run_agent_query(
                &id,
                "SELECT to_regclass('agent_explained_into_being') IS NULL",
            )
            .await
            .unwrap();
        assert_eq!(left.rows, vec![vec![serde_json::json!(true)]]);
    }

    #[tokio::test]
    async fn takes_one_statement_at_a_time() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };

        // A second command could end the read-only transaction; PostgreSQL
        // refuses one in a prepared statement.
        let both = app
            .run_agent_query(&id, "SELECT 1; CREATE TABLE agent_snuck_in (id integer)")
            .await
            .expect_err("two statements in one");

        assert!(
            both.to_string().contains("multiple commands"),
            "{both} is not the refusal expected"
        );
    }

    #[tokio::test]
    async fn writes_down_who_ran_it() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };
        app.run_agent_query(&id, "SELECT 2").await.unwrap();
        app.execute_query(&id, "SELECT 3", "a-query").await.unwrap();

        let log = app.query_history(&id).await.unwrap();
        let ran = |sql: &str| {
            log.iter()
                .find(|entry| entry.sql == sql)
                .unwrap_or_else(|| panic!("{sql} is not in the log"))
                .source
        };

        assert_eq!(ran("SELECT 2"), Source::Agent);
        assert_eq!(ran("SELECT 3"), Source::Reader);
    }

    #[tokio::test]
    async fn explains_for_an_agent_and_analyzes_only_what_reads() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };

        let plan = app
            .explain_agent_query(&id, "SELECT 1", true)
            .await
            .expect("a statement that reads");
        assert_eq!(plan.plan["Plan"]["Actual Loops"], 1);

        app.execute_query(
            &id,
            "CREATE TABLE IF NOT EXISTS agent_explain_target (n int)",
            "q1",
        )
        .await
        .expect("the reader writes");
        let written = app
            .explain_agent_query(&id, "INSERT INTO agent_explain_target VALUES (1)", true)
            .await
            .expect_err("a statement that writes");
        assert!(
            written.to_string().contains("read-only"),
            "{written} does not say why"
        );

        let log = app.query_history(&id).await.unwrap();
        let ran = log
            .iter()
            .find(|entry| entry.sql.ends_with(" SELECT 1") && entry.sql.starts_with("EXPLAIN"))
            .expect("the EXPLAIN that ran is in the log");
        assert_eq!(ran.source, Source::Agent);
    }

    #[tokio::test]
    async fn keeps_the_reader_out_of_the_agent_s_session() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };

        // The reader's temporary table is not the agent's to see.
        app.execute_query(&id, "CREATE TEMP TABLE only_ours (id integer)", "q1")
            .await
            .expect("the reader writes");
        let agents = app
            .run_agent_query(&id, "SELECT * FROM only_ours")
            .await
            .expect_err("a temporary table of the reader's is not the agent's");

        assert!(agents.to_string().contains("only_ours"), "{agents}");
    }
}
