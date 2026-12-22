use serde::Serialize;
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};
use ts_rs::TS;

use crate::error::AppError;

/// Something about a table, or one of its columns, that the schema does not
/// say.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct TableNote {
    pub id: String,
    pub connection_id: String,
    pub schema: String,
    pub table: String,
    /// Absent for a note about the whole table.
    pub column: Option<String>,
    pub note: String,
    /// How the agent that suggested it came to it; absent when the reader
    /// wrote it.
    pub reason: Option<String>,
    /// False for a suggestion the reader has not judged, which no agent is
    /// given.
    pub approved: bool,
}

/// Every connection's, oldest first within a table.
pub async fn list(pool: &SqlitePool) -> Result<Vec<TableNote>, AppError> {
    let rows = sqlx::query(
        "SELECT id, connection_id, schema_name, table_name, column_name, note, reason, approved
         FROM table_notes ORDER BY connection_id, schema_name, table_name, rowid",
    )
    .fetch_all(pool)
    .await?;
    rows.iter().map(row_to_note).collect()
}

/// What an agent is told about one table.
pub async fn approved(
    pool: &SqlitePool,
    connection_id: &str,
    schema: &str,
    table: &str,
) -> Result<Vec<TableNote>, AppError> {
    let rows = sqlx::query(
        "SELECT id, connection_id, schema_name, table_name, column_name, note, reason, approved
         FROM table_notes
         WHERE connection_id = ?1 AND schema_name = ?2 AND table_name = ?3 AND approved = 1
         ORDER BY rowid",
    )
    .bind(connection_id)
    .bind(schema)
    .bind(table)
    .fetch_all(pool)
    .await?;
    rows.iter().map(row_to_note).collect()
}

/// Resolves to false, having written nothing, when the note is a suggestion
/// and `waiting` of them already wait on its connection. Counted in the insert
/// itself, so agents suggesting at once cannot pass the limit together.
pub async fn insert(pool: &SqlitePool, note: &TableNote, waiting: u32) -> Result<bool, AppError> {
    let result = sqlx::query(
        "INSERT INTO table_notes
             (id, connection_id, schema_name, table_name, column_name, note, reason, approved)
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8
         WHERE ?8 OR (SELECT count(*) FROM table_notes
                      WHERE connection_id = ?2 AND approved = 0) < ?9",
    )
    .bind(&note.id)
    .bind(&note.connection_id)
    .bind(&note.schema)
    .bind(&note.table)
    .bind(&note.column)
    .bind(&note.note)
    .bind(&note.reason)
    .bind(note.approved)
    .bind(waiting)
    .execute(pool)
    .await
    .map_err(|e| match &e {
        sqlx::Error::Database(db) if db.is_foreign_key_violation() => {
            AppError::NotFound(note.connection_id.clone())
        }
        _ => noted_twice(e),
    })?;
    Ok(result.rows_affected() > 0)
}

/// Approves it with this wording.
pub async fn keep(pool: &SqlitePool, id: &str, note: &str) -> Result<bool, AppError> {
    let result = sqlx::query("UPDATE table_notes SET note = ?2, approved = 1 WHERE id = ?1")
        .bind(id)
        .bind(note)
        .execute(pool)
        .await
        .map_err(noted_twice)?;
    Ok(result.rows_affected() > 0)
}

pub async fn delete(pool: &SqlitePool, id: &str) -> Result<bool, AppError> {
    let result = sqlx::query("DELETE FROM table_notes WHERE id = ?1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

fn noted_twice(error: sqlx::Error) -> AppError {
    match &error {
        sqlx::Error::Database(e) if e.is_unique_violation() => {
            AppError::Conflict("this is already noted there, or suggested and waiting".into())
        }
        _ => error.into(),
    }
}

fn row_to_note(row: &SqliteRow) -> Result<TableNote, AppError> {
    Ok(TableNote {
        id: row.try_get("id")?,
        connection_id: row.try_get("connection_id")?,
        schema: row.try_get("schema_name")?,
        table: row.try_get("table_name")?,
        column: row.try_get("column_name")?,
        note: row.try_get("note")?,
        reason: row.try_get("reason")?,
        approved: row.try_get("approved")?,
    })
}
