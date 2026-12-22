//! What an agent may ask this app for. Each tool is a method on `app::App` —
//! the same entry the window's commands use, so that what an agent can do is
//! what DataLooker can do rather than a second implementation of it.

use std::collections::BTreeMap;
use std::sync::Arc;

use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::model::{ErrorData, Implementation, ServerCapabilities, ServerConfig};
use rmcp::{schemars, tool, tool_handler, tool_router, ServerHandler};
use serde::{Deserialize, Serialize};

use crate::app::blanks::{BlankValue, ValueType, Values};
use crate::app::notes::SuggestedNote;
use crate::app::sharing::{CellsSource, MarkRequest, ShowRequest};
use crate::app::App;

use crate::db::connection::DriverConfig;
use crate::drivers::session::Whose;
use crate::drivers::{ForeignKey, QueryColumn, QueryResult, TableKind};
use crate::error::AppError;

/// An agent wants what was run lately, not the whole log.
const RECENT: u32 = 100;

/// A connection as an agent sees it: what to call it, and what it reaches.
/// The secret is not here and never is — it is the keychain's.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Connection {
    pub id: String,
    pub label: String,
    /// `postgres` or `bigquery`.
    pub driver: String,
    /// The database or project it reaches.
    pub reaches: String,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Table {
    pub schema: String,
    pub name: String,
    /// `table`, `view`, `materialized_view` or `foreign_table`.
    pub kind: String,
    /// What whoever made the table wrote about it, if anything.
    pub comment: Option<String>,
}

/// What a statement run for an agent came back with. The rows are whatever
/// JSON the driver made of the database values, the way the window gets them.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Rows {
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<serde_json::Value>>,
    /// True where there were more rows than an agent is given at once.
    pub truncated: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Column {
    pub name: String,
    /// The type as the database itself names it.
    pub type_name: String,
}

/// One statement that ran, whoever ran it.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Ran {
    pub sql: String,
    pub ran_at: String,
    pub duration_ms: u32,
    pub row_count: Option<u32>,
    pub error: Option<String>,
    /// `reader` for what the person at the window ran, `agent` for what was
    /// run through here, `handoff` for what was opened in the reader's editor
    /// through here and did not run, `trial` for a change the person ran and
    /// rolled back to see what it would do.
    pub source: String,
}

/// What a table holds, and how its rows are told apart and joined to others.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Described {
    pub columns: Vec<Held>,
    /// The primary key's columns, in the key's order; empty when there is
    /// none. BigQuery does not enforce one, so its rows may still repeat.
    pub primary_key: Vec<String>,
    /// The foreign keys this table holds: what to join it to others on.
    pub foreign_keys: Vec<Joined>,
    /// The foreign keys that name this table. Always empty on BigQuery, which
    /// does not say: describe the other table instead.
    pub referenced_by: Vec<Joined>,
    /// What a filter or a sort can use instead of reading the whole table.
    /// Always empty on BigQuery. Null when they could not be read because
    /// something holds a lock on the table: it may still have some.
    pub indexes: Option<Vec<Indexed>>,
    /// What the reader knows about the table that the schema does not say, and
    /// has approved. Where a guess from names or values differs, go by these.
    pub notes: Vec<Noted>,
}

#[derive(Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Noted {
    /// The column it is about, or null for the whole table.
    pub column: Option<String>,
    pub note: String,
}

/// A foreign key: a row of `from` names a row of `to` where each of
/// `from_columns` equals the one of `to_columns` in the same place, but for the
/// last pair where `period` is true.
#[derive(Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Joined {
    pub name: String,
    pub from_schema: String,
    pub from_table: String,
    pub from_columns: Vec<String>,
    pub to_schema: String,
    pub to_table: String,
    pub to_columns: Vec<String>,
    /// True when a row may name nothing, so an inner join would drop it.
    /// BigQuery does not enforce the key, so there a row may name one that is
    /// missing even when this is false.
    pub optional: bool,
    /// True when no two rows name the same one, so the join repeats no row.
    /// On BigQuery this is declared, not enforced: rows may still repeat.
    pub one_to_one: bool,
    /// True when the last column at each end is a range of time or the like.
    /// Join that pair with `&&` (overlaps), not `=`: a row may name several,
    /// whose ranges together cover its own.
    pub period: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Indexed {
    pub name: String,
    /// `btree`, `gin` and so on.
    pub method: String,
    /// The columns or expressions it is on, in order, as `a, lower(b)`.
    pub keys: String,
    /// True when no two rows it holds have the same keys.
    pub unique: bool,
    /// For a partial index, the condition a row meets to be in it. A query
    /// uses the index only if its own filter implies this.
    pub condition: Option<String>,
}

/// A column of a table, as the database describes it.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Held {
    pub name: String,
    /// The type as the database itself names it.
    pub data_type: String,
    pub nullable: bool,
    /// What whoever made the column wrote about it: often what it means, or
    /// in what unit it is kept.
    pub comment: Option<String>,
    /// True when the reader keeps its values from you. No statement may use
    /// it, in a filter or a join either, and `SELECT *` leaves it out.
    pub hidden: bool,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct Named {
    /// The id of a connection, as `list_connections` gives it.
    pub connection_id: String,
    /// The schema the table is in — a dataset, on BigQuery.
    pub schema: String,
    pub table: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct Statement {
    /// The id of a connection, as `list_connections` gives it.
    pub connection_id: String,
    /// A statement that reads. Anything else is refused.
    pub sql: String,
}

/// A statement the reader keeps under a name.
#[derive(Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Template {
    pub name: String,
    /// As the reader wrote it, comments included, with an `@name` where each
    /// value goes.
    pub sql: String,
    /// The names `run_template` needs a value for, without the `@`.
    pub blanks: Vec<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct Called {
    /// The id of a connection, as `list_connections` gives it.
    pub connection_id: String,
    /// The template's name, as `list_templates` gives it.
    pub template: String,
    /// A value for every blank, by its name without the `@`. A string is
    /// quoted as text, which is also how a date is given; a number, a boolean
    /// and null are written as themselves. Where the blank stands for a table,
    /// a column or an expression, give `{"sql": "…"}`, written in as it is; so
    /// too for a number of more than 15 digits, which JSON may round.
    #[serde(default)]
    pub values: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct Explain {
    /// The id of a connection, as `list_connections` gives it. PostgreSQL only.
    pub connection_id: String,
    /// The statement to explain.
    pub sql: String,
    /// Carry the statement out to measure each step, rather than only
    /// estimate. It runs in a read-only transaction that is rolled back, so a
    /// statement that writes is refused.
    #[serde(default)]
    pub analyze: bool,
}

/// PostgreSQL's plan, as `EXPLAIN (FORMAT JSON)` writes it.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Planned {
    /// Holds `Plan`, the tree of nodes, and when analyzed `Planning Time` and
    /// `Execution Time` in milliseconds. A node's `Actual Total Time` and
    /// `Actual Rows` are per loop: multiply by `Actual Loops`.
    pub plan: serde_json::Value,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct Estimated {
    /// The id of a connection, as `list_connections` gives it. BigQuery only.
    pub connection_id: String,
    /// The statement to estimate. Nothing runs, whatever it is.
    pub sql: String,
}

/// What BigQuery says a statement would scan, before it is run.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Scan {
    /// Bytes it would read, an upper bound unless `at_least`. On-demand pricing
    /// bills these.
    pub bytes: u64,
    /// True when the statement runs a string as SQL (`EXECUTE IMMEDIATE`),
    /// which the dry run does not read: then `bytes` is only a lower bound.
    pub at_least: bool,
    /// Partitioned tables the statement names but never filters on the column
    /// they are partitioned by, so every partition is read.
    pub unpruned: Vec<Unfiltered>,
    /// Bytes you may still scan today on this connection; a statement over it
    /// is refused before it runs. Null when the reader set no limit.
    pub left_today: Option<u64>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Unfiltered {
    /// `project.dataset.table`.
    pub table: String,
    /// The column a filter would have to name to read fewer partitions.
    pub column: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct Handed {
    /// The id of a connection, as `list_connections` gives it.
    pub connection_id: String,
    /// The statement, as the reader is to read it before running it.
    pub sql: String,
    /// A few words naming what it does, for the tab.
    #[serde(default)]
    pub title: Option<String>,
}

/// The cells the reader selected and shared, and nothing around them.
#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct Shared {
    pub connection_id: String,
    /// The statement whose rows they are from. Null when they are a table's.
    pub sql: Option<String>,
    /// The table they are from. Null when they are a statement's.
    pub table: Option<SharedTable>,
    pub columns: Vec<Column>,
    /// As the reader sees them: a point in time is in their time zone, with
    /// its offset, where `run_query` gives it in UTC.
    pub rows: Vec<Vec<serde_json::Value>>,
    /// True when some cells hold edits the reader has not saved, or are in a
    /// row they have not saved, so the database holds something else.
    pub unsaved: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct SharedTable {
    pub schema: String,
    pub name: String,
    /// The point in time the rows were read as of, when the reader was looking
    /// at the table's past. Null when they were read as they are now.
    pub as_of: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct Show {
    /// The id of a connection, as `list_connections` gives it.
    pub connection_id: String,
    /// A statement that reads. Its rows are what the reader is shown, up to a
    /// thousand, so select the columns that make the point.
    pub sql: String,
    /// A few words naming the rows, for the tab.
    #[serde(default)]
    pub title: Option<String>,
    /// What the rows show, in a sentence or two, for above them.
    #[serde(default)]
    pub summary: Option<String>,
    /// The rows that matter. At most twenty marks; one may cover several rows.
    #[serde(default)]
    pub marks: Vec<Marked>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct Marked {
    /// Column names and the values that tell the row or rows, as `run_query`
    /// returns them: `{"id": 42}`. Every one has to match.
    pub values: BTreeMap<String, serde_json::Value>,
    /// Why these rows matter, for the reader.
    pub note: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct Suggested {
    /// The id of a connection, as `list_connections` gives it.
    pub connection_id: String,
    /// The schema the table is in — a dataset, on BigQuery.
    pub schema: String,
    pub table: String,
    /// The column it is about, as `describe_table` names it. Leave it out for
    /// the whole table; for a field inside a column, name the column.
    #[serde(default)]
    pub column: Option<String>,
    /// One fact, such as "9 means the customer left", in at most 500
    /// characters. Do not quote personal data from the rows.
    pub note: String,
    /// How you came to it, for the reader to judge it by, in at most 500
    /// characters.
    pub reason: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub struct Of {
    /// The id of a connection, as `list_connections` gives it.
    pub connection_id: String,
}

#[derive(Clone)]
pub struct Agent {
    app: Arc<App>,
}

#[tool_router]
impl Agent {
    pub fn new(app: Arc<App>) -> Self {
        Self { app }
    }

    #[tool(
        name = "list_connections",
        description = "The databases the reader has opened to agents. Every other tool takes one of these ids."
    )]
    async fn list_connections(&self) -> Result<Json<Vec<Connection>>, ErrorData> {
        let records = self.app.agent_connections().await.map_err(refused)?;
        Ok(Json(records.into_iter().map(Connection::from).collect()))
    }

    #[tool(
        name = "list_tables",
        description = "What a connection holds: every schema and the tables in it. What a table holds is asked for separately."
    )]
    async fn list_tables(
        &self,
        Parameters(Of { connection_id }): Parameters<Of>,
    ) -> Result<Json<Vec<Table>>, ErrorData> {
        let tree = self
            .app
            .schema_tree(&connection_id, Whose::Agent)
            .await
            .map_err(refused)?;
        Ok(Json(
            tree.schemas
                .into_iter()
                .flat_map(|schema| {
                    schema.tables.into_iter().map(move |table| Table {
                        schema: schema.name.clone(),
                        name: table.name,
                        kind: kind_name(table.kind).to_string(),
                        comment: table.comment,
                    })
                })
                .collect(),
        ))
    }

    #[tool(
        name = "describe_table",
        description = "What one table holds: its columns with their types and comments, its primary key, the foreign keys that join it to other tables, its indexes, and the notes the reader keeps on it. Ask for this before writing a statement about a table, and join on the keys it gives rather than on names that look alike."
    )]
    async fn describe_table(
        &self,
        Parameters(Named {
            connection_id,
            schema,
            table,
        }): Parameters<Named>,
    ) -> Result<Json<Described>, ErrorData> {
        let described = self
            .app
            .describe_table(&connection_id, &schema, &table)
            .await
            .map_err(refused)?;
        Ok(Json(Described {
            columns: described
                .columns
                .into_iter()
                .map(|column| Held {
                    hidden: described
                        .hidden
                        .iter()
                        .any(|hidden| hidden.eq_ignore_ascii_case(&column.name)),
                    name: column.name,
                    data_type: column.data_type,
                    nullable: column.nullable,
                    comment: column.comment,
                })
                .collect(),
            primary_key: described.keys.primary_key,
            foreign_keys: joined(described.keys.foreign_keys),
            referenced_by: joined(described.keys.referenced_by),
            indexes: described.indexes.map(|indexes| {
                indexes
                    .into_iter()
                    .filter(|index| index.valid)
                    .map(|index| Indexed {
                        name: index.name,
                        method: index.method,
                        keys: index.keys,
                        unique: index.unique,
                        condition: index.condition,
                    })
                    .collect()
            }),
            notes: described
                .notes
                .into_iter()
                .map(|note| Noted {
                    column: note.column,
                    note: note.note,
                })
                .collect(),
        }))
    }

    #[tool(
        name = "run_query",
        description = "Run a statement that reads, and answer with its rows. Anything that would write is refused, and what comes back is capped at a thousand rows."
    )]
    async fn run_query(
        &self,
        Parameters(Statement { connection_id, sql }): Parameters<Statement>,
    ) -> Result<Json<Rows>, ErrorData> {
        let result = self
            .app
            .run_agent_query(&connection_id, &sql)
            .await
            .map_err(refused)?;
        Ok(Json(Rows::from(result)))
    }

    #[tool(
        name = "list_templates",
        description = "The statements the reader keeps, by name, with the blanks each one asks for on this connection. Look here before writing a statement of your own: where one answers the question, it is how the reader defines it. They are kept for every connection alike, so one may name tables this connection does not have."
    )]
    async fn list_templates(
        &self,
        Parameters(Of { connection_id }): Parameters<Of>,
    ) -> Result<Json<Vec<Template>>, ErrorData> {
        let templates = self
            .app
            .agent_templates(&connection_id)
            .await
            .map_err(refused)?;
        Ok(Json(
            templates
                .into_iter()
                .map(|template| Template {
                    name: template.name,
                    sql: template.sql,
                    blanks: template.blanks,
                })
                .collect(),
        ))
    }

    #[tool(
        name = "run_template",
        description = "Run one of the reader's templates with its blanks filled in, and answer with its rows. Held to what run_query is: one that writes is refused, and what comes back is capped at a thousand rows."
    )]
    async fn run_template(
        &self,
        Parameters(Called {
            connection_id,
            template,
            values,
        }): Parameters<Called>,
    ) -> Result<Json<Rows>, ErrorData> {
        let values = values
            .into_iter()
            .map(|(name, value)| Ok((name.clone(), blank_value(&name, value)?)))
            .collect::<Result<Values, AppError>>()
            .map_err(refused)?;
        let result = self
            .app
            .run_agent_template(&connection_id, &template, &values)
            .await
            .map_err(refused)?;
        Ok(Json(Rows::from(result)))
    }

    #[tool(
        name = "explain_query",
        description = "How PostgreSQL would run a statement: its plan, estimated, or with analyze measured by running it read-only. Use it to find why a query is slow."
    )]
    async fn explain_query(
        &self,
        Parameters(Explain {
            connection_id,
            sql,
            analyze,
        }): Parameters<Explain>,
    ) -> Result<Json<Planned>, ErrorData> {
        let explained = self
            .app
            .explain_agent_query(&connection_id, &sql, analyze)
            .await
            .map_err(refused)?;
        Ok(Json(Planned {
            plan: explained.plan,
        }))
    }

    #[tool(
        name = "estimate_query",
        description = "What a BigQuery statement would scan, from a dry run that bills nothing: its bytes, which BigQuery bills for, and each partitioned table it would read whole. Ask before running a statement over a large table."
    )]
    async fn estimate_query(
        &self,
        Parameters(Estimated { connection_id, sql }): Parameters<Estimated>,
    ) -> Result<Json<Scan>, ErrorData> {
        let estimate = self
            .app
            .estimate_query(&connection_id, Whose::Agent, &sql)
            .await
            .map_err(refused)?;
        let left_today = self.app.scan_left(&connection_id).await.map_err(refused)?;
        Ok(Json(Scan {
            left_today,
            bytes: estimate.bytes,
            at_least: estimate.at_least,
            unpruned: estimate
                .unpruned
                .into_iter()
                .map(|table| Unfiltered {
                    table: table.table,
                    column: table.column,
                })
                .collect(),
        }))
    }

    #[tool(
        name = "open_in_editor",
        description = "Hand a statement you may not run — a migration, an UPDATE that fixes data — to the person at the window. It opens in a new editor tab on that connection and nothing runs: they read it and run it, or not. On PostgreSQL they can first try a single INSERT, UPDATE or DELETE, which rolls it back and shows them each row before and after, so hand over one statement at a time where you can. At most five a minute."
    )]
    async fn open_in_editor(
        &self,
        Parameters(Handed {
            connection_id,
            sql,
            title,
        }): Parameters<Handed>,
    ) -> Result<String, ErrorData> {
        self.app
            .hand_to_reader(&connection_id, &sql, title.as_deref())
            .await
            .map_err(refused)?;
        Ok("Opened in the reader's editor. It has not run.".to_string())
    }

    #[tool(
        name = "shared_cells",
        description = "The cells the person at the window selected and shared with you. Read this when they ask about \"this\", \"these rows\" or what they shared. Only the selection is given, with the statement or table it is from; ask them to share more if you need it."
    )]
    async fn shared_cells(&self) -> Result<Json<Shared>, ErrorData> {
        let cells = self
            .app
            .shared_cells()
            .await
            .and_then(|cells| {
                cells.ok_or_else(|| {
                    AppError::NotFound(
                        "nothing is shared; the reader shares cells by selecting them, \
                         right-clicking and choosing Share with agents"
                            .into(),
                    )
                })
            })
            .map_err(refused)?;
        let (sql, table) = match cells.source {
            CellsSource::Statement { sql } => (Some(sql), None),
            CellsSource::Table {
                schema,
                table,
                as_of,
            } => (
                None,
                Some(SharedTable {
                    schema,
                    name: table,
                    as_of,
                }),
            ),
        };
        Ok(Json(Shared {
            connection_id: cells.connection_id,
            sql,
            table,
            columns: columns(cells.columns),
            rows: cells.rows,
            unsaved: cells.unsaved,
        }))
    }

    #[tool(
        name = "show_rows",
        description = "Show the person at the window the rows behind your answer. The statement runs, read-only, and its rows open in a new tab with the ones you mark highlighted beside your notes, and the window comes to the front. Use it when seeing the rows helps them judge a finding, not for every query. It runs the statement again, which BigQuery bills again. At most five tabs a minute, counting open_in_editor's."
    )]
    async fn show_rows(
        &self,
        Parameters(Show {
            connection_id,
            sql,
            title,
            summary,
            marks,
        }): Parameters<Show>,
    ) -> Result<String, ErrorData> {
        let shown = self
            .app
            .show_rows(ShowRequest {
                connection_id: &connection_id,
                sql: &sql,
                title: title.as_deref(),
                summary: summary.as_deref(),
                marks: marks
                    .into_iter()
                    .map(|mark| MarkRequest {
                        values: mark.values,
                        note: mark.note,
                    })
                    .collect(),
            })
            .await
            .map_err(refused)?;
        let marked: std::collections::BTreeSet<u32> = shown
            .marks
            .iter()
            .flat_map(|mark| mark.rows.iter().copied())
            .collect();
        Ok(format!(
            "Opened for the reader: {} rows{}, {} of them marked.",
            shown.result.rows.len(),
            if shown.result.truncated {
                ", which is not all there are"
            } else {
                ""
            },
            marked.len()
        ))
    }

    #[tool(
        name = "suggest_note",
        description = "Suggest a note on a table or column for the person at the window to keep: something you worked out, or they told you, that the schema does not say and the next query would get wrong, such as what a status code means or whether an amount includes tax. It is kept in DataLooker, never written to the database, and describe_table gives it only once they approve it. Read describe_table's notes first, and do not suggest what a comment already says."
    )]
    async fn suggest_note(
        &self,
        Parameters(Suggested {
            connection_id,
            schema,
            table,
            column,
            note,
            reason,
        }): Parameters<Suggested>,
    ) -> Result<String, ErrorData> {
        self.app
            .suggest_note(SuggestedNote {
                connection_id: &connection_id,
                schema: &schema,
                table: &table,
                column: column.as_deref(),
                note: &note,
                reason: &reason,
            })
            .await
            .map_err(refused)?;
        Ok("Suggested. The reader approves it under Agents, or not.".to_string())
    }

    #[tool(
        name = "query_history",
        description = "What has been run against a connection lately, by the person at the window as well as through here. Newest first. Where the reader hides a column from you, only what was run through here."
    )]
    async fn query_history(
        &self,
        Parameters(Of { connection_id }): Parameters<Of>,
    ) -> Result<Json<Vec<Ran>>, ErrorData> {
        let entries = self
            .app
            .agent_query_history(&connection_id, RECENT)
            .await
            .map_err(refused)?;
        Ok(Json(
            entries
                .into_iter()
                .map(|entry| Ran {
                    sql: entry.sql,
                    ran_at: entry.ran_at,
                    duration_ms: entry.duration_ms,
                    row_count: entry.row_count,
                    error: entry.error,
                    source: match entry.source {
                        crate::db::history::Source::Reader => "reader".to_string(),
                        crate::db::history::Source::Agent => "agent".to_string(),
                        crate::db::history::Source::Handoff => "handoff".to_string(),
                        crate::db::history::Source::Trial => "trial".to_string(),
                    },
                })
                .collect(),
        ))
    }
}

#[tool_handler]
impl ServerHandler for Agent {
    fn get_info(&self) -> ServerConfig {
        Self::about()
    }
}

impl Agent {
    /// What a reader would otherwise have to put in their prompt.
    fn about() -> ServerConfig {
        // Assigned field by field because both structs are non-exhaustive.
        let mut who = Implementation::default();
        who.name = "datalooker".to_string();
        who.version = env!("CARGO_PKG_VERSION").to_string();

        let mut about = ServerConfig::default();
        about.capabilities = ServerCapabilities::builder().enable_tools().build();
        about.server_info = who;
        about.instructions = Some(
            "DataLooker reaches the databases its reader has opened to agents. Start with \
             list_connections; everything else takes one of those ids. You may \
             only read; a statement that writes is handed to the reader with \
             open_in_editor. The reader keeps statements they trust: see \
             list_templates before writing your own. When they ask about cells \
             they selected, read shared_cells; to show them the rows behind an \
             answer, use show_rows. When you learn what a table or column means \
             that its schema does not say, suggest_note. A column \
             describe_table lists as hidden is one the reader keeps from you: no \
             statement can use it."
                .to_string(),
        );
        about
    }
}

impl From<crate::db::connection::ConnectionRecord> for Connection {
    fn from(record: crate::db::connection::ConnectionRecord) -> Self {
        let (driver, reaches) = match &record.config {
            DriverConfig::Postgres {
                host,
                port,
                database,
                ..
            } => ("postgres", format!("{host}:{port}/{database}")),
            DriverConfig::BigQuery {
                project_id,
                location,
                ..
            } => ("bigquery", format!("{project_id} in {location}")),
        };
        Self {
            id: record.id,
            label: record.label,
            driver: driver.to_string(),
            reaches,
        }
    }
}

impl From<QueryResult> for Rows {
    fn from(result: QueryResult) -> Self {
        Self {
            columns: columns(result.columns),
            rows: result.rows,
            truncated: result.truncated,
        }
    }
}

/// As `Called::values` documents it.
fn blank_value(name: &str, value: serde_json::Value) -> Result<BlankValue, AppError> {
    use serde_json::Value;

    let (kind, text) = match value {
        Value::String(text) => (ValueType::Text, text),
        Value::Number(number) if may_be_rounded(&number) => {
            return Err(AppError::Validation(format!(
                "@{name}: JSON may have rounded this number; give {{\"sql\": \"…\"}} with its digits"
            )))
        }
        Value::Number(number) => (ValueType::Number, number.to_string()),
        Value::Bool(yes) => (ValueType::Boolean, yes.to_string()),
        Value::Null => (ValueType::Null, String::new()),
        Value::Object(mut raw) if raw.len() == 1 => match raw.remove("sql") {
            Some(Value::String(sql)) => (ValueType::Raw, sql),
            _ => return Err(not_a_value(name)),
        },
        Value::Object(_) | Value::Array(_) => return Err(not_a_value(name)),
    };
    Ok(BlankValue { kind, text })
}

/// An integer that fits 64 bits is read exactly; anything else is read as an
/// `f64`, whose digits are sure only up to the fifteenth.
fn may_be_rounded(number: &serde_json::Number) -> bool {
    if !number.is_f64() {
        return false;
    }
    let text = number.to_string();
    let mantissa = text.split(['e', 'E']).next().unwrap_or_default();
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    // The digits may be few because the rest were rounded away to zeros.
    digits.trim_matches('0').len() > 15 || number.as_f64().is_some_and(|n| n.abs() >= 1e15)
}

fn not_a_value(name: &str) -> AppError {
    AppError::Validation(format!(
        "@{name}: give a string, a number, a boolean, null or {{\"sql\": \"…\"}}"
    ))
}

fn columns(columns: Vec<QueryColumn>) -> Vec<Column> {
    columns
        .into_iter()
        .map(|column| Column {
            name: column.name,
            type_name: column.type_name,
        })
        .collect()
}

fn joined(keys: Vec<ForeignKey>) -> Vec<Joined> {
    keys.into_iter()
        .map(|key| Joined {
            name: key.name,
            from_schema: key.from_schema,
            from_table: key.from_table,
            from_columns: key.from_columns,
            to_schema: key.to_schema,
            to_table: key.to_table,
            to_columns: key.to_columns,
            optional: key.optional,
            one_to_one: key.one_to_one,
            period: key.temporal,
        })
        .collect()
}

/// As `Table::kind` documents it.
fn kind_name(kind: TableKind) -> &'static str {
    match kind {
        TableKind::Table => "table",
        TableKind::View => "view",
        TableKind::MaterializedView => "materialized_view",
        TableKind::ForeignTable => "foreign_table",
    }
}

/// The app's own message, which an agent reads the way a reader reads a toast.
fn refused(e: AppError) -> ErrorData {
    ErrorData::internal_error(e.to_string(), None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::blanks::{self, Dialect};
    use crate::app::connections::SaveConnectionInput;
    use crate::app::templates::SaveTemplateInput;
    use crate::db::connection::ConnectionRecord;

    fn record(config: DriverConfig) -> ConnectionRecord {
        ConnectionRecord {
            id: "c1".into(),
            label: "Warehouse".into(),
            config,
            command: None,
            command_while_selected: false,
            production: false,
            open_to_agents: false,
            agent_scan_limit: None,
            time_zone: None,
            created_at: "2026-09-26T00:00:00Z".into(),
        }
    }

    #[test]
    fn says_what_a_connection_reaches_without_its_user() {
        let postgres = Connection::from(record(DriverConfig::Postgres {
            host: "db.internal".into(),
            port: 5433,
            database: "shop".into(),
            username: "reader".into(),
        }));
        assert_eq!(postgres.driver, "postgres");
        assert_eq!(postgres.reaches, "db.internal:5433/shop");

        let bigquery = Connection::from(record(DriverConfig::BigQuery {
            project_id: "analytics".into(),
            location: "EU".into(),
            credentials: Default::default(),
        }));
        assert_eq!(bigquery.driver, "bigquery");
        assert_eq!(bigquery.reaches, "analytics in EU");
    }

    #[test]
    fn names_each_kind_of_table_as_documented() {
        let named = [
            TableKind::Table,
            TableKind::View,
            TableKind::MaterializedView,
            TableKind::ForeignTable,
        ]
        .map(kind_name);
        assert_eq!(
            named,
            ["table", "view", "materialized_view", "foreign_table"]
        );
    }

    #[tokio::test]
    async fn hands_nothing_to_a_connection_that_is_not_there() {
        let app = Arc::new(crate::app::tests::app().await);
        let mut window = app.handoffs();
        let agent = Agent::new(Arc::clone(&app));

        let refusal = agent
            .open_in_editor(Parameters(Handed {
                connection_id: "nowhere".into(),
                sql: "DROP TABLE orders".into(),
                title: None,
            }))
            .await
            .expect_err("a connection that does not exist");
        assert!(refusal.message.contains("nowhere"), "{}", refusal.message);
        assert!(window.try_recv().is_err());
    }

    /// Every tool that takes a connection, asked about `id`.
    async fn refusals(agent: &Agent, id: &str) -> Vec<(&'static str, Option<String>)> {
        let of = || {
            Parameters(Of {
                connection_id: id.into(),
            })
        };
        let sql = || "SELECT 1".to_string();
        let said = |e: ErrorData| e.message.to_string();
        vec![
            ("list_tables", agent.list_tables(of()).await.err().map(said)),
            (
                "describe_table",
                agent
                    .describe_table(Parameters(Named {
                        connection_id: id.into(),
                        schema: "public".into(),
                        table: "orders".into(),
                    }))
                    .await
                    .err()
                    .map(said),
            ),
            (
                "run_query",
                agent
                    .run_query(Parameters(Statement {
                        connection_id: id.into(),
                        sql: sql(),
                    }))
                    .await
                    .err()
                    .map(said),
            ),
            (
                "list_templates",
                agent.list_templates(of()).await.err().map(said),
            ),
            (
                "run_template",
                agent
                    .run_template(Parameters(Called {
                        connection_id: id.into(),
                        template: "Orders".into(),
                        values: BTreeMap::new(),
                    }))
                    .await
                    .err()
                    .map(said),
            ),
            (
                "explain_query",
                agent
                    .explain_query(Parameters(Explain {
                        connection_id: id.into(),
                        sql: sql(),
                        analyze: false,
                    }))
                    .await
                    .err()
                    .map(said),
            ),
            (
                "estimate_query",
                agent
                    .estimate_query(Parameters(Estimated {
                        connection_id: id.into(),
                        sql: sql(),
                    }))
                    .await
                    .err()
                    .map(said),
            ),
            (
                "open_in_editor",
                agent
                    .open_in_editor(Parameters(Handed {
                        connection_id: id.into(),
                        sql: sql(),
                        title: None,
                    }))
                    .await
                    .err()
                    .map(said),
            ),
            (
                "show_rows",
                agent
                    .show_rows(Parameters(Show {
                        connection_id: id.into(),
                        sql: sql(),
                        title: None,
                        summary: None,
                        marks: vec![],
                    }))
                    .await
                    .err()
                    .map(said),
            ),
            (
                "suggest_note",
                agent
                    .suggest_note(Parameters(Suggested {
                        connection_id: id.into(),
                        schema: "public".into(),
                        table: "orders".into(),
                        column: None,
                        note: "Before tax".into(),
                        reason: "The reader said so".into(),
                    }))
                    .await
                    .err()
                    .map(said),
            ),
            (
                "query_history",
                agent.query_history(of()).await.err().map(said),
            ),
        ]
    }

    #[tokio::test]
    async fn a_connection_closed_to_agents_is_as_good_as_not_there() {
        let app = Arc::new(crate::app::tests::app().await);
        let mut window = app.handoffs();
        let mut shown = app.shown();
        let mut ids = Vec::new();
        for open_to_agents in [true, false] {
            let saved = app
                .save_connection(SaveConnectionInput {
                    id: None,
                    label: if open_to_agents { "Open" } else { "Closed" }.into(),
                    config: DriverConfig::Postgres {
                        host: "localhost".into(),
                        // Nothing listens there: only the refusal is asked for.
                        port: 1,
                        database: "shop".into(),
                        username: "reader".into(),
                    },
                    secret: Some("opensesame".into()),
                    command: None,
                    command_while_selected: false,
                    production: false,
                    open_to_agents,
                    agent_scan_limit: None,
                    time_zone: None,
                })
                .await
                .unwrap();
            ids.push(saved);
        }
        let agent = Agent::new(Arc::clone(&app));

        let Json(listed) = agent.list_connections().await.unwrap();
        let labels: Vec<_> = listed.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["Open"]);

        // Word for word what a connection that does not exist is told, but for
        // the id.
        let closed = refusals(&agent, &ids[1]).await;
        let missing = refusals(&agent, "nowhere").await;
        for ((tool, closed), (_, missing)) in closed.into_iter().zip(missing) {
            let closed = closed.unwrap_or_else(|| panic!("{tool} answered"));
            assert!(closed.contains("open to agents"), "{tool}: {closed}");
            assert_eq!(Some(closed.replace(&ids[1], "nowhere")), missing, "{tool}");
        }
        assert!(window.try_recv().is_err());
        assert!(shown.try_recv().is_err());

        // The open one gets as far as each tool can without a server.
        for (tool, refusal) in refusals(&agent, &ids[0]).await {
            let refusal = refusal.unwrap_or_default();
            assert!(!refusal.contains("open to agents"), "{tool}: {refusal}");
        }
    }

    #[test]
    fn writes_each_json_value_as_its_own_type() {
        use serde_json::json;

        let written = [
            json!("2026-12-01"),
            json!(1.5),
            json!(9_007_199_254_740_993_i64),
            json!(false),
            json!(null),
            json!({"sql": "now()"}),
        ]
        .map(|value| {
            let values = Values::from([("v".into(), blank_value("v", value).unwrap())]);
            blanks::fill("@v", Dialect::Postgres, &values).sql
        });
        assert_eq!(
            written,
            [
                "'2026-12-01'",
                "1.5",
                "9007199254740993",
                "FALSE",
                "NULL",
                "now()"
            ]
        );

        for other in [
            json!([1]),
            json!({}),
            json!({"sql": 1}),
            json!({"raw": "x"}),
        ] {
            assert!(blank_value("v", other.clone()).is_err(), "{other}");
        }
    }

    #[test]
    fn refuses_a_number_json_may_have_rounded() {
        let read = |text: &str| blank_value("v", serde_json::from_str(text).unwrap());

        for exact in ["18446744073709551615", "-0.1", "1234567890.12345", "1e-20"] {
            assert!(read(exact).is_ok(), "{exact}");
        }
        for rounded in [
            "123456789012345678901",
            "100000000000000000001",
            "1234567890123456.78",
            "0.12345678901234567890",
        ] {
            assert!(read(rounded).is_err(), "{rounded}");
        }
    }

    /// An app with a connection nothing listens behind, open to agents.
    async fn agent_with_a_template(sql: &str) -> (Agent, String) {
        let app = Arc::new(crate::app::tests::app().await);
        let id = app
            .save_connection(SaveConnectionInput {
                id: None,
                label: "Open".into(),
                config: DriverConfig::Postgres {
                    host: "localhost".into(),
                    port: 1,
                    database: "shop".into(),
                    username: "reader".into(),
                },
                secret: Some("opensesame".into()),
                command: None,
                command_while_selected: false,
                production: false,
                open_to_agents: true,
                agent_scan_limit: None,
                time_zone: None,
            })
            .await
            .unwrap();
        app.save_template(SaveTemplateInput {
            id: None,
            name: "Monthly sales".into(),
            sql: sql.into(),
        })
        .await
        .unwrap();
        (Agent::new(app), id)
    }

    #[tokio::test]
    async fn lists_each_template_with_the_blanks_to_fill() {
        let sql = "SELECT sum(total) FROM orders WHERE month = @month AND shop = @shop";
        let (agent, id) = agent_with_a_template(sql).await;

        let Json(templates) = agent
            .list_templates(Parameters(Of { connection_id: id }))
            .await
            .unwrap();
        assert_eq!(
            templates,
            [Template {
                name: "Monthly sales".into(),
                sql: sql.into(),
                blanks: vec!["month".into(), "shop".into()],
            }]
        );
    }

    #[tokio::test]
    async fn says_every_blank_that_is_wrong_before_reaching_the_database() {
        let (agent, id) = agent_with_a_template("SELECT @month, @shop").await;
        let run = async |template: &str, values: &[(&str, &str)]| {
            let values = values
                .iter()
                .map(|(name, text)| ((*name).to_string(), (*text).into()))
                .collect();
            let refused = agent
                .run_template(Parameters(Called {
                    connection_id: id.clone(),
                    template: template.into(),
                    values,
                }))
                .await;
            refused.err().expect("a refusal").message.to_string()
        };

        let wrong = run("Monthly sales", &[("month", "12"), ("year", "2026")]).await;
        assert!(wrong.contains("@shop: No value given"), "{wrong}");
        assert!(
            wrong.contains("@year: The template has no such blank"),
            "{wrong}"
        );
        assert!(!wrong.contains("@month"), "{wrong}");

        let missing = run("Weekly sales", &[]).await;
        assert!(
            missing.contains("no template is called Weekly sales"),
            "{missing}"
        );
    }

    #[tokio::test]
    async fn passes_on_the_app_s_own_refusal() {
        let agent = Agent::new(Arc::new(crate::app::tests::app().await));
        let Err(refusal) = agent
            .list_tables(Parameters(Of {
                connection_id: "nowhere".into(),
            }))
            .await
        else {
            panic!("a connection that does not exist was listed");
        };
        assert!(refusal.message.contains("nowhere"), "{}", refusal.message);
    }
}

#[cfg(test)]
mod live {
    use super::*;
    use crate::app::tests::app_reaching_postgres;

    /// A schema of its own, so that runs sharing the database do not see each
    /// other's tables.
    async fn agent_with_a_schema() -> Option<(Agent, String, String)> {
        let (app, id) = app_reaching_postgres().await?;
        let schema = format!("mcp_{}", uuid::Uuid::new_v4().simple());
        for statement in [
            format!("CREATE SCHEMA {schema}"),
            format!("CREATE TABLE {schema}.orders (id integer PRIMARY KEY, note text)"),
            format!("COMMENT ON TABLE {schema}.orders IS 'What was bought'"),
            format!("COMMENT ON COLUMN {schema}.orders.note IS 'As the buyer wrote it'"),
            format!("CREATE VIEW {schema}.notes AS SELECT note FROM {schema}.orders"),
            format!(
                "CREATE MATERIALIZED VIEW {schema}.totals AS SELECT count(*) FROM {schema}.orders"
            ),
        ] {
            app.execute_query(&id, &statement, "setup")
                .await
                .expect("a schema to look at");
        }
        Some((Agent::new(Arc::new(app)), id, schema))
    }

    async fn drop_schema(agent: &Agent, id: &str, schema: &str) {
        agent
            .app
            .execute_query(id, &format!("DROP SCHEMA {schema} CASCADE"), "teardown")
            .await
            .ok();
    }

    #[tokio::test]
    async fn lists_each_table_with_its_schema_and_kind() {
        let Some((agent, id, schema)) = agent_with_a_schema().await else {
            return;
        };

        let Json(tables) = agent
            .list_tables(Parameters(Of {
                connection_id: id.clone(),
            }))
            .await
            .unwrap();
        let mut ours: Vec<_> = tables
            .iter()
            .filter(|table| table.schema == schema)
            .map(|table| {
                (
                    table.name.as_str(),
                    table.kind.as_str(),
                    table.comment.as_deref(),
                )
            })
            .collect();
        ours.sort_unstable();
        assert_eq!(
            ours,
            [
                ("notes", "view", None),
                ("orders", "table", Some("What was bought")),
                ("totals", "materialized_view", None)
            ]
        );

        drop_schema(&agent, &id, &schema).await;
    }

    #[tokio::test]
    async fn describes_a_table_s_columns_and_how_to_join_it() {
        let Some((agent, id, schema)) = agent_with_a_schema().await else {
            return;
        };

        for statement in [
            format!("CREATE TABLE {schema}.lines (order_id integer NOT NULL, at integer, CONSTRAINT line_of FOREIGN KEY (order_id) REFERENCES {schema}.orders)"),
            format!("CREATE INDEX noted ON {schema}.orders (note) WHERE note <> ''"),
            format!("INSERT INTO {schema}.orders (id, note) VALUES (901, 'same'), (902, 'same')"),
        ] {
            agent
                .app
                .execute_query(&id, &statement, "setup")
                .await
                .unwrap();
        }
        // Fails on the repeated note and leaves its index behind, invalid.
        agent
            .app
            .execute_query(
                &id,
                &format!("CREATE UNIQUE INDEX CONCURRENTLY broken ON {schema}.orders (note)"),
                "setup",
            )
            .await
            .unwrap_err();
        let left = agent
            .app
            .table_indexes(&id, &schema, "orders")
            .await
            .unwrap();
        assert!(left
            .iter()
            .any(|index| index.name == "broken" && !index.valid));

        let Json(orders) = agent
            .describe_table(Parameters(Named {
                connection_id: id.clone(),
                schema: schema.clone(),
                table: "orders".into(),
            }))
            .await
            .unwrap();
        let described: Vec<_> = orders
            .columns
            .iter()
            .map(|column| {
                (
                    column.name.as_str(),
                    column.data_type.as_str(),
                    column.nullable,
                    column.comment.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            described,
            [
                ("id", "integer", false, None),
                ("note", "text", true, Some("As the buyer wrote it"))
            ]
        );
        assert_eq!(orders.primary_key, ["id"]);
        assert_eq!(
            orders.indexes.unwrap(),
            [
                Indexed {
                    name: "orders_pkey".into(),
                    method: "btree".into(),
                    keys: "id".into(),
                    unique: true,
                    condition: None,
                },
                Indexed {
                    name: "noted".into(),
                    method: "btree".into(),
                    keys: "note".into(),
                    unique: false,
                    condition: Some("note <> ''::text".into()),
                },
            ]
        );
        let line_of = Joined {
            name: "line_of".into(),
            from_schema: schema.clone(),
            from_table: "lines".into(),
            from_columns: vec!["order_id".into()],
            to_schema: schema.clone(),
            to_table: "orders".into(),
            to_columns: vec!["id".into()],
            optional: false,
            one_to_one: false,
            period: false,
        };
        assert!(orders.foreign_keys.is_empty());
        assert_eq!(orders.referenced_by, [line_of]);

        drop_schema(&agent, &id, &schema).await;
    }

    #[tokio::test]
    async fn describes_a_table_with_a_suggested_note_only_once_it_is_kept() {
        let Some((agent, id, schema)) = agent_with_a_schema().await else {
            return;
        };
        let mut window = agent.app.suggestions();
        let suggest = |table: &str, column: Option<&str>| {
            agent.suggest_note(Parameters(Suggested {
                connection_id: id.clone(),
                schema: schema.clone(),
                table: table.into(),
                column: column.map(Into::into),
                note: "Empty when bought by phone".into(),
                reason: "The reader said so".into(),
            }))
        };
        let notes = || async {
            let Json(orders) = agent
                .describe_table(Parameters(Named {
                    connection_id: id.clone(),
                    schema: schema.clone(),
                    table: "orders".into(),
                }))
                .await
                .unwrap();
            orders.notes
        };

        // A name that is not there would never be read again.
        suggest("order", None).await.unwrap_err();
        suggest("orders", Some("Note")).await.unwrap_err();
        assert!(window.try_recv().is_err());

        suggest("orders", Some("note")).await.unwrap();
        let waiting = window.try_recv().unwrap();
        assert_eq!(notes().await, []);

        agent
            .app
            .keep_note(&waiting.id, &waiting.note)
            .await
            .unwrap();
        assert_eq!(
            notes().await,
            [Noted {
                column: Some("note".into()),
                note: "Empty when bought by phone".into(),
            }]
        );

        drop_schema(&agent, &id, &schema).await;
    }

    #[tokio::test]
    async fn answers_a_statement_with_its_columns_and_rows() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };
        let agent = Agent::new(Arc::new(app));

        let Json(answer) = agent
            .run_query(Parameters(Statement {
                connection_id: id,
                sql: "SELECT 1::int4 AS one, 'a'::text AS letter".into(),
            }))
            .await
            .unwrap();
        let columns: Vec<_> = answer
            .columns
            .iter()
            .map(|column| (column.name.as_str(), column.type_name.as_str()))
            .collect();
        assert_eq!(columns, [("one", "INT4"), ("letter", "TEXT")]);
        assert_eq!(
            answer.rows,
            [[serde_json::json!(1), serde_json::json!("a")]]
        );
        assert!(!answer.truncated);
    }

    #[tokio::test]
    async fn answers_with_the_plan_postgresql_wrote() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };
        let agent = Agent::new(Arc::new(app));

        let Json(planned) = agent
            .explain_query(Parameters(Explain {
                connection_id: id,
                sql: "SELECT 1".into(),
                analyze: true,
            }))
            .await
            .unwrap();
        assert_eq!(planned.plan["Plan"]["Node Type"], "Result");
        assert!(
            planned.plan["Execution Time"].is_number(),
            "{}",
            planned.plan
        );
    }

    #[tokio::test]
    async fn tells_the_reader_s_statements_from_the_agent_s() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };
        app.execute_query(&id, "SELECT 'by the reader'", "reader")
            .await
            .unwrap();
        let agent = Agent::new(Arc::new(app));
        agent
            .run_query(Parameters(Statement {
                connection_id: id.clone(),
                sql: "SELECT 'by an agent'".into(),
            }))
            .await
            .unwrap();

        let Json(ran) = agent
            .query_history(Parameters(Of { connection_id: id }))
            .await
            .unwrap();
        let log: Vec<_> = ran
            .iter()
            .map(|entry| (entry.sql.as_str(), entry.source.as_str()))
            .collect();
        assert_eq!(
            log,
            [
                ("SELECT 'by an agent'", "agent"),
                ("SELECT 'by the reader'", "reader")
            ]
        );
    }
}
