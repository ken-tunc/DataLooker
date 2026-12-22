//! Carries an `INSERT`, `UPDATE` or `DELETE` out and takes it back, to say
//! which rows it would change and how.
//!
//! The statement really runs, so its triggers, foreign keys and constraints
//! answer as they would. It therefore takes the locks it would take, which is
//! why it is held to a deadline, and what no rollback reaches — a sequence's
//! numbers, whatever a trigger does outside the database — stays done.

use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

use futures_util::TryStreamExt;
use pg_query::protobuf::{OnConflictAction, RangeVar, ScanToken, Token};
use pg_query::NodeEnum;
use sqlx::postgres::types::Oid;
use sqlx::postgres::{PgColumn, PgRow};
use sqlx::{
    AssertSqlSafe, Connection, Executor, PgConnection, Row, SqlSafeStr, Statement, ValueRef,
};

use crate::drivers::postgres::query::described;
use crate::drivers::postgres::value::row_to_json;
use crate::drivers::postgres::{quote, transaction, LOCK_NOT_AVAILABLE};
use crate::drivers::{DriverError, TableWrites, TransactionState, Trial, TriedRow};

/// Rows shown in full. The rest are counted: past this a reader judges by the
/// numbers.
const ROWS: usize = 200;

/// Other sessions queue behind a statement that waits for a lock, so it waits
/// only this long.
const LOCK_WAIT_SECONDS: u32 = 2;

/// How long other sessions may find the rows locked. The server keeps to it,
/// so it holds even once this app has stopped listening.
const RUN_SECONDS: u32 = 10;

const SERIALIZATION_FAILURE: &str = "40001";
const QUERY_CANCELED: &str = "57014";

/// The first to give each row's old and new values in `RETURNING`.
const RETURNS_OLD_AND_NEW: i32 = 180_000;

/// The columns `returning` puts before the row's own: the table the row is in,
/// and whether there was a row before.
const LEADING: usize = 2;

const TARGET: &str = "
    SELECT c.oid, n.nspname::text AS schema, c.relname::text AS name,
           c.relkind IN ('r', 'p') AS is_table,
           current_setting('server_version_num')::int AS version,
           ARRAY(SELECT a.attname::text
                   FROM pg_index i
                   JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = ANY (i.indkey)
                  WHERE i.indrelid = c.oid AND i.indisprimary
                  ORDER BY array_position(i.indkey::int2[], a.attnum)) AS primary_key
      FROM pg_class c
      JOIN pg_namespace n ON n.oid = c.relnamespace
     WHERE c.oid = to_regclass($1)
";

/// What this transaction wrote, whatever wrote it. A partition is counted as
/// the table it is part of. The server keeps no such count of a
/// `TRUNCATE`, which the dialog says.
const WRITES: &str = "
    SELECT s.relid, r.oid AS root, n.nspname::text AS schema, r.relname::text AS name,
           s.n_tup_ins, s.n_tup_upd, s.n_tup_del
      FROM pg_stat_xact_user_tables s
      JOIN pg_class r ON r.oid = COALESCE(pg_partition_root(s.relid), s.relid)
      JOIN pg_namespace n ON n.oid = r.relnamespace
     WHERE s.n_tup_ins + s.n_tup_upd + s.n_tup_del > 0
";

pub async fn trial(conn: &mut PgConnection, sql: &str) -> Result<Trial, DriverError> {
    let change = Change::read(sql)?;
    // The rollback would end the reader's own transaction, and a savepoint
    // would try the statement against changes nobody else can see.
    if transaction::state(conn).await? != TransactionState::Idle {
        return Err(DriverError::InTransaction(
            "a transaction is open in the editor, so nothing was tried; commit or roll it back first"
                .into(),
        ));
    }

    // Repeatable read, so a row another session changes meanwhile fails the
    // trial rather than going missing from it.
    let begun = sqlx::raw_sql(AssertSqlSafe(format!(
        "BEGIN ISOLATION LEVEL REPEATABLE READ;
         SET LOCAL lock_timeout = '{LOCK_WAIT_SECONDS}s';
         SET LOCAL statement_timeout = '{RUN_SECONDS}s';
         SET LOCAL idle_in_transaction_session_timeout = '{RUN_SECONDS}s'"
    )))
    .execute(&mut *conn)
    .await;
    let tried = match begun {
        Ok(_) => change.carry_out(conn).await,
        Err(e) => Err(e.into()),
    };
    // A transaction that will not end leaves a connection in an unknown state,
    // so it is dropped, and the server rolls it back.
    if let Err(ending) = conn.execute("ROLLBACK").await {
        return Err(DriverError::Broken(format!(
            "the trial would not roll back, so its connection was closed: {ending}"
        )));
    }
    tried.map_err(explained)
}

/// Says what a limit of ours means, which the server's own words do not.
fn explained(error: DriverError) -> DriverError {
    let DriverError::Sql(sqlx::Error::Database(e)) = &error else {
        return error;
    };
    let said = match e.code().as_deref() {
        Some(LOCK_NOT_AVAILABLE) => format!(
            "another session holds a lock it needs, and it waited {LOCK_WAIT_SECONDS} seconds; nothing was changed"
        ),
        Some(QUERY_CANCELED) => {
            format!("it was still running after {RUN_SECONDS} seconds, so it was stopped; nothing was changed")
        }
        Some(SERIALIZATION_FAILURE) => {
            "another session changed the same rows meanwhile; nothing was changed, so try again".into()
        }
        _ => return error,
    };
    DriverError::Refused(said)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Insert,
    /// `ON CONFLICT DO UPDATE`.
    Upsert,
    Update,
    Delete,
}

/// Which of a row's two sides the rewritten statement returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sides {
    Before,
    After,
    Both,
}

/// One statement that changes rows, and where its clauses are.
#[derive(Debug)]
struct Change<'a> {
    kind: Kind,
    /// Without its `RETURNING`.
    sql: &'a str,
    table: RangeVar,
    /// Where the `WHERE` of an `UPDATE` starts.
    filter: Option<usize>,
    /// Whether an `UPDATE` has a `FROM`.
    joins: bool,
}

impl<'a> Change<'a> {
    fn read(sql: &'a str) -> Result<Self, DriverError> {
        let refused = || {
            DriverError::Refused("only one INSERT, UPDATE or DELETE can be tried at a time".into())
        };
        let parsed = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT)
            .map_err(|e| DriverError::Refused(format!("it cannot be read: {e}")))?;
        let [raw] = parsed.protobuf.stmts.as_slice() else {
            return Err(refused());
        };
        let node = raw.stmt.as_ref().and_then(|stmt| stmt.node.as_ref());
        let (kind, relation, joins) = match node {
            Some(NodeEnum::InsertStmt(insert)) => {
                let updates = insert.on_conflict_clause.as_ref().is_some_and(|clause| {
                    clause.action == OnConflictAction::OnconflictUpdate as i32
                });
                let kind = if updates { Kind::Upsert } else { Kind::Insert };
                (kind, &insert.relation, false)
            }
            Some(NodeEnum::UpdateStmt(update)) => (
                Kind::Update,
                &update.relation,
                !update.from_clause.is_empty(),
            ),
            Some(NodeEnum::DeleteStmt(delete)) => (Kind::Delete, &delete.relation, false),
            _ => return Err(refused()),
        };
        let table = relation.clone().ok_or_else(refused)?;

        let tokens = pg_query::scan(sql)
            .map_err(|e| DriverError::Refused(format!("it cannot be read: {e}")))?
            .tokens;
        let outer = outside_parentheses(&tokens);
        // Reserved words, so outside parentheses, and not a label, each can only
        // be the clause.
        let at = |word: Token| {
            outer
                .iter()
                .find(|token| token.token == word as i32)
                .map(|token| token.start as usize)
        };
        const SEMICOLON: i32 = ';' as i32;
        let end = at(Token::Returning)
            .or_else(|| {
                outer
                    .iter()
                    .find(|token| token.token == SEMICOLON)
                    .map(|token| token.start as usize)
            })
            .unwrap_or(sql.len());
        Ok(Self {
            kind,
            sql: &sql[..end],
            table,
            filter: at(Token::Where),
            joins,
        })
    }

    /// As SQL names it, for `to_regclass`.
    fn table_name(&self) -> String {
        [&self.table.schemaname, &self.table.relname]
            .into_iter()
            .filter(|part| !part.is_empty())
            .map(|part| quote(part))
            .collect::<Vec<_>>()
            .join(".")
    }

    /// The statement, returning each row's table, whether there was a row
    /// before, and then the row's sides, the old one first.
    ///
    /// The text is added to rather than written out again from its parse tree,
    /// so what runs is what the reader reads. A line break goes before each
    /// addition, since the text may end in a comment.
    ///
    /// `table` is the changed table with its schema: a bare name could be read
    /// as one of the statement's own `WITH` queries.
    fn returning(
        &self,
        server_returns_both: bool,
        table: &str,
    ) -> Result<(String, Sides), DriverError> {
        let row = quote(match &self.table.alias {
            Some(alias) => &alias.aliasname,
            None => &self.table.relname,
        });
        let sql = self.sql;
        Ok(match self.kind {
            Kind::Insert => (
                format!("{sql}\nRETURNING {row}.tableoid, false, {row}.*"),
                Sides::After,
            ),
            Kind::Delete => (
                format!("{sql}\nRETURNING {row}.tableoid, true, {row}.*"),
                Sides::Before,
            ),
            Kind::Update | Kind::Upsert if server_returns_both => (
                format!(
                    "{sql}\nRETURNING WITH (OLD AS datalooker_old, NEW AS datalooker_new) \
                     datalooker_new.tableoid, datalooker_old.tableoid IS NOT NULL, \
                     datalooker_old.*, datalooker_new.*"
                ),
                Sides::Both,
            ),
            Kind::Upsert => {
                return Err(DriverError::Refused(
                    "an INSERT that updates on conflict can be tried from PostgreSQL 18, \
                     which says what the rows held before"
                        .into(),
                ))
            }
            Kind::Update => (self.joined_to_itself(&row, table), Sides::Both),
        })
    }

    /// Before PostgreSQL 18 an `UPDATE` returns only the new row, so the old
    /// one is joined to it by its place on disk, which every row has, key or
    /// no key. The old row travels as one column, so no name the statement
    /// uses becomes ambiguous, and its alias is one no column is likely to
    /// have, since a column would be read before the row.
    fn joined_to_itself(&self, row: &str, table: &str) -> String {
        let (head, filter) = match self.filter {
            Some(at) => (
                &self.sql[..at],
                format!(" AND (\n{}\n)", &self.sql[at + "WHERE".len()..]),
            ),
            None => (self.sql, String::new()),
        };
        let from = if self.joins { "," } else { "FROM" };
        format!(
            "{head}\n{from} (SELECT datalooker_r.ctid AS datalooker_ctid, \
             datalooker_r.tableoid AS datalooker_table, datalooker_r AS datalooker_row \
             FROM {table} AS datalooker_r) AS datalooker_old \
             WHERE datalooker_ctid = {row}.ctid AND datalooker_table = {row}.tableoid{filter}\n\
             RETURNING {row}.tableoid, true, (datalooker_old.datalooker_row).*, {row}.*"
        )
    }

    async fn carry_out(&self, conn: &mut PgConnection) -> Result<Trial, DriverError> {
        let name = self.table_name();
        let target = sqlx::query(TARGET)
            .bind(&name)
            .fetch_optional(&mut *conn)
            .await?
            .ok_or_else(|| DriverError::Refused(format!("there is no table {name}")))?;
        if !target.try_get::<bool, _>("is_table")? {
            return Err(DriverError::Refused(format!(
                "{name} is not a table, and only a change to a table can be tried"
            )));
        }
        let version: i32 = target.try_get("version")?;
        let schema: String = target.try_get("schema")?;
        let table: String = target.try_get("name")?;
        let (sql, sides) = self.returning(
            version >= RETURNS_OLD_AND_NEW,
            &format!("{}.{}", quote(&schema), quote(&table)),
        )?;

        // A transaction before this one may not have reported its writes yet,
        // and they would be counted with this one's.
        let before = writes(conn).await?;
        let started = Instant::now();
        let mut rows = Rows::new(sides);
        {
            let mut stream = sqlx::query(AssertSqlSafe(sql.as_str()))
                .persistent(false)
                .fetch(&mut *conn);
            while let Some(row) = stream.try_next().await? {
                rows.take(&row)?;
            }
        }
        // The server's limit is per statement, and the locks are held across
        // both. Zero would mean no limit.
        let left = Duration::from_secs(RUN_SECONDS.into())
            .saturating_sub(started.elapsed())
            .as_millis()
            .max(1);
        conn.execute(AssertSqlSafe(format!(
            "SET LOCAL statement_timeout = {left}"
        )))
        .await?;
        // A deferred constraint is checked at COMMIT, which never comes.
        conn.execute("SET CONSTRAINTS ALL IMMEDIATE").await?;
        let elapsed = started.elapsed();
        let after = writes(conn).await?;

        let columns = match rows.columns.take() {
            Some(columns) => columns,
            None => {
                let statement = conn.prepare(AssertSqlSafe(sql).into_sql_str()).await?;
                let columns = described(sides.one(statement.columns()));
                // `prepare` keeps the statement, and the next trial of it would
                // fail had the table gained a column since.
                conn.clear_cached_statements().await?;
                columns
            }
        };
        let also = also(before, after, &rows.written);
        Ok(Trial {
            schema,
            table,
            columns,
            primary_key: target.try_get("primary_key")?,
            changed_columns: rows.changed.into_iter().collect(),
            inserted: rows.inserted,
            updated: rows.updated,
            unchanged: rows.unchanged,
            deleted: rows.deleted,
            rows: rows.shown,
            also,
            elapsed_ms: elapsed.as_millis().try_into().unwrap_or(u32::MAX),
        })
    }
}

/// Labels are left out too: after `AS` or a dot even a reserved word is a name.
fn outside_parentheses(tokens: &[ScanToken]) -> Vec<&ScanToken> {
    const OPEN: i32 = '(' as i32;
    const CLOSE: i32 = ')' as i32;
    const DOT: i32 = '.' as i32;
    let mut depth = 0usize;
    let mut before_label = false;
    tokens
        .iter()
        .filter(|token| {
            !matches!(
                Token::try_from(token.token),
                Ok(Token::SqlComment | Token::CComment)
            )
        })
        .filter(|token| {
            let is_label = before_label;
            before_label = token.token == DOT || token.token == Token::As as i32;
            match token.token {
                OPEN => depth += 1,
                CLOSE => depth = depth.saturating_sub(1),
                _ => return depth == 0 && !is_label,
            }
            false
        })
        .collect()
}

impl Sides {
    /// One side's columns: both have the same.
    fn one(self, columns: &[PgColumn]) -> &[PgColumn] {
        let own = &columns[LEADING..];
        match self {
            Sides::Both => &own[..own.len() / 2],
            Sides::Before | Sides::After => own,
        }
    }
}

/// What the statement returned, read as it arrives: only the first rows are
/// kept.
struct Rows {
    sides: Sides,
    columns: Option<Vec<crate::drivers::QueryColumn>>,
    shown: Vec<TriedRow>,
    changed: BTreeSet<u32>,
    inserted: u32,
    updated: u32,
    unchanged: u32,
    deleted: u32,
    /// By the table or partition each row is in.
    written: HashMap<Oid, Written>,
}

impl Rows {
    fn new(sides: Sides) -> Self {
        Self {
            sides,
            columns: None,
            shown: Vec::new(),
            changed: BTreeSet::new(),
            inserted: 0,
            updated: 0,
            unchanged: 0,
            deleted: 0,
            written: HashMap::new(),
        }
    }

    fn take(&mut self, row: &PgRow) -> Result<(), sqlx::Error> {
        let sides = self.sides;
        let columns = self
            .columns
            .get_or_insert_with(|| described(sides.one(row.columns())));
        let width = columns.len();
        let written = self.written.entry(row.try_get(0)?).or_default();
        let had_before: bool = row.try_get(1)?;

        let mut changed = Vec::new();
        match (sides, had_before) {
            (Sides::Before, _) => {
                self.deleted += 1;
                written.deleted += 1;
            }
            (Sides::After, _) | (Sides::Both, false) => {
                self.inserted += 1;
                written.inserted += 1;
            }
            (Sides::Both, true) => {
                self.updated += 1;
                written.updated += 1;
                for at in 0..width {
                    if !same(row, LEADING + at, LEADING + width + at)? {
                        changed.push(u32::try_from(at).unwrap_or(u32::MAX));
                    }
                }
                if changed.is_empty() {
                    self.unchanged += 1;
                }
                self.changed.extend(&changed);
            }
        }

        if self.shown.len() < ROWS {
            let mut cells = row_to_json(row).split_off(LEADING);
            let (before, after) = match sides {
                Sides::Before => (Some(cells), None),
                Sides::After => (None, Some(cells)),
                Sides::Both => {
                    let after = cells.split_off(width);
                    (had_before.then_some(cells), Some(after))
                }
            };
            self.shown.push(TriedRow {
                before,
                after,
                changed,
            });
        }
        Ok(())
    }
}

/// Compared as the server sent them: two values may differ and still be shown
/// alike.
fn same(row: &PgRow, one: usize, other: usize) -> Result<bool, sqlx::Error> {
    let (one, other) = (row.try_get_raw(one)?, row.try_get_raw(other)?);
    if one.is_null() || other.is_null() {
        return Ok(one.is_null() && other.is_null());
    }
    let bytes = |value: sqlx::postgres::PgValueRef<'_>| {
        value
            .as_bytes()
            .map(<[u8]>::to_vec)
            .map_err(sqlx::Error::Decode)
    };
    Ok(bytes(one)? == bytes(other)?)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Written {
    inserted: u32,
    updated: u32,
    deleted: u32,
}

impl Written {
    fn add(&mut self, other: Written) {
        self.inserted += other.inserted;
        self.updated += other.updated;
        self.deleted += other.deleted;
    }

    fn less(self, other: Written) -> Written {
        Written {
            inserted: self.inserted.saturating_sub(other.inserted),
            updated: self.updated.saturating_sub(other.updated),
            deleted: self.deleted.saturating_sub(other.deleted),
        }
    }
}

/// One table's or partition's, as the server counts them.
struct Counted {
    root: Oid,
    schema: String,
    name: String,
    written: Written,
}

async fn writes(conn: &mut PgConnection) -> Result<HashMap<Oid, Counted>, sqlx::Error> {
    let count = |row: &PgRow, column: &str| {
        row.try_get::<i64, _>(column)
            .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
    };
    sqlx::query(WRITES)
        .fetch_all(conn)
        .await?
        .iter()
        .map(|row| {
            Ok((
                row.try_get("relid")?,
                Counted {
                    root: row.try_get("root")?,
                    schema: row.try_get("schema")?,
                    name: row.try_get("name")?,
                    written: Written {
                        inserted: count(row, "n_tup_ins")?,
                        updated: count(row, "n_tup_upd")?,
                        deleted: count(row, "n_tup_del")?,
                    },
                },
            ))
        })
        .collect()
}

/// What was written beyond the rows the statement returned: by a trigger, a
/// foreign key's action, or a `WITH` of its own.
fn also(
    before: HashMap<Oid, Counted>,
    after: HashMap<Oid, Counted>,
    returned: &HashMap<Oid, Written>,
) -> Vec<TableWrites> {
    let mut tables: HashMap<Oid, (Counted, Written)> = HashMap::new();
    for (table, counted) in after {
        let earlier = before.get(&table).map(|c| c.written).unwrap_or_default();
        let now = counted.written.less(earlier);
        let own = returned.get(&table).copied().unwrap_or_default();
        let entry = tables.entry(counted.root).or_insert_with(|| {
            let whole = Counted {
                written: Written::default(),
                ..counted
            };
            (whole, Written::default())
        });
        entry.0.written.add(now);
        entry.1.add(own);
    }

    let mut also: Vec<TableWrites> = tables
        .into_values()
        .filter_map(|(mut all, own)| {
            // An UPDATE that moves a row to another partition is counted as a
            // DELETE and an INSERT.
            let moved = own.updated.saturating_sub(all.written.updated);
            all.written = all.written.less(Written {
                inserted: own.inserted + moved,
                updated: own.updated,
                deleted: own.deleted + moved,
            });
            (all.written != Written::default()).then_some(TableWrites {
                schema: all.schema,
                table: all.name,
                inserted: all.written.inserted,
                updated: all.written.updated,
                deleted: all.written.deleted,
            })
        })
        .collect();
    also.sort_by(|a, b| (&a.schema, &a.table).cmp(&(&b.schema, &b.table)));
    also
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(sql: &str) -> String {
        Change::read(sql)
            .unwrap()
            .returning(false, "\"s\".\"t\"")
            .unwrap()
            .0
    }

    #[test]
    fn only_one_statement_that_changes_rows_can_be_tried() {
        for sql in [
            "SELECT 1",
            "DROP TABLE t",
            "TRUNCATE t",
            "EXPLAIN ANALYZE DELETE FROM t",
            "DELETE FROM t; DELETE FROM t",
            "COMMIT; DELETE FROM t",
            "",
            "DELETE FORM t",
        ] {
            let read = Change::read(sql);
            assert!(matches!(read, Err(DriverError::Refused(_))), "{sql}");
        }
    }

    #[test]
    fn its_own_returning_gives_way() {
        let (sql, sides) = Change::read(
            "WITH gone AS (DELETE FROM a RETURNING id)
             INSERT INTO b AS x SELECT id FROM gone RETURNING id, (SELECT 1);",
        )
        .unwrap()
        .returning(true, "b")
        .unwrap();

        assert_eq!(sides, Sides::After);
        assert!(
            sql.ends_with("FROM gone \nRETURNING \"x\".tableoid, false, \"x\".*"),
            "{sql}"
        );
        assert!(sql.contains("RETURNING id)"), "{sql}");
    }

    #[test]
    fn a_comment_at_the_end_swallows_nothing() {
        let (sql, _) = Change::read("DELETE FROM t -- all of it")
            .unwrap()
            .returning(true, "t")
            .unwrap();
        assert!(pg_query::parse(&sql, pg_query::ParserOptions::DEFAULT).is_ok());
        assert!(sql.contains("\nRETURNING"), "{sql}");

        let sql = joined("UPDATE t SET a = 1 WHERE b = 2 OR c -- or c");
        assert!(sql.contains("AND (\n b = 2 OR c -- or c\n)"), "{sql}");
    }

    #[test]
    fn the_old_row_joins_whatever_the_update_already_reads_from() {
        // `FROM` outside parentheses is not always the clause.
        let alone = joined("UPDATE s.t SET a = b IS DISTINCT FROM c");
        assert!(alone.contains("c\nFROM (SELECT"), "{alone}");
        assert!(alone.contains(r#"FROM "s"."t" AS datalooker_r"#), "{alone}");

        let with_another = joined("UPDATE t SET a = u.a FROM u WHERE u.id = t.id");
        assert!(
            with_another.contains("FROM u \n, (SELECT"),
            "{with_another}"
        );
        for sql in [alone, with_another] {
            assert!(
                pg_query::parse(&sql, pg_query::ParserOptions::DEFAULT).is_ok(),
                "{sql}"
            );
        }
    }

    #[test]
    fn a_label_is_not_taken_for_a_clause() {
        let sql =
            joined("UPDATE t SET a = u.where FROM f() AS u (\"where\" int) WHERE u.where = 1");
        assert!(sql.contains("AND (\n u.where = 1\n)"), "{sql}");
        assert!(sql.contains("a = u.where FROM"), "{sql}");

        let sql = "INSERT INTO t SELECT 1 AS /* so */ returning FROM u";
        assert_eq!(Change::read(sql).unwrap().sql, sql);
    }

    #[test]
    fn an_upsert_needs_a_server_that_says_what_was_there() {
        let sql = "INSERT INTO t VALUES (1) ON CONFLICT (id) DO UPDATE SET n = 2";
        let change = Change::read(sql).unwrap();
        assert!(change.returning(true, "t").is_ok());
        assert!(matches!(
            change.returning(false, "t"),
            Err(DriverError::Refused(_))
        ));

        let nothing = "INSERT INTO t VALUES (1) ON CONFLICT DO NOTHING";
        assert!(Change::read(nothing).unwrap().returning(false, "t").is_ok());
    }
}

/// What only a PostgreSQL can say; see `testing` for which one, and when it is skipped.
#[cfg(test)]
mod live {
    use serde_json::{json, Value};
    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::drivers::postgres::testing::*;
    use crate::drivers::postgres::PostgresSession;
    use crate::error::AppError;

    async fn set_up(session: &PostgresSession, statements: &[&str]) {
        for sql in statements {
            run(session, sql)
                .await
                .unwrap_or_else(|e| panic!("{sql}: {e}"));
        }
    }

    async fn attempt(session: &PostgresSession, sql: &str) -> Result<Trial, AppError> {
        session.try_change(sql, &CancellationToken::new()).await
    }

    async fn rows(session: &PostgresSession, sql: &str) -> Vec<Vec<Value>> {
        run(session, sql).await.unwrap().rows
    }

    type Cells = Option<Vec<Value>>;

    fn sides(trial: &Trial) -> Vec<(Cells, Cells)> {
        trial
            .rows
            .iter()
            .map(|row| (row.before.clone(), row.after.clone()))
            .collect()
    }

    async fn returns_old_rows(session: &PostgresSession) -> bool {
        let version =
            &rows(session, "SELECT current_setting('server_version_num')::int").await[0][0];
        let returns = version.as_i64().unwrap() >= i64::from(RETURNS_OLD_AND_NEW);
        if !returns {
            eprintln!("skipping: PostgreSQL {version} does not return old rows");
        }
        returns
    }

    const ITEMS: &[&str] = &[
        "CREATE TEMPORARY TABLE items (id int PRIMARY KEY, name text, price numeric)",
        "INSERT INTO items VALUES (1, 'pen', 1.0), (2, 'cup', 5), (3, 'hat', NULL)",
    ];

    #[tokio::test(flavor = "multi_thread")]
    async fn an_update_shows_both_sides_and_keeps_nothing() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        set_up(&session, ITEMS).await;

        // The third already has the value; `1.00` is another value than `1.0`.
        let tried = attempt(
            &session,
            "UPDATE items SET price = CASE id WHEN 1 THEN 1.00 WHEN 2 THEN 6 END",
        )
        .await
        .unwrap();

        assert_eq!((tried.updated, tried.unchanged), (3, 1));
        assert_eq!((tried.inserted, tried.deleted), (0, 0));
        assert_eq!(tried.table, "items");
        assert_eq!(tried.primary_key, ["id"]);
        assert_eq!(tried.changed_columns, [2]);
        let names: Vec<&str> = tried.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["id", "name", "price"]);
        let cup = tried
            .rows
            .iter()
            .find(|row| row.after.as_ref().unwrap()[0] == json!(2))
            .unwrap();
        assert_eq!(cup.before.as_ref().unwrap()[1], json!("cup"));
        assert_ne!(
            cup.before.as_ref().unwrap()[2],
            cup.after.as_ref().unwrap()[2]
        );
        assert_eq!(cup.changed, [2]);
        assert!(tried.also.is_empty(), "{:?}", tried.also);

        assert_eq!(
            rows(&session, "SELECT price::text FROM items ORDER BY id").await,
            [[json!("1.0")], [json!("5")], [Value::Null]]
        );
        assert_eq!(session.transaction_state(), TransactionState::Idle);
        // The limits went with the transaction.
        assert_eq!(
            rows(&session, "SHOW statement_timeout").await,
            [[json!("0")]]
        );
    }

    fn real_table(name: &str) -> String {
        format!("pg_temp.{}", quote(name))
    }

    /// The statement an older server is sent runs on a newer one too, so both
    /// are held to the same answers here.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_older_server_gives_the_same_rows() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        if !returns_old_rows(&session).await {
            return;
        }
        set_up(&session, ITEMS).await;
        set_up(
            &session,
            &[
                "CREATE TEMPORARY TABLE keyless (id int, day date) PARTITION BY RANGE (day)",
                "CREATE TEMPORARY TABLE early PARTITION OF keyless
                 FOR VALUES FROM ('2026-01-01') TO ('2026-02-01')",
                "CREATE TEMPORARY TABLE late PARTITION OF keyless
                 FOR VALUES FROM ('2026-02-01') TO ('2026-03-01')",
                "INSERT INTO keyless VALUES (1, '2026-01-05'), (1, '2026-01-05'), (2, '2026-02-05')",
                "CREATE TEMPORARY TABLE odd (r int, \"where\" int)",
                "INSERT INTO odd VALUES (1, 2)",
            ],
        )
        .await;

        for sql in [
            "UPDATE items SET id = id + 10, name = upper(name) WHERE price > 1 OR id = 3",
            "UPDATE items AS i SET name = o.name FROM items o WHERE o.id = i.id + 1",
            "UPDATE keyless SET day = '2026-02-10' WHERE id = 1 -- moves partition",
            "WITH one AS (SELECT 1 AS n) UPDATE keyless SET id = n + 5 FROM one RETURNING id",
            "UPDATE odd SET r = odd.where WHERE r = 1",
            "WITH items AS (SELECT 1 AS n) UPDATE items SET price = 9 WHERE id = 1",
        ] {
            let change = Change::read(sql).unwrap();
            let mut answers = Vec::new();
            for server_returns_both in [true, false] {
                let (rewritten, sides) = change
                    .returning(server_returns_both, &real_table(&change.table.relname))
                    .unwrap();
                let mut read = session
                    .with_connection(&CancellationToken::new(), async |conn| {
                        conn.execute("BEGIN").await?;
                        let mut taken = Rows::new(sides);
                        for row in sqlx::query(AssertSqlSafe(rewritten.as_str()))
                            .fetch_all(&mut *conn)
                            .await?
                        {
                            taken.take(&row)?;
                        }
                        conn.execute("ROLLBACK").await?;
                        Ok(taken)
                    })
                    .await
                    .unwrap_or_else(|e| panic!("{rewritten}: {e}"));
                read.shown
                    .sort_by_key(|row| format!("{:?}{:?}", row.before, row.after));
                let shown: Vec<_> = read
                    .shown
                    .into_iter()
                    .map(|row| (row.before, row.after, row.changed))
                    .collect();
                assert!(!shown.is_empty(), "{sql}");
                answers.push((shown, read.updated, read.changed, read.written));
            }
            assert_eq!(answers[0], answers[1], "{sql}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_row_added_or_deleted_has_one_side() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        set_up(&session, ITEMS).await;

        let added = attempt(&session, "INSERT INTO items VALUES (4, 'mug') RETURNING 1")
            .await
            .unwrap();
        assert_eq!(
            sides(&added),
            [(None, Some(vec![json!(4), json!("mug"), Value::Null]))]
        );
        assert_eq!(added.inserted, 1);

        let gone = attempt(&session, "DELETE FROM items WHERE id = 3")
            .await
            .unwrap();
        assert_eq!(
            sides(&gone),
            [(Some(vec![json!(3), json!("hat"), Value::Null]), None)]
        );
        assert_eq!(gone.deleted, 1);

        let none = attempt(&session, "DELETE FROM items WHERE id = 99")
            .await
            .unwrap();
        assert!(none.rows.is_empty());
        assert_eq!(none.columns.len(), 3);
        set_up(&session, &["ALTER TABLE items ADD COLUMN size int"]).await;
        let wider = attempt(&session, "DELETE FROM items WHERE id = 99")
            .await
            .unwrap();
        assert_eq!(wider.columns.len(), 4);

        assert_eq!(rows(&session, "SELECT id FROM items").await.len(), 3);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_upsert_tells_the_rows_it_adds_from_those_it_updates() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        if !returns_old_rows(&session).await {
            return;
        }
        set_up(&session, ITEMS).await;

        let tried = attempt(
            &session,
            "INSERT INTO items VALUES (2, 'jug'), (5, 'jar')
             ON CONFLICT (id) DO UPDATE SET name = excluded.name",
        )
        .await
        .unwrap();

        assert_eq!((tried.inserted, tried.updated), (1, 1));
        assert_eq!(tried.rows[0].before.as_ref().unwrap()[1], json!("cup"));
        assert_eq!(tried.rows[0].changed, [1]);
        assert!(tried.rows[1].before.is_none());
        assert!(tried.also.is_empty(), "{:?}", tried.also);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_else_was_written_is_counted_by_table() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        set_up(&session, ITEMS).await;
        set_up(
            &session,
            &[
                "CREATE TEMPORARY TABLE lines (item int REFERENCES items ON DELETE CASCADE)",
                "INSERT INTO lines VALUES (1), (1), (2)",
                "CREATE TEMPORARY TABLE log (said text)",
                "CREATE FUNCTION pg_temp.note() RETURNS trigger LANGUAGE plpgsql AS
                 $$ BEGIN INSERT INTO pg_temp.log VALUES (TG_OP); RETURN NULL; END $$",
                "CREATE TRIGGER noted AFTER DELETE ON items
                 FOR EACH ROW EXECUTE FUNCTION pg_temp.note()",
            ],
        )
        .await;

        let tried = attempt(&session, "DELETE FROM items WHERE id = 1")
            .await
            .unwrap();

        let also: Vec<(&str, u32, u32, u32)> = tried
            .also
            .iter()
            .map(|t| (t.table.as_str(), t.inserted, t.updated, t.deleted))
            .collect();
        assert_eq!(also, [("lines", 0, 0, 2), ("log", 1, 0, 0)]);
        assert_eq!(rows(&session, "SELECT * FROM lines").await.len(), 3);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_row_moved_between_partitions_is_one_update() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        set_up(
            &session,
            &[
                "CREATE TEMPORARY TABLE parted (id int) PARTITION BY RANGE (id)",
                "CREATE TEMPORARY TABLE low PARTITION OF parted FOR VALUES FROM (0) TO (10)",
                "CREATE TEMPORARY TABLE high PARTITION OF parted FOR VALUES FROM (10) TO (20)",
                "INSERT INTO parted VALUES (1), (2), (3)",
            ],
        )
        .await;

        let tried = attempt(&session, "UPDATE parted SET id = id * 4")
            .await
            .unwrap();

        assert_eq!(tried.updated, 3);
        assert!(tried.also.is_empty(), "{:?}", tried.also);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_constraint_checked_at_commit_is_checked_too() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        set_up(&session, ITEMS).await;
        set_up(
            &session,
            &["CREATE TEMPORARY TABLE late_lines
               (item int REFERENCES items DEFERRABLE INITIALLY DEFERRED)"],
        )
        .await;

        let refused = attempt(&session, "INSERT INTO late_lines VALUES (99)").await;

        assert!(
            matches!(&refused, Err(AppError::Database(e)) if e.contains("foreign key")),
            "{refused:?}"
        );
        assert_eq!(session.transaction_state(), TransactionState::Idle);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_deadline_covers_what_was_deferred() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        set_up(
            &session,
            &[
                "CREATE TEMPORARY TABLE slow (n int)",
                "CREATE FUNCTION pg_temp.wait() RETURNS trigger LANGUAGE plpgsql AS
                 $$ BEGIN PERFORM pg_sleep(6); RETURN NEW; END $$",
                "CREATE TRIGGER now BEFORE INSERT ON slow
                 FOR EACH ROW EXECUTE FUNCTION pg_temp.wait()",
                "CREATE CONSTRAINT TRIGGER later AFTER INSERT ON slow
                 DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION pg_temp.wait()",
            ],
        )
        .await;

        let refused = attempt(&session, "INSERT INTO slow VALUES (1)").await;

        assert!(
            matches!(&refused, Err(AppError::Conflict(e)) if e.contains("still running")),
            "{refused:?}"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn only_the_first_rows_are_sent_and_all_are_counted() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        set_up(&session, &["CREATE TEMPORARY TABLE many (n int)"]).await;

        let tried = attempt(&session, "INSERT INTO many SELECT generate_series(1, 1000)")
            .await
            .unwrap();

        assert_eq!(tried.rows.len(), ROWS);
        assert_eq!(tried.inserted, 1000);
        assert!(tried.also.is_empty(), "{:?}", tried.also);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_readers_open_transaction_is_left_alone() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        set_up(&session, ITEMS).await;
        set_up(&session, &["BEGIN", "DELETE FROM items WHERE id = 1"]).await;

        let refused = attempt(&session, "DELETE FROM items").await;

        assert!(
            matches!(refused, Err(AppError::InTransaction(_))),
            "{refused:?}"
        );
        assert_eq!(session.transaction_state(), TransactionState::Open);
        assert_eq!(rows(&session, "SELECT id FROM items").await.len(), 2);
    }

    /// A table two sessions can see, dropped by whoever made it.
    #[tokio::test(flavor = "multi_thread")]
    async fn gives_up_on_a_lock_and_says_so() {
        let (Some(session), Some(other)) = (session_or_skip().await, session_or_skip().await)
        else {
            return;
        };
        let table = format!("trial_lock_{}", uuid::Uuid::new_v4().simple());
        set_up(
            &other,
            &[
                &format!("CREATE TABLE {table} (n int)"),
                &format!("INSERT INTO {table} VALUES (1)"),
                "BEGIN",
                &format!("UPDATE {table} SET n = 2"),
            ],
        )
        .await;

        let refused = attempt(&session, &format!("DELETE FROM {table}")).await;
        set_up(&other, &["ROLLBACK", &format!("DROP TABLE {table}")]).await;

        assert!(
            matches!(&refused, Err(AppError::Conflict(e)) if e.contains("holds a lock")),
            "{refused:?}"
        );
        assert_eq!(rows(&session, "SELECT 1").await, [[json!(1)]]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_view_is_refused() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        set_up(&session, ITEMS).await;
        set_up(
            &session,
            &["CREATE TEMPORARY VIEW pens AS SELECT * FROM items WHERE name = 'pen'"],
        )
        .await;

        let refused = attempt(&session, "DELETE FROM pens").await;

        assert!(matches!(refused, Err(AppError::Conflict(_))), "{refused:?}");
    }
}
