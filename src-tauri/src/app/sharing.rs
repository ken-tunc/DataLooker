//! The reader and an agent looking at the same rows. The reader shares the
//! cells they selected, and nothing else of what is on their screen; an agent
//! shows a statement's rows in a tab, with the ones that matter marked.
//!
//! An agent names a statement and never hands over rows: what the reader is
//! shown is what the database answered, not what an agent says it did.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::broadcast;
use tokio::time::Instant;
use ts_rs::TS;

use crate::app::agent_queries::ROWS;
use crate::app::handoffs::tab_title;
use crate::app::App;
use crate::drivers::{QueryColumn, QueryResult};
use crate::error::AppError;

/// Past these the marks are no longer a pointer at anything, and the list of
/// them would push the rows off the pane.
const MARKS: usize = 20;
/// A sentence or two, in characters.
const NOTE: usize = 300;

/// Where shared cells were read from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../src/bindings/")]
pub enum CellsSource {
    Statement {
        sql: String,
    },
    Table {
        schema: String,
        table: String,
        /// The point in UTC the rows were read as of, or null for now.
        as_of: Option<String>,
    },
}

/// The cells the reader selected, as the grid shows them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct SharedCells {
    pub connection_id: String,
    pub source: CellsSource,
    pub columns: Vec<QueryColumn>,
    #[ts(type = "Array<Array<unknown>>")]
    pub rows: Vec<Vec<Value>>,
    /// Some of the cells hold an edit the reader has not saved, or are in a row
    /// they have not.
    pub unsaved: bool,
}

/// What the reader is told is shared: enough to know it again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct SharedSummary {
    pub connection_id: String,
    pub rows: u32,
    pub columns: Vec<String>,
}

/// Rows an agent points at, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct Mark {
    /// Places in the result's rows, in order; never empty.
    pub rows: Vec<u32>,
    pub note: String,
}

/// A tab an agent opens on rows.
#[derive(Clone, Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct ShownRows {
    pub connection_id: String,
    /// The window names the tab itself when there is none.
    pub title: Option<String>,
    /// What the agent says the rows show.
    pub summary: Option<String>,
    pub sql: String,
    pub result: QueryResult,
    pub marks: Vec<Mark>,
}

/// Which rows to mark, by what they hold rather than by their place: the
/// statement runs again to be shown, and may answer in another order.
pub struct MarkRequest {
    pub values: BTreeMap<String, Value>,
    pub note: String,
}

pub struct ShowRequest<'a> {
    pub connection_id: &'a str,
    pub sql: &'a str,
    pub title: Option<&'a str>,
    pub summary: Option<&'a str>,
    pub marks: Vec<MarkRequest>,
}

impl App {
    /// Replaces what was shared before. Held in memory only, and refused where
    /// no agent could read it, so the reader is not told otherwise.
    pub async fn share_cells(&self, cells: SharedCells) -> Result<(), AppError> {
        if cells.rows.is_empty() || cells.columns.is_empty() {
            return Err(AppError::Validation("there are no cells to share".into()));
        }
        if cells.rows.len() > ROWS {
            return Err(AppError::Validation(format!(
                "an agent is given at most {ROWS} rows at once; select fewer"
            )));
        }
        if !self.is_open_to_agents(&cells.connection_id).await? {
            return Err(closed_to_agents());
        }
        let connection_id = cells.connection_id.clone();
        let hidden = self.hidden_columns(&connection_id).await?;
        self.refuse_hidden(&cells, &hidden).await?;
        {
            // Held while storing: shutting the door takes the server away before it
            // forgets what was shared, so nothing is stored in between.
            let agents = self.agents.lock().unwrap();
            if agents.is_none() {
                return Err(AppError::Conflict(
                    "agents are not being answered; turn that on under Agents".into(),
                ));
            }
            *self.shared.lock().unwrap() = Some(cells);
        }
        // Asked again: the connection may have been closed, and what was shared
        // from it forgotten, between the first answer and the storing.
        let open = self.is_open_to_agents(&connection_id).await;
        if !matches!(open, Ok(true)) {
            self.stop_sharing_from(&connection_id);
            open?;
            return Err(closed_to_agents());
        }
        // So may a column of it have been hidden.
        let now = self.hidden_columns(&connection_id).await;
        if !matches!(&now, Ok(now) if *now == hidden) {
            self.stop_sharing_from(&connection_id);
            now?;
            return Err(AppError::Conflict(
                "what is hidden from agents changed meanwhile; share the cells again".into(),
            ));
        }
        Ok(())
    }

    /// What an agent may read now, if anything. The connection is asked about
    /// at each read, since the reader may have closed it since sharing.
    pub async fn shared_cells(&self) -> Result<Option<SharedCells>, AppError> {
        let Some(cells) = self.shared.lock().unwrap().clone() else {
            return Ok(None);
        };
        let open = self.is_open_to_agents(&cells.connection_id).await?;
        Ok(open.then_some(cells))
    }

    pub async fn shared_summary(&self) -> Result<Option<SharedSummary>, AppError> {
        Ok(self.shared_cells().await?.map(|cells| SharedSummary {
            connection_id: cells.connection_id,
            rows: u32::try_from(cells.rows.len()).unwrap_or(u32::MAX),
            columns: cells.columns.into_iter().map(|c| c.name).collect(),
        }))
    }

    pub fn stop_sharing(&self) {
        *self.shared.lock().unwrap() = None;
    }

    /// Forgets what was shared from one connection, so opening it to agents
    /// again does not bring it back.
    pub(super) fn stop_sharing_from(&self, connection_id: &str) {
        self.shared
            .lock()
            .unwrap()
            .take_if(|cells| cells.connection_id == connection_id);
    }

    /// Runs the statement as any of the agent's and opens what it answered in
    /// a tab. Resolves to what the reader was shown.
    pub async fn show_rows(&self, request: ShowRequest<'_>) -> Result<ShownRows, AppError> {
        let ShowRequest {
            connection_id,
            sql,
            title,
            summary,
            marks,
        } = request;
        self.open_to_agents(connection_id).await?;
        checked(&marks)?;
        // Before running, which on BigQuery is billed.
        let unseen = || AppError::NotFound("a window to show the rows in".into());
        if self.shown.receiver_count() == 0 {
            return Err(unseen());
        }
        if self.handed.is_full(Instant::now()) {
            return Err(crate::app::handoffs::too_many());
        }

        let result = self.run_agent_query(connection_id, sql).await?;
        if result.columns.is_empty() {
            return Err(AppError::Validation(
                "the statement returned no columns to show".into(),
            ));
        }
        let marks = marks
            .into_iter()
            .map(|mark| resolve(mark, &result))
            .collect::<Result<_, _>>()?;
        // The reader may have closed the connection while it ran.
        self.open_to_agents(connection_id).await?;
        if !self.handed.admit(Instant::now()) {
            return Err(crate::app::handoffs::too_many());
        }

        let shown = ShownRows {
            connection_id: connection_id.to_string(),
            title: title.and_then(tab_title),
            summary: summary
                .map(str::trim)
                .filter(|summary| !summary.is_empty())
                .map(str::to_string),
            sql: sql.to_string(),
            result,
            marks,
        };
        self.shown.send(shown.clone()).map_err(|_| unseen())?;
        Ok(shown)
    }

    pub fn shown(&self) -> broadcast::Receiver<ShownRows> {
        self.shown.subscribe()
    }
}

fn closed_to_agents() -> AppError {
    AppError::Conflict("this connection is not open to agents; edit it to open it".into())
}

/// What can be refused without running the statement.
fn checked(marks: &[MarkRequest]) -> Result<(), AppError> {
    if marks.len() > MARKS {
        return Err(AppError::Validation(format!(
            "at most {MARKS} marks; one mark can cover several rows"
        )));
    }
    for mark in marks {
        if mark.values.is_empty() {
            return Err(AppError::Validation(
                "a mark needs at least one column's value to find its rows by".into(),
            ));
        }
        if mark.note.trim().is_empty() || mark.note.chars().count() > NOTE {
            return Err(AppError::Validation(format!(
                "a mark needs a note of at most {NOTE} characters saying why"
            )));
        }
    }
    Ok(())
}

/// A mark that finds nothing is refused rather than dropped: the reader would
/// be shown a claim with nothing under it.
fn resolve(mark: MarkRequest, result: &QueryResult) -> Result<Mark, AppError> {
    let mut wanted = Vec::with_capacity(mark.values.len());
    for (name, value) in &mark.values {
        let mut named = (0..)
            .zip(&result.columns)
            .filter(|(_, column)| column.name == *name)
            .map(|(at, _)| at);
        let column: usize = named.next().ok_or_else(|| {
            AppError::Validation(format!(
                "a mark names the column {name}, which the statement does not return"
            ))
        })?;
        // A join can return two of a name, and a guess could mark other rows
        // than the agent means.
        if named.next().is_some() {
            return Err(AppError::Validation(format!(
                "a mark names the column {name}, which the statement returns more than once; \
                 give each a name of its own with AS"
            )));
        }
        wanted.push((column, value));
    }
    let rows: Vec<u32> = (0u32..)
        .zip(&result.rows)
        .filter(|(_, row)| {
            wanted
                .iter()
                .all(|(column, value)| row.get(*column).is_some_and(|cell| same_value(cell, value)))
        })
        .map(|(at, _)| at)
        .collect();
    if rows.is_empty() {
        let values = serde_json::to_string(&mark.values).unwrap_or_default();
        return Err(AppError::Validation(format!(
            "no row{} holds {values}; give the values as run_query returns them",
            if result.truncated {
                format!(" of the first {}", result.rows.len())
            } else {
                String::new()
            }
        )));
    }
    Ok(Mark {
        rows,
        note: mark.note.trim().to_string(),
    })
}

/// Loose between a number and its text: which of the two a cell crosses as
/// depends on its size, which an agent does not know to keep.
fn same_value(cell: &Value, wanted: &Value) -> bool {
    match (cell, wanted) {
        (Value::Number(number), Value::String(text))
        | (Value::String(text), Value::Number(number)) => number.to_string() == *text,
        (Value::Number(a), Value::Number(b)) => a == b || a.as_f64() == b.as_f64(),
        _ => cell == wanted,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::app::connections::SaveConnectionInput;
    use crate::app::tests::app;
    use crate::db::connection::DriverConfig;

    fn connection(id: Option<String>, open_to_agents: bool) -> SaveConnectionInput {
        SaveConnectionInput {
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
        }
    }

    fn column(name: &str) -> QueryColumn {
        QueryColumn {
            name: name.into(),
            type_name: "INT4".into(),
            instant: false,
        }
    }

    fn cells(connection_id: &str) -> SharedCells {
        SharedCells {
            connection_id: connection_id.into(),
            source: CellsSource::Table {
                schema: "public".into(),
                table: "orders".into(),
                as_of: None,
            },
            columns: vec![column("total")],
            rows: vec![vec![json!(-5)]],
            unsaved: false,
        }
    }

    /// Answering agents, with one connection open to them.
    async fn answering() -> (Arc<App>, String) {
        let app = Arc::new(app().await);
        app.set_agent_access(true).await.unwrap();
        let id = app.save_connection(connection(None, true)).await.unwrap();
        (app, id)
    }

    #[tokio::test]
    async fn gives_an_agent_the_last_cells_shared_until_the_reader_stops() {
        let (app, id) = answering().await;
        assert_eq!(app.shared_cells().await.unwrap(), None);

        app.share_cells(cells(&id)).await.unwrap();
        let second = SharedCells {
            rows: vec![vec![json!(1)], vec![json!(2)]],
            ..cells(&id)
        };
        app.share_cells(second.clone()).await.unwrap();

        assert_eq!(app.shared_cells().await.unwrap(), Some(second));
        assert_eq!(
            app.shared_summary().await.unwrap(),
            Some(SharedSummary {
                connection_id: id,
                rows: 2,
                columns: vec!["total".into()],
            })
        );

        app.stop_sharing();
        assert_eq!(app.shared_cells().await.unwrap(), None);
        app.stop_answering_agents();
    }

    #[tokio::test]
    async fn refuses_what_no_agent_could_or_should_read() {
        let (app, id) = answering().await;
        let closed = app.save_connection(connection(None, false)).await.unwrap();

        let refused = app.share_cells(cells(&closed)).await;
        assert!(matches!(refused, Err(AppError::Conflict(_))), "{refused:?}");
        let too_many = SharedCells {
            rows: vec![vec![json!(1)]; ROWS + 1],
            ..cells(&id)
        };
        let refused = app.share_cells(too_many).await;
        assert!(
            matches!(refused, Err(AppError::Validation(_))),
            "{refused:?}"
        );
        app.set_agent_access(false).await.unwrap();
        let refused = app.share_cells(cells(&id)).await;
        assert!(matches!(refused, Err(AppError::Conflict(_))), "{refused:?}");

        assert_eq!(app.shared_cells().await.unwrap(), None);
    }

    #[tokio::test]
    async fn closing_a_connection_or_the_door_takes_back_what_was_shared() {
        let (app, id) = answering().await;

        app.share_cells(cells(&id)).await.unwrap();
        for open in [false, true] {
            app.save_connection(connection(Some(id.clone()), open))
                .await
                .unwrap();
            assert_eq!(app.shared_cells().await.unwrap(), None);
        }

        app.share_cells(cells(&id)).await.unwrap();
        app.set_agent_access(false).await.unwrap();
        app.set_agent_access(true).await.unwrap();
        assert_eq!(app.shared_cells().await.unwrap(), None);
        app.stop_answering_agents();
    }

    fn result() -> QueryResult {
        QueryResult {
            columns: vec![column("id"), column("status")],
            rows: vec![
                vec![json!(1), json!("paid")],
                vec![json!(2), Value::Null],
                vec![json!("9007199254740993"), json!("paid")],
            ],
            truncated: false,
            elapsed_ms: 1,
            rows_affected: None,
        }
    }

    fn mark(values: Value) -> MarkRequest {
        MarkRequest {
            values: serde_json::from_value(values).unwrap(),
            note: " look ".into(),
        }
    }

    #[test]
    fn finds_marked_rows_by_what_they_hold() {
        let rows = |values| resolve(mark(values), &result()).unwrap().rows;

        assert_eq!(rows(json!({ "status": "paid" })), [0, 2]);
        assert_eq!(rows(json!({ "status": "paid", "id": 1 })), [0]);
        assert_eq!(rows(json!({ "status": null })), [1]);
        assert_eq!(rows(json!({ "id": 1.0 })), [0]);
        // An integer past what JavaScript keeps crosses as text.
        assert_eq!(rows(json!({ "id": 9007199254740993_i64 })), [2]);
        assert_eq!(rows(json!({ "id": "2" })), [1]);
    }

    #[test]
    fn refuses_a_mark_that_points_at_nothing() {
        for (values, complaint) in [
            (json!({ "id": 7 }), "no row holds"),
            // The word, not the absence of a value.
            (json!({ "status": "null" }), "no row holds"),
            (json!({ "total": 1 }), "the column total"),
        ] {
            let refusal = resolve(mark(values), &result()).unwrap_err().to_string();
            assert!(refusal.contains(complaint), "{refusal}");
        }
    }

    #[test]
    fn refuses_a_mark_on_a_name_two_columns_have() {
        let mut joined = result();
        joined.columns[1].name = "id".into();
        let refusal = resolve(mark(json!({ "id": 1 })), &joined)
            .unwrap_err()
            .to_string();
        assert!(refusal.contains("more than once"), "{refusal}");
    }

    #[test]
    fn refuses_marks_that_say_nothing_before_anything_runs() {
        assert!(checked(&[mark(json!({ "id": 1 }))]).is_ok());
        assert!(checked(&[mark(json!({}))]).is_err());
        let mut silent = mark(json!({ "id": 1 }));
        silent.note = "  ".into();
        assert!(checked(&[silent]).is_err());
        let many: Vec<_> = (0..=MARKS).map(|_| mark(json!({ "id": 1 }))).collect();
        assert!(checked(&many).is_err());
    }
}

#[cfg(test)]
mod live {
    use serde_json::json;

    use super::*;
    use crate::app::tests::app_reaching_postgres;

    fn request<'a>(id: &'a str, sql: &'a str, wanted: i32) -> ShowRequest<'a> {
        ShowRequest {
            connection_id: id,
            sql,
            title: Some(" Odd orders "),
            summary: None,
            marks: vec![MarkRequest {
                values: BTreeMap::from([("n".into(), json!(wanted))]),
                note: "the odd one".into(),
            }],
        }
    }

    #[tokio::test]
    async fn shows_the_window_the_rows_with_the_marked_ones_found() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };
        let sql = "SELECT n FROM generate_series(1, 3) n ORDER BY n DESC";

        let unseen = app.show_rows(request(&id, sql, 3)).await;
        assert!(matches!(unseen, Err(AppError::NotFound(_))), "{unseen:?}");

        let mut window = app.shown();
        app.show_rows(request(&id, sql, 3)).await.unwrap();

        let shown = window.recv().await.unwrap();
        assert_eq!(shown.connection_id, id);
        assert_eq!(shown.title.as_deref(), Some("Odd orders"));
        assert_eq!(shown.result.rows, [[json!(3)], [json!(2)], [json!(1)]]);
        assert_eq!(
            shown.marks,
            [Mark {
                rows: vec![0],
                note: "the odd one".into(),
            }]
        );
    }

    #[tokio::test]
    async fn opens_nothing_for_a_write_or_a_mark_that_finds_no_row() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };
        let mut window = app.shown();

        for sql in ["CREATE TABLE shown_into_being (n int)", "SELECT 1 AS n"] {
            app.show_rows(request(&id, sql, 2)).await.unwrap_err();
        }
        assert!(window.try_recv().is_err());
    }

    #[tokio::test]
    async fn counts_with_the_statements_handed_over() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };
        let (_handed, _shown) = (app.handoffs(), app.shown());

        app.show_rows(request(&id, "SELECT 1 AS n", 1))
            .await
            .unwrap();
        while app.hand_to_reader(&id, "SELECT 1", None).await.is_ok() {}

        let logged = app.query_history(&id).await.unwrap().len();
        let refused = app.show_rows(request(&id, "SELECT 1 AS n", 1)).await;
        assert!(matches!(refused, Err(AppError::Conflict(_))), "{refused:?}");
        // Refused before it ran.
        assert_eq!(app.query_history(&id).await.unwrap().len(), logged);
    }
}
