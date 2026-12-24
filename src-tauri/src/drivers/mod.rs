pub mod bigquery;
mod number;
pub mod postgres;
pub mod session;

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::error::AppError;
use ts_rs::TS;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct QueryColumn {
    pub name: String,
    pub type_name: String,
    /// Its values, or its array's elements, are points in time, which cross in
    /// UTC and may be shown in another zone. A type name cannot say so on its
    /// own: BigQuery's `TIMESTAMP` is one, PostgreSQL's is not.
    pub instant: bool,
}

#[derive(Clone, Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct QueryResult {
    pub columns: Vec<QueryColumn>,
    /// A cell is whatever JSON the driver made of the database value.
    #[ts(type = "Array<Array<unknown>>")]
    pub rows: Vec<Vec<serde_json::Value>>,
    pub truncated: bool,
    pub elapsed_ms: u32,
    /// What the server counted for a statement that returns no rows: those an
    /// `UPDATE` changed, say. `None` where it said nothing, or for a table
    /// preview, which is not a statement the reader wrote.
    #[ts(type = "number | null", optional)]
    pub rows_affected: Option<u64>,
}

/// A statement an agent may run, once looked at.
pub struct Reading {
    pub sql: String,
    /// `None` on PostgreSQL, which bills nothing by the byte.
    pub scan: Option<Scan>,
}

/// What BigQuery expects a statement to read.
#[derive(Clone, Copy, Debug)]
pub struct Scan {
    pub bytes: u64,
    /// False when it may turn out to be more: BigQuery cannot tell beforehand
    /// for a table it does not store itself.
    pub at_most: bool,
}

/// Where the reader's session stands between statements. BigQuery keeps no
/// session, so it is always `Idle` there.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../src/bindings/")]
pub enum TransactionState {
    #[default]
    Idle,
    Open,
    /// A statement failed inside the transaction, and the server refuses every
    /// other until it is rolled back.
    Failed,
}

/// A statement to ask about before it runs. A guard against slips, not a
/// permission: what the reader may do is still the role's to decide.
#[derive(Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct Risk {
    /// The statement as the reader wrote it.
    pub statement: String,
    pub hazard: Hazard,
    /// What it acts on, as written: `public.users`, or `users.email` for a
    /// column. Empty when the statement names it in a way not worth repeating.
    pub targets: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../src/bindings/")]
pub enum Hazard {
    DeleteWithoutWhere,
    UpdateWithoutWhere,
    Drop,
    Truncate,
    DropColumn,
    /// SQL this app cannot read before it runs: a prepared statement's
    /// `EXECUTE`, a `DO` block's code, BigQuery's `EXECUTE IMMEDIATE`.
    Dynamic,
    /// Any other write, asked about only on a connection marked production.
    Write,
}

/// What PostgreSQL's `EXPLAIN (FORMAT JSON)` said, left as it said it: a node
/// carries whichever of dozens of keys its type has, and all of them are shown.
#[derive(Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct QueryPlan {
    #[ts(type = "unknown")]
    pub plan: serde_json::Value,
    pub elapsed_ms: u32,
}

/// What a statement would change, found by carrying it out and rolling it back.
#[derive(Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct Trial {
    pub schema: String,
    pub table: String,
    pub columns: Vec<QueryColumn>,
    pub primary_key: Vec<String>,
    /// Places in `columns` that some updated row changed, shown or not.
    pub changed_columns: Vec<u32>,
    /// The first of them; the counts are of all.
    pub rows: Vec<TriedRow>,
    pub inserted: u32,
    /// Those `unchanged` included.
    pub updated: u32,
    /// Updated to the values they already had.
    pub unchanged: u32,
    pub deleted: u32,
    /// What was written beyond those rows: by a trigger, a foreign key's
    /// action, or a `WITH` of the statement's own.
    pub also: Vec<TableWrites>,
    pub elapsed_ms: u32,
}

/// No `before` for a row that would be added, and no `after` for one that
/// would be deleted.
#[derive(Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct TriedRow {
    #[ts(type = "Array<unknown> | null")]
    pub before: Option<Vec<serde_json::Value>>,
    #[ts(type = "Array<unknown> | null")]
    pub after: Option<Vec<serde_json::Value>>,
    /// Places in the columns where the two differ. Said here because two
    /// values may differ and still cross as the same JSON.
    pub changed: Vec<u32>,
}

#[derive(Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct TableWrites {
    pub schema: String,
    pub table: String,
    pub inserted: u32,
    pub updated: u32,
    pub deleted: u32,
}

#[derive(Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct SchemaTree {
    pub schemas: Vec<Schema>,
}

#[derive(Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct Schema {
    pub name: String,
    pub tables: Vec<Table>,
    pub routines: Vec<Routine>,
    /// PostgreSQL's; BigQuery has none.
    pub sequences: Vec<Sequence>,
    /// The types made with `CREATE TYPE` or `CREATE DOMAIN`, PostgreSQL's.
    pub types: Vec<UserType>,
}

/// No columns: a project can hold tens of thousands of tables, so a table's
/// columns are asked for when it is opened.
#[derive(Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct Table {
    pub name: String,
    pub kind: TableKind,
    /// PostgreSQL's `COMMENT ON`, or BigQuery's description.
    pub comment: Option<String>,
}

#[derive(Debug, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../src/bindings/")]
pub enum TableKind {
    Table,
    View,
    MaterializedView,
    ForeignTable,
}

/// A function or procedure. Its definition is asked for when it is opened.
#[derive(Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct Routine {
    pub name: String,
    pub kind: RoutineKind,
    /// What it takes, as `a integer, b text`. PostgreSQL tells overloads of one
    /// name apart by it, so it is also what names the one to open.
    pub arguments: String,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../src/bindings/")]
pub enum RoutineKind {
    Function,
    Procedure,
    Aggregate,
    Window,
    TableFunction,
}

#[derive(Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct Sequence {
    pub name: String,
    /// As text, since it may be past what a JavaScript number holds. `None`
    /// before the first `nextval`, or when the role may not read it.
    pub last_value: Option<String>,
    /// `table.column`, for a sequence a column's default or identity draws on.
    pub owned_by: Option<String>,
    pub comment: Option<String>,
}

#[derive(Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct UserType {
    pub name: String,
    pub kind: UserTypeKind,
    /// What a domain narrows, or what a range ranges over.
    pub base: Option<String>,
    /// An enum's labels, in their order, or a composite type's attributes.
    pub members: Vec<TypeMember>,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../src/bindings/")]
pub enum UserTypeKind {
    Enum,
    Domain,
    Composite,
    Range,
}

/// `data_type` is `None` for an enum's label.
#[derive(Debug, Serialize, TS, PartialEq, Eq)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct TypeMember {
    pub name: String,
    pub data_type: Option<String>,
}

#[derive(Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct Column {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    /// PostgreSQL's `COMMENT ON`, or BigQuery's description.
    pub comment: Option<String>,
}

/// The tables of one schema and the foreign keys that join them, with the
/// tables of other schemas those keys reach.
#[derive(Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct SchemaDiagram {
    pub tables: Vec<DiagramTable>,
    /// Both ends of each are in `tables`.
    pub foreign_keys: Vec<ForeignKey>,
}

#[derive(Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct DiagramTable {
    pub schema: String,
    pub name: String,
    pub columns: Vec<DiagramColumn>,
}

#[derive(Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct DiagramColumn {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub primary_key: bool,
}

/// `from` holds the reference and `to` is what it names. The two lists of
/// columns pair up in order.
#[derive(Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct ForeignKey {
    pub name: String,
    pub from_schema: String,
    pub from_table: String,
    pub from_columns: Vec<String>,
    pub to_schema: String,
    pub to_table: String,
    pub to_columns: Vec<String>,
    /// A row may name nothing, since a column of the key may be null or the key
    /// was never checked against the rows it found.
    pub optional: bool,
    /// No two rows name the same one, since the key's columns are unique.
    pub one_to_one: bool,
    /// The last column of each end is a range, declared with `PERIOD`: the rows
    /// named are those whose ranges cover the reference's between them, not
    /// one that equals it.
    pub temporal: bool,
}

/// What tells one table's rows apart, and the foreign keys at either end of it.
/// One that names its own table is in both.
#[derive(Debug, Default, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct TableKeys {
    /// In the key's own order, and empty for a table without one.
    pub primary_key: Vec<String>,
    /// Those the table holds.
    pub foreign_keys: Vec<ForeignKey>,
    /// Those that name the table. BigQuery does not say, and leaves it empty.
    pub referenced_by: Vec<ForeignKey>,
}

/// An index of a table, as the tree lists it under the table.
#[derive(Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct Index {
    pub name: String,
    /// `btree`, `gin`, …
    pub method: String,
    /// The key columns or expressions, as `a, lower(b)`.
    pub keys: String,
    /// What a partial index asks of the rows it holds, as `deleted_at IS NULL`.
    /// It is unique, if at all, among those alone.
    pub condition: Option<String>,
    /// False while it is being built, or when building it failed: it then
    /// serves no query, and `unique` promises nothing.
    pub valid: bool,
    pub unique: bool,
    pub primary: bool,
    /// On disk. Far below 2^53, so a JSON number holds it.
    #[ts(type = "number")]
    pub bytes: u64,
}

/// How a table preview is ordered. `column` is an identifier the caller took
/// from the table's own columns.
#[derive(Debug, Deserialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct Sort {
    pub column: String,
    pub descending: bool,
}

#[derive(Clone, Copy)]
pub struct Preview<'a> {
    /// Read each row's `xmin`, which only a table has.
    pub versioned: bool,
    pub schema: &'a str,
    pub table: &'a str,
    /// A WHERE expression the reader wrote, or empty for none.
    pub filter: &'a str,
    pub sort: Option<&'a Sort>,
    pub limit: usize,
    pub offset: usize,
    /// Read the table as it was at this point, which only BigQuery keeps.
    pub as_of: Option<time::OffsetDateTime>,
}

/// Values are the text the reader typed, or null for SQL NULL. `version` is
/// the `xmin` the row was read with, so a row changed since no longer matches.
#[derive(Debug, Deserialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct RowUpdate {
    pub key: HashMap<String, Option<String>>,
    pub set: HashMap<String, Option<String>>,
    pub version: String,
}

/// A row the reader added. A column left out of `values` takes whatever the
/// table gives it — a default, a sequence, or NULL.
#[derive(Debug, Deserialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct RowInsert {
    pub values: HashMap<String, Option<String>>,
}

/// A row the reader removed, named and versioned as an update is.
#[derive(Debug, Deserialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct RowDelete {
    pub key: HashMap<String, Option<String>>,
    pub version: String,
}

/// Versions sit beside the rows rather than in a column the reader would see.
#[derive(Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct TablePage {
    pub result: QueryResult,
    pub versions: Vec<String>,
}

/// `Refused` is the driver declining, before a statement or by rolling back
/// what it ran, so unlike a protocol failure it leaves the session healthy.
#[derive(Debug)]
pub enum DriverError {
    Sql(sqlx::Error),
    Refused(String),
    /// Declined, before any statement, because the reader's transaction is
    /// open on the session; it is theirs to end.
    InTransaction(String),
    /// A connection in an unknown state, such as a transaction that would not
    /// end, which the next caller must not inherit.
    Broken(String),
}

impl From<sqlx::Error> for DriverError {
    fn from(e: sqlx::Error) -> Self {
        DriverError::Sql(e)
    }
}

impl From<DriverError> for AppError {
    fn from(e: DriverError) -> Self {
        match e {
            DriverError::Sql(e) => e.into(),
            DriverError::Refused(message) => AppError::Conflict(message),
            DriverError::InTransaction(message) => AppError::InTransaction(message),
            DriverError::Broken(message) => AppError::Database(message),
        }
    }
}

/// A table with no primary key cannot name a row, so it cannot be edited.
#[derive(Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct TableShape {
    pub types: HashMap<String, String>,
    pub primary_key: Vec<String>,
}

/// The `CREATE` statement, and the indexes and triggers it does not include.
#[derive(Debug, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct TableDefinition {
    pub definition: String,
    pub indexes: Vec<NamedDefinition>,
    pub triggers: Vec<NamedDefinition>,
}

#[derive(Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct NamedDefinition {
    pub name: String,
    pub definition: String,
}
