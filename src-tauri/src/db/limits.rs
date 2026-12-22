//! What agents are held to on a connection they may read: the columns they are
//! not given, and how much they may scan in a day.

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use ts_rs::TS;

use crate::error::AppError;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS, sqlx::FromRow)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct HiddenColumn {
    #[sqlx(rename = "schema_name")]
    pub schema: String,
    #[sqlx(rename = "table_name")]
    pub table: String,
    #[sqlx(rename = "column_name")]
    pub column: String,
}

impl HiddenColumn {
    pub fn of(&self, schema: &str, table: &str) -> bool {
        self.schema == schema && self.table == table
    }
}

impl std::fmt::Display for HiddenColumn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.schema, self.table, self.column)
    }
}

pub async fn hidden(pool: &SqlitePool, connection_id: &str) -> Result<Vec<HiddenColumn>, AppError> {
    Ok(sqlx::query_as(
        "SELECT schema_name, table_name, column_name FROM agent_hidden_columns
          WHERE connection_id = ?1 ORDER BY schema_name, table_name, column_name",
    )
    .bind(connection_id)
    .fetch_all(pool)
    .await?)
}

pub async fn hide(
    pool: &SqlitePool,
    connection_id: &str,
    column: &HiddenColumn,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT OR IGNORE INTO agent_hidden_columns
                (connection_id, schema_name, table_name, column_name)
         VALUES (?1, ?2, ?3, ?4)",
    )
    .bind(connection_id)
    .bind(&column.schema)
    .bind(&column.table)
    .bind(&column.column)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn unhide(
    pool: &SqlitePool,
    connection_id: &str,
    column: &HiddenColumn,
) -> Result<(), AppError> {
    sqlx::query(
        "DELETE FROM agent_hidden_columns
          WHERE connection_id = ?1 AND schema_name = ?2 AND table_name = ?3 AND column_name = ?4",
    )
    .bind(connection_id)
    .bind(&column.schema)
    .bind(&column.table)
    .bind(&column.column)
    .execute(pool)
    .await?;
    Ok(())
}

/// Adds `bytes` to today's, unless that would pass `limit`: then nothing is
/// added and the answer is false. One statement, so two agents at once cannot
/// both take what is left.
pub async fn take(
    pool: &SqlitePool,
    connection_id: &str,
    bytes: i64,
    limit: Option<i64>,
) -> Result<bool, AppError> {
    let taken = sqlx::query(
        "INSERT INTO agent_scans (connection_id, day, bytes)
         SELECT ?1, date('now', 'localtime'), ?2 WHERE ?3 IS NULL OR ?2 <= ?3
         ON CONFLICT (connection_id, day) DO UPDATE SET bytes = bytes + excluded.bytes
          WHERE ?3 IS NULL OR bytes + excluded.bytes <= ?3",
    )
    .bind(connection_id)
    .bind(bytes)
    .bind(limit)
    .execute(pool)
    .await?;
    Ok(taken.rows_affected() > 0)
}

pub async fn scanned_today(pool: &SqlitePool, connection_id: &str) -> Result<i64, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT bytes FROM agent_scans
          WHERE connection_id = ?1 AND day = date('now', 'localtime')",
    )
    .bind(connection_id)
    .fetch_optional(pool)
    .await?
    .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::connection::{insert, ConnectionFields, DriverConfig};
    use crate::db::open_in_memory;

    async fn pool() -> SqlitePool {
        let pool = open_in_memory().await.unwrap();
        let config = DriverConfig::Postgres {
            host: "localhost".into(),
            port: 5432,
            database: "shop".into(),
            username: "reader".into(),
        };
        let fields = ConnectionFields {
            label: "Shop",
            config: &config,
            command: None,
            command_while_selected: false,
            production: false,
            open_to_agents: true,
            agent_scan_limit: None,
            time_zone: None,
        };
        insert(&pool, "c1", fields).await.unwrap();
        pool
    }

    #[tokio::test]
    async fn a_column_is_hidden_once_and_shown_again() {
        let pool = pool().await;
        let email = HiddenColumn {
            schema: "public".into(),
            table: "users".into(),
            column: "email".into(),
        };

        hide(&pool, "c1", &email).await.unwrap();
        hide(&pool, "c1", &email).await.unwrap();
        assert_eq!(
            hidden(&pool, "c1").await.unwrap(),
            std::slice::from_ref(&email)
        );

        unhide(&pool, "c1", &email).await.unwrap();
        assert_eq!(hidden(&pool, "c1").await.unwrap(), []);
    }

    #[tokio::test]
    async fn a_day_s_scans_add_up_to_the_limit_and_no_further() {
        let pool = pool().await;

        assert!(!take(&pool, "c1", 101, Some(100)).await.unwrap());
        assert_eq!(scanned_today(&pool, "c1").await.unwrap(), 0);

        assert!(take(&pool, "c1", 60, Some(100)).await.unwrap());
        assert!(!take(&pool, "c1", 41, Some(100)).await.unwrap());
        assert!(take(&pool, "c1", 40, Some(100)).await.unwrap());
        assert_eq!(scanned_today(&pool, "c1").await.unwrap(), 100);

        // Counted without a limit too, so one set later knows of today's.
        assert!(take(&pool, "c1", 5, None).await.unwrap());
        assert_eq!(scanned_today(&pool, "c1").await.unwrap(), 105);
    }

    #[tokio::test]
    async fn yesterday_s_scans_do_not_count() {
        let pool = pool().await;
        sqlx::query(
            "INSERT INTO agent_scans VALUES ('c1', date('now', 'localtime', '-1 day'), 100)",
        )
        .execute(&pool)
        .await
        .unwrap();

        assert!(take(&pool, "c1", 100, Some(100)).await.unwrap());
    }
}
