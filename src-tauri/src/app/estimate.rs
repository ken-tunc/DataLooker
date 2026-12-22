use tokio_util::sync::CancellationToken;

use crate::app::App;
use crate::drivers::bigquery::Estimate;
use crate::drivers::session::Whose;
use crate::error::AppError;

impl App {
    /// Not logged: nothing ran. Not cancellable either: a dry run is free, and
    /// an answer nobody waits for any more is simply not read.
    pub async fn estimate_query(
        &self,
        connection_id: &str,
        whose: Whose,
        sql: &str,
    ) -> Result<Estimate, AppError> {
        self.within(connection_id, whose, async {
            let session = self.session_for(connection_id, whose).await?;
            let cancel = CancellationToken::new();
            if whose == Whose::Agent {
                let hidden = self.hidden_columns(connection_id).await?;
                if !hidden.is_empty() {
                    // A filter on a hidden column that partitions its table
                    // would be answered by how few bytes are left to scan.
                    let reading = session.prepare_reading(sql, &hidden, &cancel).await?;
                    return session.estimate(&reading.sql, &cancel).await;
                }
            }
            session.estimate(sql, &cancel).await
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::app_reaching_postgres;

    #[tokio::test]
    async fn a_postgresql_statement_has_nothing_to_estimate() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };

        let err = app
            .estimate_query(&id, Whose::Reader, "SELECT 1")
            .await
            .unwrap_err();

        assert!(matches!(err, AppError::Unsupported(_)), "got {err}");
    }
}
