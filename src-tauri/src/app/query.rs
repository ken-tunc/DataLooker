use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use tokio_util::sync::CancellationToken;

use crate::app::App;
use crate::drivers::session::Whose;
use crate::drivers::{QueryPlan, QueryResult, TransactionState, Trial};
use crate::error::AppError;

/// Every row: a result cut short cannot be told from a whole one at a glance,
/// and a statement that runs too long is the reader's to cancel. A table
/// preview is paged instead.
const ROW_LIMIT: usize = usize::MAX;

impl App {
    /// Resolves to how long reaching the server took, in milliseconds.
    pub async fn test_connection(&self, id: &str) -> Result<u32, AppError> {
        let started = Instant::now();
        self.session(id).await?.test().await?;
        Ok(started.elapsed().as_millis().try_into().unwrap_or(u32::MAX))
    }

    pub async fn execute_query(
        &self,
        connection_id: &str,
        sql: &str,
        query_id: &str,
    ) -> Result<QueryResult, AppError> {
        let cancel = self.queries.register(query_id)?;
        let _registration = Registration {
            registry: &self.queries,
            query_id,
        };
        let session = self.session(connection_id).await?;

        let started = Instant::now();
        let result = session.execute(sql, ROW_LIMIT, &cancel).await;
        self.record_run(
            connection_id,
            sql,
            started.elapsed(),
            crate::app::history::rows_returned(&result),
            crate::db::history::Source::Reader,
        )
        .await;
        result
    }

    /// Logged as the `EXPLAIN` that ran, so that it comes back from the history
    /// as what it was.
    pub async fn explain_query(
        &self,
        connection_id: &str,
        sql: &str,
        analyze: bool,
        query_id: &str,
    ) -> Result<QueryPlan, AppError> {
        let cancel = self.queries.register(query_id)?;
        let _registration = Registration {
            registry: &self.queries,
            query_id,
        };
        let session = self.session(connection_id).await?;
        let statement = session.explain_statement(sql, analyze)?;

        let started = Instant::now();
        let result = session.explain(&statement, &cancel).await;
        self.record_run(
            connection_id,
            &statement,
            started.elapsed(),
            // `EXPLAIN` answers with one row.
            result.as_ref().map(|_| 1),
            crate::db::history::Source::Reader,
        )
        .await;
        result
    }

    /// Carries `sql` out and rolls it back, to show the reader what it would
    /// change. Only the window asks: it takes locks, so an agent may not.
    pub async fn try_change(
        &self,
        connection_id: &str,
        sql: &str,
        query_id: &str,
    ) -> Result<Trial, AppError> {
        let cancel = self.queries.register(query_id)?;
        let _registration = Registration {
            registry: &self.queries,
            query_id,
        };
        let session = self.session(connection_id).await?;

        let started = Instant::now();
        let result = session.try_change(sql, &cancel).await;
        self.record_run(
            connection_id,
            sql,
            started.elapsed(),
            result
                .as_ref()
                .map(|trial| trial.inserted + trial.updated + trial.deleted),
            crate::db::history::Source::Trial,
        )
        .await;
        result
    }

    /// Of the reader's session, as its last statement left it. A connection
    /// with no session open has nothing open.
    pub fn transaction_state(&self, connection_id: &str) -> TransactionState {
        self.sessions
            .peek(connection_id, Whose::Reader)
            .map_or(TransactionState::Idle, |session| {
                session.transaction_state()
            })
    }

    pub fn cancel_query(&self, query_id: &str) {
        self.queries.cancel(query_id);
    }
}

/// Keyed by the id the caller made up. Table previews register here too.
#[derive(Default)]
pub struct QueryRegistry(Mutex<HashMap<String, CancellationToken>>);

impl QueryRegistry {
    /// Rejects an id already running rather than replacing its token, which
    /// would leave that query with no way to be cancelled.
    pub(super) fn register(&self, query_id: &str) -> Result<CancellationToken, AppError> {
        let mut running = self.0.lock().unwrap();
        if running.contains_key(query_id) {
            return Err(AppError::Validation(format!(
                "query {query_id} is already running"
            )));
        }
        let token = CancellationToken::new();
        running.insert(query_id.to_string(), token.clone());
        Ok(token)
    }

    pub(super) fn cancel(&self, query_id: &str) {
        let token = self.0.lock().unwrap().get(query_id).cloned();
        if let Some(token) = token {
            token.cancel();
        }
    }

    fn forget(&self, query_id: &str) {
        self.0.lock().unwrap().remove(query_id);
    }
}

pub(super) struct Registration<'a> {
    pub registry: &'a QueryRegistry,
    pub query_id: &'a str,
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        self.registry.forget(self.query_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::app;

    #[tokio::test]
    async fn a_query_on_an_unknown_connection_is_not_found() {
        let app = app().await;

        let err = app
            .execute_query("ghost", "SELECT 1", "q1")
            .await
            .unwrap_err();

        assert!(matches!(err, AppError::NotFound(_)));
    }

    #[test]
    fn a_finished_query_leaves_the_registry_empty() {
        let registry = QueryRegistry::default();
        let token = registry.register("q1").unwrap();
        {
            let _registration = Registration {
                registry: &registry,
                query_id: "q1",
            };
            assert_eq!(registry.0.lock().unwrap().len(), 1);
        }
        assert!(registry.0.lock().unwrap().is_empty());
        assert!(!token.is_cancelled());
    }

    #[test]
    fn cancelling_reaches_the_token_the_query_holds() {
        let registry = QueryRegistry::default();
        let held = registry.register("q1").unwrap();

        registry.cancel("q1");

        assert!(held.is_cancelled());
    }

    #[test]
    fn an_id_already_running_is_rejected_and_keeps_its_token() {
        let registry = QueryRegistry::default();
        let held = registry.register("q1").unwrap();

        let err = registry.register("q1").unwrap_err();

        assert!(matches!(err, AppError::Validation(_)));
        registry.cancel("q1");
        assert!(held.is_cancelled());
    }

    #[test]
    fn cancelling_a_query_that_already_finished_does_nothing() {
        QueryRegistry::default().cancel("q1");
    }
}

/// What only a PostgreSQL can say; see `testing` for which one, and when it is skipped.
#[cfg(test)]
mod live {
    use crate::app::tests::app_reaching_postgres;
    use crate::db::history::Source;
    use crate::drivers::TransactionState;

    #[tokio::test(flavor = "multi_thread")]
    async fn the_reader_gets_every_row_of_a_statement() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };

        let result = app
            .execute_query(&id, "SELECT n FROM generate_series(1, 5001) AS n", "q1")
            .await
            .unwrap();

        assert_eq!(result.rows.len(), 5_001);
        assert!(!result.truncated);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_readers_transaction_is_theirs_alone() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };
        assert_eq!(app.transaction_state(&id), TransactionState::Idle);

        app.execute_query(&id, "BEGIN", "q1").await.unwrap();
        // An agent's session is another session.
        app.run_agent_query(&id, "SELECT 1").await.unwrap();
        assert_eq!(app.transaction_state(&id), TransactionState::Open);

        app.execute_query(&id, "COMMIT", "q2").await.unwrap();
        assert_eq!(app.transaction_state(&id), TransactionState::Idle);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_trial_sees_the_readers_tables_and_is_logged_as_one() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };
        for sql in [
            "CREATE TEMPORARY TABLE theirs (n int)",
            "INSERT INTO theirs VALUES (1), (2)",
        ] {
            app.execute_query(&id, sql, "q1").await.unwrap();
        }

        let trial = app
            .try_change(&id, "DELETE FROM theirs", "q2")
            .await
            .unwrap();
        assert_eq!(trial.deleted, 2);

        let left = app
            .execute_query(&id, "SELECT n FROM theirs", "q3")
            .await
            .unwrap();
        assert_eq!(left.rows.len(), 2);
        let logged = app.query_history(&id).await.unwrap().remove(1);
        assert_eq!(logged.sql, "DELETE FROM theirs");
        assert_eq!(logged.source, Source::Trial);
        assert_eq!(logged.row_count, Some(2));
    }
}
