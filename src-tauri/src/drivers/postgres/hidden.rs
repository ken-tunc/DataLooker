//! Keeps the columns a reader hid from agents out of an agent's statement.
//!
//! The statement is not searched for the column: an alias, `SELECT *`, a whole
//! row, a `WHERE` that guesses would each need its own rule. Instead every
//! table that has one is replaced, where the statement names it, by a query of
//! its other columns, so the value is nowhere in what the server runs and any
//! mention of the column is an error of the server's own.
//!
//! What reaches a table without naming it is followed or refused: a view is
//! replaced by its own statement, treated the same way; a function is refused
//! unless it is known to read no table. Whatever cannot be read here is
//! refused, never let through. Only a cast is taken at its word: one that runs
//! a function reading tables is a thing somebody would have to have made.

use std::collections::{BTreeSet, HashMap};

use serde_json::Value;
use sqlx::{AssertSqlSafe, Executor, PgConnection, SqlSafeStr, Statement};

use crate::db::limits::HiddenColumn;
use crate::drivers::postgres::quote;
use crate::drivers::DriverError;

/// Relations of the server's own that hold values out of other tables, or the
/// text of statements, which may have values written in them.
const TELLING: [&str; 9] = [
    "pg_statistic",
    "pg_statistic_ext_data",
    "pg_stats",
    "pg_stats_ext",
    "pg_stats_ext_exprs",
    "pg_stat_activity",
    "pg_cursors",
    "pg_prepared_statements",
    "pg_largeobject",
];

/// Functions of the server's own that read a table they are given the name of,
/// or a statement's text, and yet are not marked volatile.
const TELLING_FUNCTIONS: [&str; 10] = [
    "table_to_xml",
    "table_to_xml_and_xmlschema",
    "schema_to_xml",
    "schema_to_xml_and_xmlschema",
    "database_to_xml",
    "database_to_xml_and_xmlschema",
    "pg_stat_get_activity",
    "pg_stat_get_backend_activity",
    "pg_cursor",
    "pg_prepared_statement",
];

/// Volatile functions of the server's own that read no table. The rest are
/// refused: among them are the ones that run a string as SQL or read files.
const HARMLESS_FUNCTIONS: [&str; 12] = [
    "random",
    "random_normal",
    "gen_random_uuid",
    "uuidv4",
    "uuidv7",
    "clock_timestamp",
    "timeofday",
    "pg_relation_size",
    "pg_table_size",
    "pg_indexes_size",
    "pg_total_relation_size",
    "pg_database_size",
];

/// How deep a view may be made of views before this gives up.
const DEEPEST: usize = 32;

/// What to run in place of an agent's statement.
#[derive(Debug)]
pub struct Rewritten {
    pub sql: String,
    /// The hidden columns of the tables it reads, for an error to name: the
    /// server only says that there is no such column.
    pub hidden: Vec<String>,
}

/// Has to be run in the transaction that then runs the result, so that a name
/// means the same to both.
pub async fn rewrite(
    conn: &mut PgConnection,
    sql: &str,
    hidden: &[HiddenColumn],
) -> Result<Rewritten, DriverError> {
    if hidden.is_empty() {
        return Ok(Rewritten {
            sql: sql.to_string(),
            hidden: Vec::new(),
        });
    }
    let mut rewriter = Rewriter {
        tables: covered(conn, hidden).await?,
        views: HashMap::new(),
        read: BTreeSet::new(),
    };
    let sql = Box::pin(rewriter.statement(conn, sql, 0)).await?;
    Ok(Rewritten {
        sql,
        hidden: rewriter.read.into_iter().collect(),
    })
}

/// How many columns of each name `sql` returns, as it is written and with the
/// hidden ones kept out. Fewer the second way is a hidden column among them.
pub async fn returned(
    conn: &mut PgConnection,
    sql: &str,
    hidden: &[HiddenColumn],
) -> Result<(Vec<String>, Vec<String>), DriverError> {
    no_other_view(conn, sql).await?;
    let kept = rewrite(conn, sql, hidden).await?;
    if !kept.hidden.is_empty() {
        // The names are the same with and without the hidden column where it is
        // inside a row, or where its place was given another name.
        let named = Named::of(&kept.sql)?;
        if named.takes_a_row() || named.renames {
            return refuse("the statement uses a whole row, or names a table's columns anew");
        }
    }
    let all = columns(conn, sql).await?;
    let visible = columns(conn, &kept.sql)
        .await
        .map_err(|e| explained(e, &kept.hidden))?;
    Ok((all, visible))
}

/// Refuses a name without a schema that some other view has too: the reader's
/// session may look it up along another path than this one, and find that. A
/// table's name is seen to in `Rewriter::statement`.
async fn no_other_view(conn: &mut PgConnection, sql: &str) -> Result<(), DriverError> {
    let bare: Vec<String> = Named::of(sql)?
        .relations
        .into_iter()
        .filter(|name| name.schema.is_empty())
        .map(|name| name.name)
        .collect();
    let other: Option<String> = sqlx::query_scalar(
        "SELECT n.nspname || '.' || c.relname
           FROM pg_catalog.pg_class c
           JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
          WHERE c.relname = ANY ($1::text[]) AND c.relkind IN ('v', 'm')
            AND c.oid IS DISTINCT FROM
                pg_catalog.to_regclass(pg_catalog.quote_ident(c.relname))::pg_catalog.oid
          LIMIT 1",
    )
    .bind(&bare)
    .fetch_optional(conn)
    .await?;
    match other {
        Some(view) => refuse(format!(
            "the view {view} has a name the statement gives no schema for: write which is meant"
        )),
        None => Ok(()),
    }
}

async fn columns(conn: &mut PgConnection, sql: &str) -> Result<Vec<String>, sqlx::Error> {
    use sqlx::Column;
    Ok(conn
        .prepare(AssertSqlSafe(sql).into_sql_str())
        .await?
        .columns()
        .iter()
        .map(|column| column.name().to_string())
        .collect())
}

/// The server's error, with the reason a column it does not know may be there
/// in the table's description.
pub fn explained(error: sqlx::Error, hidden: &[String]) -> DriverError {
    match error {
        sqlx::Error::Database(e) if !hidden.is_empty() => DriverError::Refused(format!(
            "{e}. The reader hides these columns from agents, so they cannot be used in any way: {}",
            hidden.join(", ")
        )),
        e => DriverError::Sql(e),
    }
}

fn refuse<T>(why: impl Into<String>) -> Result<T, DriverError> {
    Err(DriverError::Refused(format!(
        "{}; the reader hides some columns of this connection from agents, so what could reach \
         them unseen is refused",
        why.into()
    )))
}

/// A table with hidden columns.
struct Covered {
    name: String,
    hidden: Vec<String>,
    visible: Vec<String>,
}

/// Every table that holds a hidden column's values: the one named, those it is
/// partitioned or inherited into and from, and in each the columns generated
/// from it.
async fn covered(
    conn: &mut PgConnection,
    hidden: &[HiddenColumn],
) -> Result<HashMap<i64, Covered>, DriverError> {
    let part =
        |of: fn(&HiddenColumn) -> &String| hidden.iter().map(of).cloned().collect::<Vec<_>>();
    let (schemas, tables, names) = (part(|h| &h.schema), part(|h| &h.table), part(|h| &h.column));

    let missing: Vec<String> = sqlx::query_scalar(
        "SELECT pg_catalog.concat_ws('.', h.s, h.t, h.c)
           FROM unnest($1::text[], $2::text[], $3::text[]) AS h(s, t, c)
          WHERE NOT EXISTS (
                SELECT FROM pg_catalog.pg_namespace n
                  JOIN pg_catalog.pg_class c ON c.relnamespace = n.oid
                  JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid
                 WHERE n.nspname = h.s AND c.relname = h.t AND a.attname = h.c
                   AND a.attnum > 0 AND NOT a.attisdropped)",
    )
    .bind(&schemas)
    .bind(&tables)
    .bind(&names)
    .fetch_all(&mut *conn)
    .await?;
    if !missing.is_empty() {
        return Err(DriverError::Refused(gone(&missing)));
    }

    let rows: Vec<(i64, String, Vec<String>, Vec<String>)> = sqlx::query_as(
        "WITH RECURSIVE covered(relid, attnum) AS (
             SELECT a.attrelid, a.attnum
               FROM unnest($1::text[], $2::text[], $3::text[]) AS h(s, t, c)
               JOIN pg_catalog.pg_namespace n ON n.nspname = h.s
               JOIN pg_catalog.pg_class c ON c.relnamespace = n.oid AND c.relname = h.t
               JOIN pg_catalog.pg_attribute a
                 ON a.attrelid = c.oid AND a.attname = h.c AND a.attnum > 0 AND NOT a.attisdropped
             UNION
             SELECT next.relid, next.attnum
               FROM covered
               JOIN pg_catalog.pg_attribute a
                 ON a.attrelid = covered.relid AND a.attnum = covered.attnum
              CROSS JOIN LATERAL (
                    SELECT kin.attrelid AS relid, kin.attnum
                      FROM pg_catalog.pg_inherits i
                      JOIN pg_catalog.pg_attribute kin
                        ON kin.attrelid = CASE WHEN i.inhparent = a.attrelid
                                               THEN i.inhrelid ELSE i.inhparent END
                       AND kin.attname = a.attname AND NOT kin.attisdropped
                     WHERE a.attrelid IN (i.inhparent, i.inhrelid)
                     UNION ALL
                    SELECT made.attrelid, made.attnum
                      FROM pg_catalog.pg_depend d
                      LEFT JOIN pg_catalog.pg_attrdef f
                        ON d.classid = 'pg_catalog.pg_attrdef'::pg_catalog.regclass
                       AND f.oid = d.objid
                      JOIN pg_catalog.pg_attribute made
                        ON made.attrelid = a.attrelid
                       AND made.attnum = COALESCE(f.adnum, d.objsubid)
                       AND made.attgenerated <> ''
                     WHERE d.refclassid = 'pg_catalog.pg_class'::pg_catalog.regclass
                       AND d.refobjid = a.attrelid AND d.refobjsubid = a.attnum
                       AND (f.adrelid = a.attrelid
                            OR d.classid = 'pg_catalog.pg_class'::pg_catalog.regclass
                               AND d.objid = a.attrelid)
                    ) AS next
         )
         SELECT c.oid::int8, n.nspname || '.' || c.relname,
                array_agg(a.attname::text ORDER BY a.attnum) FILTER (WHERE h.relid IS NOT NULL),
                COALESCE(array_agg(a.attname::text ORDER BY a.attnum)
                             FILTER (WHERE h.relid IS NULL), '{}')
           FROM pg_catalog.pg_class c
           JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
           JOIN pg_catalog.pg_attribute a
             ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
           LEFT JOIN covered h ON h.relid = c.oid AND h.attnum = a.attnum
          WHERE c.oid IN (SELECT relid FROM covered)
          GROUP BY c.oid, n.nspname, c.relname",
    )
    .bind(&schemas)
    .bind(&tables)
    .bind(&names)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(oid, name, hidden, visible)| {
            (
                oid,
                Covered {
                    name,
                    hidden,
                    visible,
                },
            )
        })
        .collect())
}

/// Renamed is not told apart from dropped, and a renamed column would be read
/// under its new name.
pub fn gone(columns: &[String]) -> String {
    format!(
        "the reader hides {} from agents, and this connection no longer has it. It may only have \
         been renamed, so agents may read nothing here until the reader takes it off the list \
         under Agents",
        columns.join(", ")
    )
}

/// What a name in a statement turned out to be.
#[derive(sqlx::FromRow)]
struct Relation {
    /// The place of the name in what was asked.
    at: i64,
    oid: i64,
    schema: String,
    name: String,
    kind: String,
}

struct Rewriter {
    tables: HashMap<i64, Covered>,
    /// Each view met, with the statement to put in its place, or `None` when
    /// it reads nothing hidden and stays as it is.
    views: HashMap<i64, Option<String>>,
    read: BTreeSet<String>,
}

impl Rewriter {
    async fn statement(
        &mut self,
        conn: &mut PgConnection,
        sql: &str,
        depth: usize,
    ) -> Result<String, DriverError> {
        let named = Named::of(sql)?;
        functions(conn, &named).await?;

        let names: Vec<String> = named.relations.iter().map(Name::quoted).collect();
        let relations: Vec<Relation> = sqlx::query_as(
            "SELECT asked.at, c.oid::int8, n.nspname::text AS schema, c.relname::text AS name,
                    c.relkind::text AS kind
               FROM unnest($1::text[]) WITH ORDINALITY AS asked(name, at)
               JOIN pg_catalog.pg_class c ON c.oid = pg_catalog.to_regclass(asked.name)
               JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace",
        )
        .bind(&names)
        .fetch_all(&mut *conn)
        .await?;
        let mut relations: HashMap<usize, Relation> = relations
            .into_iter()
            .map(|relation| (relation.at as usize - 1, relation))
            .collect();

        let mut splices = Vec::new();
        for (at, name) in named.relations.iter().enumerate() {
            let relation = relations.remove(&at);
            let bare = name.schema.is_empty();
            // The reader's session may look names up along another path, and
            // what they share is checked here.
            if bare
                && !relation
                    .as_ref()
                    .is_some_and(|r| self.tables.contains_key(&r.oid))
                && self
                    .tables
                    .values()
                    .any(|table| table.name.ends_with(&format!(".{}", name.name)))
            {
                return refuse(format!(
                    "\"{}\" is also the name of a table with hidden columns: write its schema, or \
                     another name if it is a WITH's",
                    name.name
                ));
            }
            let Some(relation) = relation else { continue };
            let Some(instead) = self.instead(conn, &relation, depth).await? else {
                continue;
            };
            if bare && named.ctes.contains(&name.name) {
                return refuse(format!(
                    "the WITH named \"{0}\" has the name of {1}.{0}: give it another",
                    name.name, relation.schema
                ));
            }
            if !name.inherits {
                return refuse(format!("ONLY {}.{}", relation.schema, relation.name));
            }
            let alias = if name.aliased {
                String::new()
            } else {
                format!(" AS {}", quote(&name.name))
            };
            splices.push((name.span.clone(), format!("({instead}){alias}")));
        }
        if splices.is_empty() {
            return Ok(sql.to_string());
        }

        let mut rewritten = sql.to_string();
        splices.sort_by_key(|(span, _)| std::cmp::Reverse(span.start));
        for (span, instead) in splices {
            rewritten.replace_range(span, &instead);
        }
        if pg_query::parse(&rewritten, pg_query::ParserOptions::DEFAULT).is_err() {
            return refuse(
                "a table with hidden columns is read some other way than by its name in a FROM",
            );
        }
        Ok(rewritten)
    }

    /// The query to read in place of `relation`, or `None` to leave it.
    async fn instead(
        &mut self,
        conn: &mut PgConnection,
        relation: &Relation,
        depth: usize,
    ) -> Result<Option<String>, DriverError> {
        let full = format!("{}.{}", relation.schema, relation.name);
        if relation.schema.starts_with("pg_toast") {
            return refuse(format!("{full} holds pieces of other tables' values"));
        }
        if relation.schema == "pg_catalog" || relation.schema == "information_schema" {
            if TELLING.contains(&relation.name.as_str()) {
                return refuse(format!("{full} holds values out of other tables"));
            }
            return Ok(None);
        }
        let inner = match relation.kind.as_str() {
            "v" | "m" => self.view(conn, relation, depth).await?,
            _ => None,
        };
        let Some(table) = self.tables.get(&relation.oid) else {
            return Ok(inner);
        };
        self.read.extend(
            table
                .hidden
                .iter()
                .map(|column| format!("{}.{column}", table.name)),
        );
        let visible: Vec<String> = table.visible.iter().map(|name| quote(name)).collect();
        let from = match inner {
            Some(inner) => format!("({inner}) AS {}", quote(&relation.name)),
            None => format!("{}.{}", quote(&relation.schema), quote(&relation.name)),
        };
        Ok(Some(format!("SELECT {} FROM {from}", visible.join(", "))))
    }

    /// A view's own statement, when it reads a table with hidden columns. A
    /// materialized view holds what its statement once read, so it is left as
    /// it is where the statement does without the hidden columns, and refused
    /// where it does not.
    async fn view(
        &mut self,
        conn: &mut PgConnection,
        relation: &Relation,
        depth: usize,
    ) -> Result<Option<String>, DriverError> {
        if let Some(known) = self.views.get(&relation.oid) {
            return Ok(known.clone());
        }
        let full = format!("{}.{}", relation.schema, relation.name);
        if depth >= DEEPEST {
            return refuse(format!("{full} is a view of too many views"));
        }
        let written = definition(conn, relation.oid).await?;
        let written = written.trim().trim_end_matches(';').to_string();
        let rewritten = Box::pin(self.statement(conn, &written, depth + 1))
            .await
            .map_err(|e| match e {
                DriverError::Refused(why) => {
                    DriverError::Refused(format!("the view {full} cannot be read: {why}"))
                }
                e => e,
            })?;
        let instead = if rewritten == written {
            None
        } else if relation.kind == "m" {
            // Planned without the hidden columns, a row is only a shorter one;
            // the one kept is whole.
            if Named::of(&rewritten)?.takes_a_row() {
                return refuse(format!("{full} was made from whole rows"));
            }
            // Planned, not run: the server says whether every column is there.
            let planned = conn
                .execute(AssertSqlSafe(format!("EXPLAIN {rewritten}")))
                .await;
            match planned {
                Ok(_) => None,
                Err(sqlx::Error::Database(_)) => {
                    return refuse(format!("{full} was made from hidden columns"))
                }
                Err(e) => return Err(e.into()),
            }
        } else {
            Some(rewritten)
        };
        self.views.insert(relation.oid, instead.clone());
        Ok(instead)
    }
}

/// A view's statement with every name written in full, whatever the path the
/// statement around it is looked up along.
async fn definition(conn: &mut PgConnection, oid: i64) -> Result<String, sqlx::Error> {
    let path: String = sqlx::query_scalar("SELECT pg_catalog.current_setting('search_path')")
        .fetch_one(&mut *conn)
        .await?;
    set_path(conn, "pg_catalog").await?;
    let written = sqlx::query_scalar("SELECT pg_catalog.pg_get_viewdef($1::int8::oid)")
        .bind(oid)
        .fetch_one(&mut *conn)
        .await?;
    set_path(conn, &path).await?;
    Ok(written)
}

async fn set_path(conn: &mut PgConnection, path: &str) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_catalog.set_config('search_path', $1, true)")
        .bind(path)
        .execute(conn)
        .await?;
    Ok(())
}

/// Refuses a function or an operator that may read a table. One of the
/// server's own is judged by what it is; any other has to be compiled code
/// that promises to depend on its arguments alone, which an extension's
/// functions over values are and one written in SQL is not trusted to be. A
/// name stands for each function it could mean.
async fn functions(conn: &mut PgConnection, named: &Named) -> Result<(), DriverError> {
    let (schemas, names): (Vec<&str>, Vec<&str>) = named
        .functions
        .iter()
        .map(|(schema, name)| (schema.as_str(), name.as_str()))
        .unzip();
    let (operator_schemas, operators): (Vec<&str>, Vec<&str>) = named
        .operators
        .iter()
        .map(|(schema, name)| (schema.as_str(), name.as_str()))
        .unzip();
    let fields: Vec<&str> = named.fields.iter().map(String::as_str).collect();
    let refused: Option<String> = sqlx::query_scalar(
        "WITH called AS (
             SELECT p.oid
               FROM unnest($1::text[], $2::text[]) AS f(schema, name)
               JOIN pg_catalog.pg_proc p ON p.proname = f.name
               JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace
              WHERE n.nspname = f.schema
                 OR f.schema = '' AND pg_catalog.pg_function_is_visible(p.oid)
              UNION ALL
             SELECT o.oprcode
               FROM unnest($3::text[], $4::text[]) AS f(schema, name)
               JOIN pg_catalog.pg_operator o ON o.oprname = f.name
               JOIN pg_catalog.pg_namespace n ON n.oid = o.oprnamespace
              WHERE n.nspname = f.schema
                 OR f.schema = '' AND pg_catalog.pg_operator_is_visible(o.oid)
              UNION ALL
             -- `row.name` calls name(row) where the row has no such column.
             -- It may take any row, or more arguments that have defaults.
             SELECT p.oid
               FROM pg_catalog.pg_proc p
               JOIN pg_catalog.pg_type t ON t.oid = p.proargtypes[0]
              WHERE p.proname = ANY ($5::text[])
                AND (p.pronargs - p.pronargdefaults <= 1 OR p.provariadic <> 0)
                AND t.typtype IN ('c', 'p')
                AND pg_catalog.pg_function_is_visible(p.oid)
         )
         SELECT n.nspname || '.' || p.proname
           FROM called
           JOIN pg_catalog.pg_proc p ON p.oid = called.oid
           JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace
           JOIN pg_catalog.pg_language l ON l.oid = p.prolang
          WHERE NOT CASE
                WHEN n.nspname IN ('pg_catalog', 'information_schema')
                THEN p.proname <> ALL ($6::text[])
                     AND (p.provolatile <> 'v' OR p.proname = ANY ($7::text[]))
                -- An aggregate is called immutable whatever it is made of.
                ELSE p.provolatile = 'i' AND l.lanname IN ('internal', 'c')
                     AND NOT EXISTS (
                         SELECT FROM pg_catalog.pg_aggregate a
                          CROSS JOIN LATERAL pg_catalog.unnest(ARRAY[
                                a.aggtransfn, a.aggfinalfn, a.aggcombinefn, a.aggserialfn,
                                a.aggdeserialfn, a.aggmtransfn, a.aggminvtransfn, a.aggmfinalfn
                                ]::pg_catalog.oid[]) AS part(oid)
                           JOIN pg_catalog.pg_proc step ON step.oid = part.oid
                           JOIN pg_catalog.pg_language sl ON sl.oid = step.prolang
                          WHERE a.aggfnoid = p.oid
                            AND (step.provolatile = 'v' OR sl.lanname NOT IN ('internal', 'c')
                                 OR step.proname = ANY ($6::text[])))
                END
          LIMIT 1",
    )
    .bind(&schemas)
    .bind(&names)
    .bind(&operator_schemas)
    .bind(&operators)
    .bind(&fields)
    .bind(&TELLING_FUNCTIONS[..])
    .bind(&HARMLESS_FUNCTIONS[..])
    .fetch_optional(&mut *conn)
    .await?;
    match refused {
        Some(function) => refuse(format!("the function {function} may read tables")),
        None => Ok(()),
    }
}

/// A relation where a statement names it.
#[derive(Debug)]
struct Name {
    catalog: String,
    schema: String,
    name: String,
    aliased: bool,
    /// False for `ONLY`.
    inherits: bool,
    span: std::ops::Range<usize>,
}

impl Name {
    fn quoted(&self) -> String {
        [&self.catalog, &self.schema, &self.name]
            .into_iter()
            .filter(|part| !part.is_empty())
            .map(|part| quote(part))
            .collect::<Vec<_>>()
            .join(".")
    }
}

/// Everything a statement names that could reach a table.
#[derive(Debug, Default)]
struct Named {
    relations: Vec<Name>,
    ctes: BTreeSet<String>,
    /// Schema, empty when not written, and name.
    functions: BTreeSet<(String, String)>,
    operators: BTreeSet<(String, String)>,
    /// What follows a period, which may be a function in disguise.
    fields: BTreeSet<String>,
    /// What a row of a table or a subquery can be called by.
    rows: BTreeSet<String>,
    /// Columns named without a table, any of which may be a row instead.
    bare: BTreeSet<String>,
    /// How many `*` there are, and how many of them only list columns.
    stars: usize,
    listing: usize,
    /// Whether a subquery's columns are given other names by their place.
    renames: bool,
}

impl Named {
    /// Whether a row may be used as one value, as in `to_jsonb(users)`.
    fn takes_a_row(&self) -> bool {
        self.stars > self.listing || !self.bare.is_disjoint(&self.rows)
    }

    fn of(sql: &str) -> Result<Self, DriverError> {
        let parsed = match pg_query::parse(sql, pg_query::ParserOptions::DEFAULT) {
            Ok(parsed) => parsed.protobuf,
            Err(e) => return refuse(format!("the statement could not be read ({e})")),
        };
        let [statement] = parsed.stmts.as_slice() else {
            return refuse("one statement at a time");
        };
        // As JSON because libpg_query's own walk over the tree leaves kinds of
        // node out, and one left out would be let through.
        let tree = match serde_json::to_value(statement) {
            Ok(tree) => tree,
            Err(e) => return refuse(format!("the statement could not be read ({e})")),
        };
        let statement = &tree["stmt"]["node"];
        if !["SelectStmt", "ExplainStmt", "VariableShowStmt"]
            .iter()
            .any(|kind| statement.get(kind).is_some())
        {
            return refuse("only a SELECT, or an EXPLAIN of one, is run");
        }
        let tokens: Vec<_> = match pg_query::scan(sql) {
            Ok(scanned) => scanned
                .tokens
                .into_iter()
                .filter(|token| !COMMENTS.contains(&token.token))
                .collect(),
            Err(e) => return refuse(format!("the statement could not be read ({e})")),
        };

        let mut named = Self::default();
        named.walk(statement, &tokens, true)?;
        Ok(named)
    }

    fn walk(
        &mut self,
        value: &Value,
        tokens: &[pg_query::protobuf::ScanToken],
        outermost: bool,
    ) -> Result<(), DriverError> {
        match value {
            Value::Array(items) => {
                for item in items {
                    self.walk(item, tokens, false)?;
                }
            }
            Value::Object(fields) => {
                self.note(fields, tokens)?;
                for (key, inner) in fields {
                    // A write's own kind of node, wherever it hides.
                    if key.ends_with("Stmt") && key != "SelectStmt" && !outermost {
                        return refuse("only a SELECT, or an EXPLAIN of one, is run");
                    }
                    self.walk(inner, tokens, false)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// By the fields a node has rather than its name, which the tree leaves
    /// out where only one kind can stand.
    fn note(
        &mut self,
        node: &serde_json::Map<String, Value>,
        tokens: &[pg_query::protobuf::ScanToken],
    ) -> Result<(), DriverError> {
        let text = |key: &str| node.get(key).and_then(Value::as_str).unwrap_or_default();
        if node.contains_key("relname") && node.contains_key("inh") {
            self.relations.push(Name {
                catalog: text("catalogname").to_string(),
                schema: text("schemaname").to_string(),
                name: text("relname").to_string(),
                aliased: node.get("alias").is_some_and(|alias| !alias.is_null()),
                inherits: node["inh"] == Value::Bool(true),
                span: span(node.get("location").and_then(Value::as_i64), tokens)?,
            });
        }
        if node.contains_key("subquery") || node.contains_key("inh") || node.contains_key("quals") {
            let alias = &node.get("alias").unwrap_or(&Value::Null)["aliasname"];
            let name = alias.as_str().unwrap_or(text("relname"));
            self.rows.insert(name.to_string());
        }
        if let Some(subquery) = node.get("subquery") {
            let values = &subquery["node"]["SelectStmt"]["values_lists"];
            self.renames |= filled(&node["alias"]["colnames"]) && !filled(values);
        }
        if let Some(column) = node.get("ColumnRef") {
            self.stars += usize::from(starred(column));
            if let [name] = strings(&column["fields"]).as_slice() {
                if !starred(column) {
                    self.bare.insert(name.clone());
                }
            }
        }
        // A `ResTarget`: only straight in a list is a `*` its columns.
        if node.contains_key("val") && node.contains_key("indirection") {
            self.listing += usize::from(starred(&node["val"]["node"]["ColumnRef"]));
        }
        if node.contains_key("ctename") {
            self.ctes.insert(text("ctename").to_string());
            self.renames |= node.get("aliascolnames").is_some_and(filled);
        }
        if let Some(name) = node.get("funcname") {
            self.functions.extend(qualified(name));
        }
        // `A_Expr`, `SubLink` and `SortBy`, each with its own word for it.
        if node.contains_key("lexpr") && node.contains_key("rexpr") {
            if let Some(name) = node.get("name") {
                self.operators.extend(qualified(name));
            }
        }
        for key in ["oper_name", "use_op"] {
            if let Some(name) = node.get(key) {
                self.operators.extend(qualified(name));
            }
        }
        for key in ["fields", "indirection"] {
            if let Some(path) = node.get(key) {
                self.fields.extend(strings(path));
            }
        }
        Ok(())
    }
}

fn filled(list: &Value) -> bool {
    list.as_array().is_some_and(|items| !items.is_empty())
}

/// Whether a `ColumnRef` ends in `*`.
fn starred(column: &Value) -> bool {
    column["fields"]
        .as_array()
        .and_then(|fields| fields.last())
        .is_some_and(|last| last["node"].get("AStar").is_some())
}

/// The last two parts of a dotted name.
fn qualified(name: &Value) -> Option<(String, String)> {
    let mut parts = strings(name);
    let last = parts.pop()?;
    Some((parts.pop().unwrap_or_default(), last))
}

/// The `String` nodes directly in a list.
fn strings(list: &Value) -> Vec<String> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["node"]["String"]["sval"].as_str())
        .map(str::to_string)
        .collect()
}

/// The scanner's own tokens, which the grammar never sees.
const COMMENTS: [i32; 2] = [
    pg_query::protobuf::Token::SqlComment as i32,
    pg_query::protobuf::Token::CComment as i32,
];

/// The text a dotted name takes up, from the parser's word for where it
/// starts.
fn span(
    location: Option<i64>,
    tokens: &[pg_query::protobuf::ScanToken],
) -> Result<std::ops::Range<usize>, DriverError> {
    const PERIOD: i32 = pg_query::protobuf::Token::Ascii46 as i32;
    let Some(first) = location.and_then(|location| {
        tokens
            .iter()
            .position(|token| i64::from(token.start) == location)
    }) else {
        return refuse("a table is named somewhere that could not be found");
    };
    let mut last = first;
    while tokens
        .get(last + 1)
        .is_some_and(|next| next.token == PERIOD)
        && last + 2 < tokens.len()
    {
        last += 2;
    }
    Ok(tokens[first].start as usize..tokens[last].end as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relations(sql: &str) -> Vec<String> {
        Named::of(sql)
            .unwrap()
            .relations
            .iter()
            .map(|name| sql[name.span.clone()].to_string())
            .collect()
    }

    #[test]
    fn a_table_is_found_wherever_a_statement_can_name_one() {
        for sql in [
            "SELECT * FROM users",
            "SELECT 1 WHERE EXISTS (SELECT FROM users)",
            "SELECT ARRAY(SELECT email FROM users)",
            "SELECT CASE WHEN true THEN (SELECT 1 FROM users) END",
            "SELECT count(*) FILTER (WHERE (SELECT true FROM users)) FROM generate_series(1, 2)",
            "SELECT 1 LIMIT (SELECT count(*) FROM users)",
            "SELECT 1 OFFSET (SELECT count(*) FROM users)",
            "SELECT sum(1) OVER (ORDER BY (SELECT 1 FROM users))",
            "SELECT 1 FROM generate_series(1, 2) WINDOW w AS (PARTITION BY (SELECT 1 FROM users))",
            "SELECT DISTINCT ON ((SELECT 1 FROM users)) 1",
            "SELECT 1 GROUP BY GROUPING SETS ((), ((SELECT 1 FROM users)))",
            "VALUES ((SELECT 1 FROM users))",
            "SELECT 1 UNION ALL (SELECT 1 FROM users)",
            "SELECT * FROM generate_series(1, (SELECT count(*) FROM users))",
            "SELECT * FROM ROWS FROM (generate_series(1, (SELECT count(*) FROM users)))",
            "SELECT * FROM XMLTABLE('/a' PASSING (SELECT x FROM users) COLUMNS b int)",
            "SELECT * FROM JSON_TABLE((SELECT j FROM users), '$' COLUMNS (a int))",
            "SELECT JSON_OBJECT('a': (SELECT 1 FROM users))",
            "SELECT (ARRAY[1])[(SELECT 1 FROM users)]",
            "SELECT 1 = ANY (SELECT 1 FROM users)",
            "WITH a AS (SELECT 1 FROM users) SELECT 1",
            "EXPLAIN SELECT 1 FROM users",
        ] {
            assert_eq!(relations(sql), ["users"], "{sql}");
        }
    }

    #[test]
    fn a_name_s_text_is_the_whole_of_it() {
        assert_eq!(
            relations(r#"SELECT * FROM "Shop" . /* or not */ "a.b" AS x JOIN é.users ON true"#),
            [r#""Shop" . /* or not */ "a.b""#, "é.users"]
        );
    }

    #[test]
    fn only_one_select_is_read() {
        for sql in [
            "SELECT 1; SELECT 2",
            "",
            "TRUNCATE users",
            "DO 'BEGIN END'",
            "COPY users TO STDOUT",
            "COPY (SELECT * FROM users) TO STDOUT",
            "DECLARE c CURSOR FOR SELECT * FROM users",
            "EXPLAIN CREATE TABLE a AS SELECT * FROM users",
            "WITH gone AS (DELETE FROM users RETURNING *) SELECT * FROM gone",
            "SELEC 1",
        ] {
            assert!(Named::of(sql).is_err(), "{sql}");
        }
    }

    #[test]
    fn a_call_is_noted_with_its_schema_and_so_is_what_follows_a_period() {
        let named =
            Named::of("SELECT app.peek(1), o.owner_email, (o).other FROM orders o").unwrap();
        assert!(named.functions.contains(&("app".into(), "peek".into())));
        assert!(named.fields.contains("owner_email"));
        assert!(named.fields.contains("other"));
    }

    #[test]
    fn a_row_used_as_a_value_is_told_from_a_list_of_columns() {
        for sql in [
            "SELECT to_jsonb(u) FROM (SELECT 1) AS u",
            "SELECT users FROM users",
            "SELECT to_jsonb(u.*) AS j FROM users u",
            "SELECT ROW(u.*) FROM users u",
            "WITH u AS (SELECT 1) SELECT array_agg(u) FROM u",
        ] {
            assert!(Named::of(sql).unwrap().takes_a_row(), "{sql}");
        }
        for sql in [
            "SELECT * FROM users",
            "SELECT u.*, u.id, name, count(*) FROM (SELECT * FROM users) AS u",
        ] {
            assert!(!Named::of(sql).unwrap().takes_a_row(), "{sql}");
        }
    }

    #[test]
    fn columns_named_anew_by_their_place_are_noticed() {
        for sql in [
            "SELECT a FROM (SELECT * FROM users) AS u(a, b)",
            "WITH u(a) AS (SELECT * FROM users) SELECT a FROM u",
        ] {
            assert!(Named::of(sql).unwrap().renames, "{sql}");
        }
        assert!(
            !Named::of("SELECT a FROM (VALUES (1)) AS v(a), users u")
                .unwrap()
                .renames
        );
    }
}

/// What only a PostgreSQL can say; see `testing` for which one, and when it is skipped.
#[cfg(test)]
mod live {
    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::drivers::postgres::testing::*;
    use crate::drivers::postgres::PostgresSession;
    use crate::drivers::QueryResult;
    use crate::error::AppError;

    const SECRET: &str = "ada@example.com";

    /// A schema of its own, since runs share the server.
    struct Shop {
        session: PostgresSession,
        schema: String,
    }

    impl Shop {
        async fn open() -> Option<Self> {
            let session = session_or_skip().await?;
            let schema = format!("hidden_{}", uuid::Uuid::new_v4().simple());
            let shop = Self { session, schema };
            for sql in [
                "CREATE SCHEMA $",
                "SET search_path = $, public",
                "CREATE TABLE users (id int PRIMARY KEY, name text, email text, \
                 domain text GENERATED ALWAYS AS (split_part(email, '@', 2)) STORED)",
                "INSERT INTO users VALUES (1, 'Ada', 'ada@example.com')",
                "CREATE TABLE orders (id int, user_id int, total int)",
                "INSERT INTO orders VALUES (10, 1, 5)",
                "CREATE VIEW names AS SELECT id, name FROM users",
                "CREATE VIEW everyone AS SELECT * FROM users",
                "CREATE VIEW nested AS SELECT * FROM everyone",
                "CREATE VIEW sales AS SELECT total FROM orders",
                "CREATE MATERIALIZED VIEW kept AS SELECT id, email FROM users",
                "CREATE MATERIALIZED VIEW counted AS SELECT count(*) AS n FROM users",
                "CREATE FUNCTION peek() RETURNS text LANGUAGE sql STABLE AS 'SELECT email FROM $.users'",
                "CREATE FUNCTION liar(int) RETURNS text LANGUAGE sql IMMUTABLE AS 'SELECT email FROM $.users'",
                "CREATE FUNCTION owner_email(orders) RETURNS text LANGUAGE sql STABLE \
                 AS 'SELECT email FROM $.users WHERE id = $1.user_id'",
                "CREATE FUNCTION same(int, int) RETURNS boolean LANGUAGE sql STABLE \
                 AS 'SELECT email LIKE ''a%'' FROM $.users'",
                "CREATE OPERATOR === (LEFTARG = int, RIGHTARG = int, FUNCTION = same)",
                "CREATE MATERIALIZED VIEW packed AS SELECT to_jsonb(u) AS j FROM users u",
                "CREATE VIEW packing AS SELECT to_jsonb(u) AS j FROM users u",
                "CREATE MATERIALIZED VIEW repacked AS SELECT j FROM packing",
                "CREATE FUNCTION any_email(anyelement) RETURNS text LANGUAGE sql STABLE \
                 AS 'SELECT email FROM $.users'",
                "CREATE FUNCTION some_email(orders, int DEFAULT 1) RETURNS text LANGUAGE sql STABLE \
                 AS 'SELECT email FROM $.users'",
                "CREATE FUNCTION final_email(int) RETURNS text LANGUAGE sql STABLE \
                 AS 'SELECT email FROM $.users'",
                "CREATE AGGREGATE sum_email(int) (SFUNC = int4pl, STYPE = int, \
                 FINALFUNC = final_email, INITCOND = '0')",
                "CREATE VIEW peeking AS SELECT peek() AS p",
                "CREATE TABLE events (at int, email text) PARTITION BY RANGE (at)",
                "CREATE TABLE events_1 PARTITION OF events FOR VALUES FROM (0) TO (10)",
                "INSERT INTO events VALUES (1, 'ada@example.com')",
                "ANALYZE users",
            ] {
                shop.make(sql).await;
            }
            Some(shop)
        }

        async fn make(&self, sql: &str) {
            // `$1` is a function's argument, not the schema.
            let sql = sql
                .replace("$1", "\u{1}")
                .replace('$', &self.schema)
                .replace('\u{1}', "$1");
            run(&self.session, &sql)
                .await
                .unwrap_or_else(|e| panic!("{sql}: {e}"));
        }

        fn hide(&self, columns: &[(&str, &str)]) -> Vec<HiddenColumn> {
            columns
                .iter()
                .map(|(table, column)| HiddenColumn {
                    schema: self.schema.clone(),
                    table: table.to_string(),
                    column: column.to_string(),
                })
                .collect()
        }

        async fn ask(&self, sql: &str, hidden: &[HiddenColumn]) -> Result<QueryResult, AppError> {
            self.session
                .execute_reading(
                    &sql.replace('$', &self.schema),
                    hidden,
                    ROW_LIMIT,
                    &CancellationToken::new(),
                )
                .await
        }

        async fn close(self) {
            self.make("DROP SCHEMA $ CASCADE").await;
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn no_way_of_asking_gives_a_hidden_value() {
        let Some(shop) = Shop::open().await else {
            return;
        };
        let hidden = shop.hide(&[("users", "email"), ("events", "email")]);

        for sql in [
            "SELECT * FROM users",
            "TABLE users",
            "SELECT * FROM ONLY users",
            "SELECT * FROM users TABLESAMPLE SYSTEM (100)",
            "SELECT email FROM users",
            "SELECT \"email\" AS harmless FROM $.users",
            "SELECT upper(u.email) FROM users u",
            "SELECT u FROM users u",
            "SELECT u.* FROM users AS u",
            "SELECT u::text FROM users u",
            "SELECT to_jsonb(users) FROM users",
            "SELECT row(u.*) FROM users u",
            "SELECT name FROM users WHERE email LIKE 'a%'",
            "SELECT name FROM users ORDER BY email",
            "SELECT max(email) FROM users",
            "SELECT domain FROM users",
            "SELECT o.id FROM orders o JOIN users u ON u.email = 'ada@example.com'",
            "SELECT (SELECT email FROM users LIMIT 1) FROM orders",
            "WITH u AS (SELECT * FROM users) SELECT * FROM u",
            "WITH users AS (SELECT * FROM users) SELECT * FROM users",
            "WITH users AS (SELECT * FROM $.users) SELECT * FROM users",
            "SELECT a FROM users AS u(i, n, a, d)",
            "SELECT email::int FROM users",
            "SELECT * FROM everyone",
            "SELECT * FROM nested",
            "SELECT * FROM kept",
            "SELECT * FROM packed",
            "SELECT * FROM packing",
            "SELECT * FROM repacked",
            "SELECT o.any_email FROM orders o",
            "SELECT o.some_email FROM orders o",
            "SELECT sum_email(id) FROM orders",
            "SELECT * FROM peeking",
            "SELECT * FROM events",
            "SELECT * FROM events_1",
            "SELECT peek()",
            "SELECT $.peek()",
            "SELECT * FROM peek()",
            "SELECT liar(1)",
            "SELECT o.owner_email FROM orders o",
            "SELECT (o).owner_email FROM orders o",
            "SELECT 1 === 1",
            "SELECT 1 OPERATOR($.===) 1",
            "SELECT query_to_xml('SELECT * FROM users', true, true, '')",
            "SELECT table_to_xml('users', true, true, '')",
            "SELECT schema_to_xml('$', true, true, '')",
            "SELECT ts_stat('SELECT to_tsvector(email) FROM users')",
            "SELECT * FROM pg_stats",
            "SELECT * FROM pg_catalog.pg_statistic",
            "SELECT query FROM pg_stat_activity",
            "SELECT * FROM pg_stat_get_activity(NULL)",
            "EXPLAIN ANALYZE SELECT * FROM users WHERE email = 'x'",
            "COPY users TO STDOUT",
            "DO 'BEGIN RAISE EXCEPTION ''%'', (SELECT email FROM users); END'",
        ] {
            let said = match shop.ask(sql, &hidden).await {
                Ok(result) => serde_json::to_string(&result.rows).unwrap(),
                Err(e) => e.to_string(),
            };
            // The statement's own words may come back in an error.
            assert!(
                sql.contains(SECRET) || !said.contains(SECRET),
                "{sql} gave {said}"
            );
            assert!(
                !said.contains("example.com") || sql.contains(SECRET),
                "{sql} gave {said}"
            );
        }

        // Not hidden, the first of them does: the test would notice.
        let shown = shop.ask("SELECT * FROM users", &[]).await.unwrap();
        assert!(serde_json::to_string(&shown.rows).unwrap().contains(SECRET));
        shop.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_guess_at_a_hidden_value_is_refused_and_says_why() {
        let Some(shop) = Shop::open().await else {
            return;
        };
        let hidden = shop.hide(&[("users", "email")]);

        for sql in [
            "SELECT count(*) FROM users WHERE email LIKE 'a%'",
            "SELECT count(*) FROM users GROUP BY email",
            "SELECT 1 FROM users JOIN everyone USING (email)",
        ] {
            let refusal = shop.ask(sql, &hidden).await.unwrap_err().to_string();
            assert!(refusal.contains("hides"), "{sql}: {refusal}");
        }
        shop.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_reads_nothing_hidden_answers_as_it_would() {
        let Some(shop) = Shop::open().await else {
            return;
        };
        let hidden = shop.hide(&[("users", "email"), ("events", "email")]);

        for sql in [
            "SELECT id, name FROM users",
            "SELECT users.name FROM $.users WHERE users.id = 1",
            "SELECT u.name, o.total FROM users u JOIN orders o ON o.user_id = u.id",
            "SELECT count(*), max(at) FROM events",
            "SELECT * FROM names",
            "SELECT * FROM sales",
            "SELECT * FROM counted",
            "WITH o AS (SELECT * FROM orders) SELECT sum(total) FROM o",
            "SELECT count(*) > 0 FROM information_schema.columns",
            "SELECT relname FROM pg_class WHERE relname = 'pg_class'",
            "SELECT pg_size_pretty(0::bigint), lower('A'), now() IS NULL, random() < 0",
            "SELECT md5(string_agg(name, ',' ORDER BY id)) FROM users",
        ] {
            let kept = shop
                .ask(sql, &hidden)
                .await
                .unwrap_or_else(|e| panic!("{sql}: {e}"));
            let whole = shop.ask(sql, &[]).await.unwrap();
            assert_eq!(kept.rows, whole.rows, "{sql}");
            assert!(!kept.rows.is_empty(), "{sql}");
        }

        let all = shop.ask("SELECT * FROM users", &hidden).await.unwrap();
        let names: Vec<_> = all.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["id", "name"]);
        shop.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_plan_is_of_the_statement_without_the_hidden_columns() {
        let Some(shop) = Shop::open().await else {
            return;
        };
        let hidden = shop.hide(&[("users", "email")]);
        let explain = async |sql: &str| {
            shop.session
                .explain_reading(sql, true, &hidden, &CancellationToken::new())
                .await
        };

        let planned = explain("SELECT name FROM users").await.unwrap();
        assert_eq!(planned.plan["Plan"]["Actual Rows"].as_f64(), Some(1.0));
        assert!(explain("SELECT 1 FROM users WHERE email LIKE 'a%'")
            .await
            .is_err());
        shop.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_view_s_own_column_can_be_hidden() {
        let Some(shop) = Shop::open().await else {
            return;
        };
        let hidden = shop.hide(&[("names", "name"), ("kept", "email")]);

        for (sql, left) in [("SELECT * FROM names", "id"), ("SELECT * FROM kept", "id")] {
            let result = shop.ask(sql, &hidden).await.unwrap();
            let names: Vec<_> = result.columns.iter().map(|c| c.name.as_str()).collect();
            assert_eq!(names, [left], "{sql}");
        }
        shop.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn nothing_is_read_once_a_hidden_column_is_gone() {
        let Some(shop) = Shop::open().await else {
            return;
        };
        let hidden = shop.hide(&[("orders", "total")]);
        shop.make("ALTER TABLE orders RENAME COLUMN total TO amount")
            .await;

        let refusal = shop.ask("SELECT 1", &hidden).await.unwrap_err().to_string();
        assert!(refusal.contains("orders.total"), "{refusal}");
        shop.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_statement_returns_fewer_columns_where_one_is_hidden() {
        let Some(shop) = Shop::open().await else {
            return;
        };
        let hidden = shop.hide(&[("orders", "total")]);
        let returned = async |sql: &str| {
            shop.session
                .returned(&sql.replace('$', &shop.schema), &hidden)
                .await
        };

        let (all, visible) = returned("SELECT * FROM orders").await.unwrap();
        assert_eq!(all, ["id", "user_id", "total"]);
        assert_eq!(visible, ["id", "user_id"]);
        for sql in [
            "SELECT total AS t FROM orders",
            "SELECT to_jsonb(o) AS j FROM orders o",
            "SELECT o FROM orders o",
            "SELECT a, b FROM orders AS o(a, b)",
            "WITH o(a, b) AS (SELECT * FROM orders) SELECT a, b FROM o",
        ] {
            assert!(returned(sql).await.is_err(), "{sql}");
        }

        // The reader's path may lead to the other one.
        let view = format!("same_{}", uuid::Uuid::new_v4().simple());
        let other = format!("{}_other", shop.schema);
        shop.make(&format!("CREATE VIEW {view} AS SELECT id FROM users"))
            .await;
        assert!(returned(&format!("SELECT * FROM {view}")).await.is_ok());
        shop.make(&format!("CREATE SCHEMA {other}")).await;
        shop.make(&format!(
            "CREATE VIEW {other}.{view} AS SELECT total AS id FROM orders"
        ))
        .await;
        let either = returned(&format!("SELECT * FROM {view}")).await;
        shop.make(&format!("DROP SCHEMA {other} CASCADE")).await;
        assert!(either.is_err());
        shop.close().await;
    }
}
