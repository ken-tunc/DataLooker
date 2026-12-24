use std::collections::HashMap;

use futures_util::TryStreamExt;
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};

use crate::drivers::{
    Column, Index, Routine, RoutineKind, Schema, SchemaTree, Sequence, Table, TableKind,
    TypeMember, UserType, UserTypeKind,
};

/// `pg_catalog` rather than `information_schema`: it knows about materialized
/// views, and has no permission-filtered views in between.
const TREE: &str = "
    SELECT n.nspname AS schema_name,
           c.relname AS table_name,
           c.relkind AS table_kind,
           obj_description(c.oid, 'pg_class') AS table_comment
      FROM pg_namespace n
      LEFT JOIN pg_class c
             ON c.relnamespace = n.oid AND c.relkind IN ('r', 'p', 'v', 'm', 'f')
     WHERE n.nspname NOT IN ('pg_catalog', 'information_schema')
       AND n.nspname NOT LIKE 'pg\\_toast%'
       AND n.nspname NOT LIKE 'pg\\_temp%'
     ORDER BY n.nspname, c.relname
";

/// What an extension installed is the extension's, and would bury the
/// reader's own functions under hundreds of its.
const ROUTINES: &str = "
    SELECT n.nspname AS schema_name,
           p.proname AS name,
           p.prokind AS kind,
           pg_get_function_identity_arguments(p.oid) AS arguments,
           obj_description(p.oid, 'pg_proc') AS comment
      FROM pg_proc p
      JOIN pg_namespace n ON n.oid = p.pronamespace
     WHERE n.nspname NOT IN ('pg_catalog', 'information_schema')
       AND n.nspname NOT LIKE 'pg\\_toast%'
       AND n.nspname NOT LIKE 'pg\\_temp%'
       AND NOT EXISTS (
           SELECT 1 FROM pg_depend d
            WHERE d.classid = 'pg_proc'::regclass AND d.objid = p.oid AND d.deptype = 'e'
       )
     ORDER BY n.nspname, p.proname, arguments
";

/// `pg_sequences` rather than `last_value` on the sequence itself, which would
/// fail for a role that may not read it. `a` is `OWNED BY`, which `serial`
/// sets; `i` is an identity column. Either belongs to a table in the same
/// schema.
const SEQUENCES: &str = "
    SELECT n.nspname AS schema_name,
           c.relname AS name,
           s.last_value::text AS last_value,
           (SELECT t.relname || '.' || a.attname
              FROM pg_depend d
              JOIN pg_class t ON t.oid = d.refobjid
              JOIN pg_attribute a ON a.attrelid = d.refobjid AND a.attnum = d.refobjsubid
             WHERE d.classid = 'pg_class'::regclass AND d.objid = c.oid
               AND d.refclassid = 'pg_class'::regclass AND d.deptype IN ('a', 'i')
             LIMIT 1) AS owned_by,
           obj_description(c.oid, 'pg_class') AS comment
      FROM pg_class c
      JOIN pg_namespace n ON n.oid = c.relnamespace
      LEFT JOIN pg_sequences s ON s.schemaname = n.nspname AND s.sequencename = c.relname
     WHERE c.relkind = 'S'
       AND n.nspname NOT IN ('pg_catalog', 'information_schema')
       AND n.nspname NOT LIKE 'pg\\_toast%'
       AND n.nspname NOT LIKE 'pg\\_temp%'
     ORDER BY n.nspname, c.relname
";

/// Enums, domains, ranges and composite types made on their own; every table
/// has a composite type too, which is the table's. An extension's are left out
/// as its functions are.
const TYPES: &str = "
    SELECT n.nspname AS schema_name,
           t.typname AS name,
           t.typtype AS kind,
           CASE t.typtype
                WHEN 'd' THEN format_type(t.typbasetype, t.typtypmod)
                WHEN 'r' THEN (SELECT format_type(r.rngsubtype, NULL)
                                 FROM pg_range r WHERE r.rngtypid = t.oid)
           END AS base,
           CASE t.typtype
                WHEN 'e' THEN ARRAY(SELECT e.enumlabel::text FROM pg_enum e
                                     WHERE e.enumtypid = t.oid ORDER BY e.enumsortorder)
                WHEN 'c' THEN ARRAY(SELECT a.attname::text FROM pg_attribute a
                                     WHERE a.attrelid = t.typrelid AND a.attnum > 0
                                       AND NOT a.attisdropped ORDER BY a.attnum)
                ELSE ARRAY[]::text[]
           END AS member_names,
           CASE t.typtype
                WHEN 'c' THEN ARRAY(SELECT format_type(a.atttypid, a.atttypmod) FROM pg_attribute a
                                     WHERE a.attrelid = t.typrelid AND a.attnum > 0
                                       AND NOT a.attisdropped ORDER BY a.attnum)
           END AS member_types,
           obj_description(t.oid, 'pg_type') AS comment
      FROM pg_type t
      JOIN pg_namespace n ON n.oid = t.typnamespace
      LEFT JOIN pg_class c ON c.oid = t.typrelid
     WHERE (t.typtype IN ('e', 'd', 'r') OR (t.typtype = 'c' AND c.relkind = 'c'))
       AND n.nspname NOT IN ('pg_catalog', 'information_schema')
       AND n.nspname NOT LIKE 'pg\\_toast%'
       AND n.nspname NOT LIKE 'pg\\_temp%'
       AND NOT EXISTS (
           SELECT 1 FROM pg_depend d
            WHERE d.classid = 'pg_type'::regclass AND d.objid = t.oid AND d.deptype = 'e'
       )
     ORDER BY n.nspname, t.typname
";

/// Overloads share a name, and the arguments tell them apart.
///
/// `pg_get_functiondef` refuses an aggregate, so one is written from
/// `pg_aggregate`: its state, final, combine and (de)serialization functions,
/// starting value and sort operator. The moving-aggregate and parallel options
/// are left out.
/// An ordered-set aggregate's `ORDER BY` is already in its arguments.
const ROUTINE_DEFINITION: &str = "
    SELECT CASE WHEN p.prokind <> 'a' THEN pg_get_functiondef(p.oid) ELSE
           format(E'CREATE OR REPLACE AGGREGATE %I.%I(%s) (\\n    %s\\n);',
                  n.nspname, p.proname, pg_get_function_identity_arguments(p.oid),
                  concat_ws(E',\\n    ',
                      'SFUNC = ' || a.aggtransfn::regproc,
                      'STYPE = ' || format_type(a.aggtranstype, NULL),
                      CASE WHEN a.aggfinalfn <> 0 THEN 'FINALFUNC = ' || a.aggfinalfn::regproc END,
                      CASE WHEN a.aggfinalextra THEN 'FINALFUNC_EXTRA' END,
                      CASE WHEN a.aggcombinefn <> 0
                           THEN 'COMBINEFUNC = ' || a.aggcombinefn::regproc END,
                      CASE WHEN a.aggserialfn <> 0
                           THEN 'SERIALFUNC = ' || a.aggserialfn::regproc END,
                      CASE WHEN a.aggdeserialfn <> 0
                           THEN 'DESERIALFUNC = ' || a.aggdeserialfn::regproc END,
                      CASE WHEN a.agginitval IS NOT NULL
                           THEN 'INITCOND = ' || quote_literal(a.agginitval) END,
                      (SELECT 'SORTOP = OPERATOR(' || quote_ident(os.nspname) || '.' || o.oprname || ')'
                         FROM pg_operator o JOIN pg_namespace os ON os.oid = o.oprnamespace
                        WHERE o.oid = a.aggsortop),
                      CASE WHEN a.aggkind = 'h' THEN 'HYPOTHETICAL' END))
           END
      FROM pg_proc p
      JOIN pg_namespace n ON n.oid = p.pronamespace
      LEFT JOIN pg_aggregate a ON a.aggfnoid = p.oid
     WHERE n.nspname = $1 AND p.proname = $2
       AND pg_get_function_identity_arguments(p.oid) = $3
";

/// Every index, those backing a constraint too: the tree is where a reader
/// looks for what an index costs. A partitioned table's index keeps nothing of
/// its own, so its size is its leaf partitions' added up.
const INDEXES: &str = "
    SELECT ic.relname AS name,
           am.amname AS method,
           array_to_string(ARRAY(
               SELECT pg_get_indexdef(i.indexrelid, k, true)
                 FROM generate_series(1, i.indnkeyatts) k
                ORDER BY k
           ), ', ') AS keys,
           pg_get_expr(i.indpred, i.indrelid, true) AS condition,
           i.indisvalid AS is_valid,
           i.indisunique AS is_unique,
           i.indisprimary AS is_primary,
           CASE WHEN ic.relkind = 'I'
                THEN (SELECT coalesce(sum(pg_relation_size(t.relid)), 0)::bigint
                        FROM pg_partition_tree(i.indexrelid) t WHERE t.isleaf)
                ELSE pg_relation_size(i.indexrelid)
           END AS bytes
      FROM pg_index i
      JOIN pg_class ic ON ic.oid = i.indexrelid
      JOIN pg_am am ON am.oid = ic.relam
      JOIN pg_class c ON c.oid = i.indrelid
      JOIN pg_namespace n ON n.oid = c.relnamespace
     WHERE n.nspname = $1 AND c.relname = $2
     ORDER BY i.indisprimary DESC, ic.relname
";

const COLUMNS: &str = "
    SELECT a.attname AS column_name,
           format_type(a.atttypid, a.atttypmod) AS data_type,
           NOT a.attnotnull AS nullable,
           col_description(c.oid, a.attnum) AS comment
      FROM pg_attribute a
      JOIN pg_class c ON c.oid = a.attrelid
      JOIN pg_namespace n ON n.oid = c.relnamespace
     WHERE n.nspname = $1 AND c.relname = $2
       AND a.attnum > 0 AND NOT a.attisdropped
     ORDER BY a.attnum
";

pub async fn tree(conn: &mut PgConnection) -> Result<SchemaTree, sqlx::Error> {
    let mut schemas: Vec<Schema> = Vec::new();
    let mut rows = sqlx::query(TREE).fetch(&mut *conn);

    while let Some(row) = rows.try_next().await? {
        let schema_name: String = row.try_get("schema_name")?;

        // The rows arrive grouped by schema and table.
        if schemas.last().map(|s| s.name.as_str()) != Some(&schema_name) {
            schemas.push(Schema {
                name: schema_name,
                tables: Vec::new(),
                routines: Vec::new(),
                sequences: Vec::new(),
                types: Vec::new(),
            });
        }
        // A schema with no tables still has a row, with the left join's nulls
        // in it.
        let Some(table_name) = row.try_get::<Option<String>, _>("table_name")? else {
            continue;
        };
        schemas.last_mut().expect("just pushed").tables.push(Table {
            name: table_name,
            kind: table_kind(row.try_get::<i8, _>("table_kind")? as u8 as char),
            comment: row.try_get("table_comment")?,
        });
    }
    drop(rows);

    // Looked up rather than walked in step: the server orders names by its
    // collation, which need not be the order Rust compares them in.
    let at: HashMap<String, usize> = schemas
        .iter()
        .enumerate()
        .map(|(at, schema)| (schema.name.clone(), at))
        .collect();
    for (schema_name, routine) in routines(&mut *conn).await? {
        if let Some(&at) = at.get(&schema_name) {
            schemas[at].routines.push(routine);
        }
    }

    for row in &listed(&mut *conn, SEQUENCES).await? {
        let Some(&at) = at.get(&row.try_get::<String, _>("schema_name")?) else {
            continue;
        };
        schemas[at].sequences.push(Sequence {
            name: row.try_get("name")?,
            last_value: row.try_get("last_value")?,
            owned_by: row.try_get("owned_by")?,
            comment: row.try_get("comment")?,
        });
    }

    let mut rows = sqlx::query(TYPES).fetch(conn);
    while let Some(row) = rows.try_next().await? {
        let Some(&at) = at.get(&row.try_get::<String, _>("schema_name")?) else {
            continue;
        };
        let names: Vec<String> = row.try_get("member_names")?;
        let types: Option<Vec<String>> = row.try_get("member_types")?;
        schemas[at].types.push(UserType {
            name: row.try_get("name")?,
            kind: user_type_kind(row.try_get::<i8, _>("kind")? as u8 as char),
            base: row.try_get("base")?,
            members: members(names, types),
            comment: row.try_get("comment")?,
        });
    }

    Ok(SchemaTree { schemas })
}

/// Each with the schema it is in. One dropped after the catalog listed it is
/// left out: PostgreSQL looks its arguments up as they are now, and has none.
async fn routines(conn: &mut PgConnection) -> Result<Vec<(String, Routine)>, sqlx::Error> {
    let mut found = Vec::new();
    for row in &listed(conn, ROUTINES).await? {
        let Some(arguments) = row.try_get("arguments")? else {
            continue;
        };
        found.push((
            row.try_get("schema_name")?,
            Routine {
                name: row.try_get("name")?,
                kind: routine_kind(row.try_get::<i8, _>("kind")? as u8 as char),
                arguments,
                comment: row.try_get("comment")?,
            },
        ));
    }
    Ok(found)
}

/// `None` when no routine of that name takes those arguments.
pub async fn routine_definition(
    conn: &mut PgConnection,
    schema: &str,
    name: &str,
    arguments: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(ROUTINE_DEFINITION)
        .bind(schema)
        .bind(name)
        .bind(arguments)
        .fetch_optional(conn)
        .await
}

pub async fn indexes(
    conn: &mut PgConnection,
    schema: &str,
    table: &str,
) -> Result<Vec<Index>, sqlx::Error> {
    let rows = sqlx::query(INDEXES)
        .bind(schema)
        .bind(table)
        .fetch_all(conn)
        .await?;
    let mut found = Vec::new();
    for row in &rows {
        // Dropped after the catalog listed it, it has no size.
        let Some(bytes) = row.try_get::<Option<i64>, _>("bytes")? else {
            continue;
        };
        found.push(Index {
            name: row.try_get("name")?,
            method: row.try_get("method")?,
            keys: row.try_get("keys")?,
            condition: row.try_get("condition")?,
            valid: row.try_get("is_valid")?,
            unique: row.try_get("is_unique")?,
            primary: row.try_get("is_primary")?,
            bytes: bytes.max(0) as u64,
        });
    }
    Ok(found)
}

pub async fn columns(
    conn: &mut PgConnection,
    schema: &str,
    table: &str,
) -> Result<Vec<Column>, sqlx::Error> {
    let mut columns = Vec::new();
    let mut rows = sqlx::query(COLUMNS).bind(schema).bind(table).fetch(conn);

    while let Some(row) = rows.try_next().await? {
        columns.push(Column {
            name: row.try_get("column_name")?,
            data_type: row.try_get("data_type")?,
            nullable: row.try_get("nullable")?,
            comment: row.try_get("comment")?,
        });
    }
    Ok(columns)
}

/// Every row of a catalog `query` that looks further into what it lists: a
/// sequence is opened for its value, and a routine's arguments and their types
/// are looked up. One dropped in between fails the whole query. Read again, it
/// is no longer listed.
async fn listed(conn: &mut PgConnection, query: &'static str) -> Result<Vec<PgRow>, sqlx::Error> {
    let mut tries = 0;
    loop {
        match sqlx::query(query).fetch_all(&mut *conn).await {
            Err(error) if tries < 3 && vanished(&error) => tries += 1,
            read => return read,
        }
    }
}

/// What PostgreSQL says when something it has just listed is gone.
fn vanished(error: &sqlx::Error) -> bool {
    matches!(
        error,
        sqlx::Error::Database(error)
            if error.code().as_deref() == Some("XX000")
                && ["could not open relation", "cache lookup failed"]
                    .iter()
                    .any(|gone| error.message().starts_with(gone))
    )
}

fn user_type_kind(typtype: char) -> UserTypeKind {
    match typtype {
        'e' => UserTypeKind::Enum,
        'd' => UserTypeKind::Domain,
        'r' => UserTypeKind::Range,
        _ => UserTypeKind::Composite,
    }
}

/// An enum's labels have no types; a composite's attributes each have one.
fn members(names: Vec<String>, types: Option<Vec<String>>) -> Vec<TypeMember> {
    let mut types = types.map(Vec::into_iter);
    names
        .into_iter()
        .map(|name| TypeMember {
            name,
            data_type: types.as_mut().and_then(Iterator::next),
        })
        .collect()
}

fn routine_kind(prokind: char) -> RoutineKind {
    match prokind {
        'p' => RoutineKind::Procedure,
        'a' => RoutineKind::Aggregate,
        'w' => RoutineKind::Window,
        _ => RoutineKind::Function,
    }
}

fn table_kind(relkind: char) -> TableKind {
    match relkind {
        'v' => TableKind::View,
        'm' => TableKind::MaterializedView,
        'f' => TableKind::ForeignTable,
        _ => TableKind::Table,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_routine_is_follows_its_prokind() {
        assert_eq!(routine_kind('f'), RoutineKind::Function);
        assert_eq!(routine_kind('p'), RoutineKind::Procedure);
        assert_eq!(routine_kind('a'), RoutineKind::Aggregate);
        assert_eq!(routine_kind('w'), RoutineKind::Window);
    }

    #[test]
    fn partitioned_tables_are_tables_like_any_other() {
        assert_eq!(table_kind('r'), TableKind::Table);
        assert_eq!(table_kind('p'), TableKind::Table);
        assert_eq!(table_kind('v'), TableKind::View);
        assert_eq!(table_kind('m'), TableKind::MaterializedView);
        assert_eq!(table_kind('f'), TableKind::ForeignTable);
    }
}

/// What only a PostgreSQL can say; see `testing` for which one, and when it is skipped.
#[cfg(test)]
mod live {

    use crate::drivers::postgres::testing::*;

    use crate::drivers::{RoutineKind, TableKind, TypeMember, UserTypeKind};

    #[tokio::test(flavor = "multi_thread")]
    async fn the_tree_carries_every_schema_with_its_tables_and_columns() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        // Named for this test and dropped first, so a run that failed half way
        // through does not change what the next one sees.
        for schema in ["tree_test", "tree_test_empty"] {
            run(&session, &format!("DROP SCHEMA IF EXISTS {schema} CASCADE"))
                .await
                .unwrap();
        }
        run(&session, "CREATE SCHEMA tree_test").await.unwrap();
        run(
            &session,
            "CREATE TABLE tree_test.people (id int PRIMARY KEY, name text NOT NULL, email text)",
        )
        .await
        .unwrap();
        run(
            &session,
            "CREATE VIEW tree_test.names AS SELECT name FROM tree_test.people",
        )
        .await
        .unwrap();
        run(&session, "CREATE SCHEMA tree_test_empty")
            .await
            .unwrap();

        let tree = session.schema_tree().await.unwrap();

        let schema = tree
            .schemas
            .iter()
            .find(|schema| schema.name == "tree_test")
            .expect("the schema just created is in the tree");
        let tables: Vec<&str> = schema.tables.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(tables, ["names", "people"]);

        assert_eq!(schema.tables[1].kind, TableKind::Table);
        assert_eq!(schema.tables[0].kind, TableKind::View);

        // In the order the columns were declared.
        let columns: Vec<(String, String, bool)> = session
            .columns("tree_test", "people")
            .await
            .unwrap()
            .into_iter()
            .map(|column| (column.name, column.data_type, column.nullable))
            .collect();
        assert_eq!(
            columns,
            [
                ("id".to_string(), "integer".to_string(), false),
                ("name".to_string(), "text".to_string(), false),
                ("email".to_string(), "text".to_string(), true)
            ]
        );
        assert!(session
            .columns("tree_test", "nothing")
            .await
            .unwrap()
            .is_empty());

        let empty = tree
            .schemas
            .iter()
            .find(|schema| schema.name == "tree_test_empty")
            .expect("an empty schema is in the tree");
        assert!(empty.tables.is_empty());

        for schema in ["tree_test", "tree_test_empty"] {
            run(&session, &format!("DROP SCHEMA {schema} CASCADE"))
                .await
                .unwrap();
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_comment_is_read_with_the_table_or_column_it_is_on() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        for statement in [
            "DROP SCHEMA IF EXISTS tree_comments CASCADE",
            "CREATE SCHEMA tree_comments",
            "CREATE TABLE tree_comments.people (id int, name text)",
            "CREATE TABLE tree_comments.plain (id int)",
            "COMMENT ON TABLE tree_comments.people IS 'Who bought'",
            "COMMENT ON COLUMN tree_comments.people.name IS 'As they wrote it'",
        ] {
            run(&session, statement).await.unwrap();
        }

        let tree = session.schema_tree().await.unwrap();
        let schema = tree
            .schemas
            .iter()
            .find(|schema| schema.name == "tree_comments")
            .unwrap();
        let comments: Vec<Option<&str>> = schema
            .tables
            .iter()
            .map(|table| table.comment.as_deref())
            .collect();
        assert_eq!(comments, [Some("Who bought"), None]);

        let comments: Vec<Option<String>> = session
            .columns("tree_comments", "people")
            .await
            .unwrap()
            .into_iter()
            .map(|column| column.comment)
            .collect();
        assert_eq!(comments, [None, Some("As they wrote it".to_string())]);

        run(&session, "DROP SCHEMA tree_comments CASCADE")
            .await
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_schema_s_routines_are_listed_by_what_they_take() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        for statement in [
            "DROP SCHEMA IF EXISTS tree_routines CASCADE",
            "CREATE SCHEMA tree_routines",
            "CREATE FUNCTION tree_routines.add(a integer, b integer) RETURNS integer \
                 LANGUAGE sql AS 'SELECT a + b'",
            "CREATE FUNCTION tree_routines.add(a text, b text) RETURNS text \
                 LANGUAGE sql AS 'SELECT a || b'",
            "CREATE PROCEDURE tree_routines.tidy() LANGUAGE sql AS 'SELECT 1'",
            "COMMENT ON PROCEDURE tree_routines.tidy() IS 'Run nightly'",
            "CREATE AGGREGATE tree_routines.total(integer) \
                 (SFUNC = int4pl, STYPE = integer, INITCOND = '0')",
            // A final function handed the aggregate's arguments as well.
            "CREATE FUNCTION tree_routines.finish(s integer, x integer) RETURNS integer \
                 LANGUAGE sql AS 'SELECT s'",
            "CREATE AGGREGATE tree_routines.finished(integer) (SFUNC = int4pl, STYPE = integer, \
                 FINALFUNC = tree_routines.finish, FINALFUNC_EXTRA)",
            // What an extension brings is its own, not the schema's.
            "CREATE EXTENSION citext SCHEMA tree_routines",
        ] {
            run(&session, statement).await.unwrap();
        }

        let tree = session.schema_tree().await.unwrap();
        let schema = tree
            .schemas
            .iter()
            .find(|schema| schema.name == "tree_routines")
            .unwrap();
        let routines: Vec<(&str, &str, RoutineKind, Option<&str>)> = schema
            .routines
            .iter()
            .map(|r| {
                (
                    r.name.as_str(),
                    r.arguments.as_str(),
                    r.kind,
                    r.comment.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            routines,
            [
                ("add", "a integer, b integer", RoutineKind::Function, None),
                ("add", "a text, b text", RoutineKind::Function, None),
                (
                    "finish",
                    "s integer, x integer",
                    RoutineKind::Function,
                    None
                ),
                ("finished", "integer", RoutineKind::Aggregate, None),
                ("tidy", "", RoutineKind::Procedure, Some("Run nightly")),
                ("total", "integer", RoutineKind::Aggregate, None),
            ]
        );

        // Written out, an aggregate makes itself again.
        let aggregate = session
            .routine_definition("tree_routines", "total", "integer")
            .await
            .unwrap()
            .expect("the aggregate just made");
        assert_eq!(
            aggregate,
            "CREATE OR REPLACE AGGREGATE tree_routines.total(integer) (\n    \
             SFUNC = int4pl,\n    STYPE = integer,\n    INITCOND = '0'\n);"
        );
        run(&session, &aggregate).await.unwrap();
        let finished = session
            .routine_definition("tree_routines", "finished", "integer")
            .await
            .unwrap()
            .expect("the aggregate just made");
        assert!(
            finished.contains("FINALFUNC = tree_routines.finish,\n    FINALFUNC_EXTRA"),
            "{finished}"
        );
        run(&session, &finished).await.unwrap();

        let text = session
            .routine_definition("tree_routines", "add", "a text, b text")
            .await
            .unwrap()
            .expect("the overload just made");
        assert!(
            text.starts_with("CREATE OR REPLACE FUNCTION tree_routines.add(a text, b text)"),
            "{text}"
        );
        assert!(text.contains("a || b"), "{text}");
        assert_eq!(
            session
                .routine_definition("tree_routines", "add", "a bigint")
                .await
                .unwrap(),
            None
        );

        run(&session, "DROP SCHEMA tree_routines CASCADE")
            .await
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_schema_s_sequences_and_types_are_listed_with_what_they_hold() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        for statement in [
            "DROP SCHEMA IF EXISTS tree_kinds CASCADE",
            "CREATE SCHEMA tree_kinds",
            "CREATE TABLE tree_kinds.orders (id serial, n bigint GENERATED ALWAYS AS IDENTITY)",
            "CREATE SEQUENCE tree_kinds.tickets",
            "SELECT setval('tree_kinds.tickets', 9007199254740993)",
            "COMMENT ON SEQUENCE tree_kinds.tickets IS 'Handed out at the door'",
            "CREATE TYPE tree_kinds.mood AS ENUM ('sad', 'ok', 'happy')",
            "CREATE TYPE tree_kinds.point AS (x double precision, y numeric(4, 1))",
            "CREATE DOMAIN tree_kinds.positive AS integer CHECK (VALUE > 0)",
            "CREATE TYPE tree_kinds.span AS RANGE (subtype = numeric)",
            // An extension's types are its own, not the schema's. Another
            // extension than the routines test's: one database holds one of
            // each. Its own types are all base types, which are left out
            // anyway, so one is made its member.
            "CREATE EXTENSION hstore SCHEMA tree_kinds",
            "CREATE TYPE tree_kinds.extended AS ENUM ('a')",
            "ALTER EXTENSION hstore ADD TYPE tree_kinds.extended",
        ] {
            run(&session, statement).await.unwrap();
        }

        let tree = session.schema_tree().await.unwrap();
        let schema = tree
            .schemas
            .iter()
            .find(|schema| schema.name == "tree_kinds")
            .unwrap();

        type Row<'a> = (&'a str, Option<&'a str>, Option<&'a str>, Option<&'a str>);
        let sequences: Vec<Row> = schema
            .sequences
            .iter()
            .map(|s| {
                (
                    s.name.as_str(),
                    s.last_value.as_deref(),
                    s.owned_by.as_deref(),
                    s.comment.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            sequences,
            [
                ("orders_id_seq", None, Some("orders.id"), None),
                ("orders_n_seq", None, Some("orders.n"), None),
                (
                    "tickets",
                    Some("9007199254740993"),
                    None,
                    Some("Handed out at the door")
                ),
            ]
        );

        let types: Vec<(&str, UserTypeKind, Option<&str>)> = schema
            .types
            .iter()
            .map(|t| (t.name.as_str(), t.kind, t.base.as_deref()))
            .collect();
        assert_eq!(
            types,
            [
                ("mood", UserTypeKind::Enum, None),
                ("point", UserTypeKind::Composite, None),
                ("positive", UserTypeKind::Domain, Some("integer")),
                ("span", UserTypeKind::Range, Some("numeric")),
            ]
        );
        let labels: Vec<&str> = schema.types[0]
            .members
            .iter()
            .map(|m| m.name.as_str())
            .collect();
        assert_eq!(labels, ["sad", "ok", "happy"]);
        assert_eq!(schema.types[0].members[0].data_type, None);
        assert_eq!(
            schema.types[1].members,
            [
                TypeMember {
                    name: "x".into(),
                    data_type: Some("double precision".into())
                },
                TypeMember {
                    name: "y".into(),
                    data_type: Some("numeric(4,1)".into())
                },
            ]
        );

        run(&session, "DROP SCHEMA tree_kinds CASCADE")
            .await
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_table_s_indexes_are_listed_with_their_keys_and_size() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        for statement in [
            "DROP SCHEMA IF EXISTS tree_indexes CASCADE",
            "CREATE SCHEMA tree_indexes",
            "CREATE TABLE tree_indexes.people (id int PRIMARY KEY, email text UNIQUE, name text)",
            "CREATE INDEX by_name ON tree_indexes.people USING hash (lower(name))",
            "CREATE INDEX covering ON tree_indexes.people (name, id) INCLUDE (email)",
            "CREATE UNIQUE INDEX named ON tree_indexes.people (name) WHERE email IS NOT NULL",
        ] {
            run(&session, statement).await.unwrap();
        }

        let indexes = session.indexes("tree_indexes", "people").await.unwrap();

        let listed: Vec<_> = indexes
            .iter()
            .map(|i| {
                (
                    i.name.as_str(),
                    i.method.as_str(),
                    i.keys.as_str(),
                    i.condition.as_deref(),
                    i.unique,
                    i.primary,
                )
            })
            .collect();
        let named = Some("email IS NOT NULL");
        assert_eq!(
            listed,
            [
                ("people_pkey", "btree", "id", None, true, true),
                ("by_name", "hash", "lower(name)", None, false, false),
                ("covering", "btree", "name, id", None, false, false),
                ("named", "btree", "name", named, true, false),
                ("people_email_key", "btree", "email", None, true, false),
            ]
        );
        // Even an empty index has its metapage.
        assert!(indexes.iter().all(|index| index.bytes > 0), "{indexes:?}");

        // Partitioned twice over: only the leaves hold anything.
        for statement in [
            "CREATE TABLE tree_indexes.events (id int PRIMARY KEY) PARTITION BY RANGE (id)",
            "CREATE TABLE tree_indexes.events_low PARTITION OF tree_indexes.events \
                 FOR VALUES FROM (0) TO (10) PARTITION BY RANGE (id)",
            "CREATE TABLE tree_indexes.events_a PARTITION OF tree_indexes.events_low \
                 FOR VALUES FROM (0) TO (5)",
            "CREATE TABLE tree_indexes.events_b PARTITION OF tree_indexes.events_low \
                 FOR VALUES FROM (5) TO (10)",
        ] {
            run(&session, statement).await.unwrap();
        }
        let leaves = [
            session.indexes("tree_indexes", "events_a").await.unwrap(),
            session.indexes("tree_indexes", "events_b").await.unwrap(),
        ];
        let partitioned = session.indexes("tree_indexes", "events").await.unwrap();
        assert_eq!(
            partitioned[0].bytes,
            leaves.iter().map(|leaf| leaf[0].bytes).sum::<u64>()
        );
        assert!(partitioned[0].bytes > 0);

        assert!(session
            .indexes("tree_indexes", "nothing")
            .await
            .unwrap()
            .is_empty());

        run(&session, "DROP SCHEMA tree_indexes CASCADE")
            .await
            .unwrap();
    }

    async fn connection() -> sqlx::PgConnection {
        let options = sqlx::postgres::PgConnectOptions::new()
            .host(&var("DATALOOKER_TEST_PG_HOST", "localhost"))
            .port(var("DATALOOKER_TEST_PG_PORT", "55432").parse().unwrap())
            .database(&var("DATALOOKER_TEST_PG_DATABASE", "datalooker_test"))
            .username(&var("DATALOOKER_TEST_PG_USERNAME", "datalooker"))
            .password(&var("DATALOOKER_TEST_PG_PASSWORD", "datalooker"));
        <sqlx::PgConnection as sqlx::Connection>::connect_with(&options)
            .await
            .unwrap()
    }

    /// A connection whose snapshot is of now, so that it goes on listing what
    /// is dropped next, as a catalog read racing a drop does.
    async fn before_a_drop() -> sqlx::PgConnection {
        let mut conn = connection().await;
        for statement in [
            "BEGIN ISOLATION LEVEL REPEATABLE READ",
            "SELECT 1 FROM pg_class",
        ] {
            sqlx::query(statement).execute(&mut conn).await.unwrap();
        }
        conn
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_routine_or_an_index_dropped_after_it_was_listed_is_left_out() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        for statement in [
            "DROP SCHEMA IF EXISTS tree_dropped CASCADE",
            "CREATE SCHEMA tree_dropped",
            "CREATE FUNCTION tree_dropped.kept(a int) RETURNS int LANGUAGE sql AS 'SELECT 1'",
            "CREATE FUNCTION tree_dropped.gone(a int) RETURNS int LANGUAGE sql AS 'SELECT 1'",
            "CREATE TABLE tree_dropped.people (id int, name text)",
            "CREATE INDEX kept ON tree_dropped.people (id)",
            "CREATE INDEX gone ON tree_dropped.people (name)",
        ] {
            run(&session, statement).await.unwrap();
        }
        let mut conn = before_a_drop().await;
        run(&session, "DROP FUNCTION tree_dropped.gone(int)")
            .await
            .unwrap();
        run(&session, "DROP INDEX tree_dropped.gone").await.unwrap();

        let routines = super::routines(&mut conn).await;
        let indexes = super::indexes(&mut conn, "tree_dropped", "people").await;
        run(&session, "DROP SCHEMA tree_dropped CASCADE")
            .await
            .unwrap();

        let routines: Vec<String> = routines
            .unwrap()
            .into_iter()
            .filter(|(schema, _)| schema == "tree_dropped")
            .map(|(_, routine)| routine.name)
            .collect();
        assert_eq!(routines, ["kept"]);
        let indexes: Vec<String> = indexes.unwrap().into_iter().map(|i| i.name).collect();
        assert_eq!(indexes, ["kept"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_sequence_dropped_after_it_was_listed_is_recognized_as_gone() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        for statement in [
            "DROP SCHEMA IF EXISTS tree_vanished CASCADE",
            "CREATE SCHEMA tree_vanished",
            "CREATE SEQUENCE tree_vanished.tickets",
        ] {
            run(&session, statement).await.unwrap();
        }
        let mut conn = before_a_drop().await;
        run(&session, "DROP SCHEMA tree_vanished CASCADE")
            .await
            .unwrap();

        let error = sqlx::query(super::SEQUENCES)
            .fetch_all(&mut conn)
            .await
            .unwrap_err();
        assert!(super::vanished(&error), "{error:?}");
        assert!(!super::vanished(&sqlx::Error::RowNotFound));
    }

    /// A routine dropped between two lookups of one query cannot be arranged, so
    /// a function says what PostgreSQL would. It counts in a sequence, which
    /// keeps its count when the statement fails.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_fails_on_something_dropped_is_read_again_but_not_for_ever() {
        if session_or_skip().await.is_none() {
            return;
        }
        let mut conn = connection().await;
        for statement in [
            "CREATE TEMPORARY SEQUENCE reads",
            "CREATE FUNCTION pg_temp.gone_until(last int) RETURNS bigint LANGUAGE plpgsql AS $$
             DECLARE read bigint := nextval('pg_temp.reads');
             BEGIN
                 IF read < last THEN
                     RAISE 'cache lookup failed for aggregate 1' USING ERRCODE = 'XX000';
                 END IF;
                 RETURN read;
             END $$",
        ] {
            sqlx::query(statement).execute(&mut conn).await.unwrap();
        }

        let rows = super::listed(&mut conn, "SELECT pg_temp.gone_until(3)")
            .await
            .unwrap();
        assert_eq!(sqlx::Row::get::<i64, _>(&rows[0], 0), 3);

        let error = super::listed(&mut conn, "SELECT pg_temp.gone_until(100)")
            .await
            .unwrap_err();
        assert!(super::vanished(&error), "{error:?}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_tree_leaves_out_the_catalogs() {
        let Some(session) = session_or_skip().await else {
            return;
        };

        let tree = session.schema_tree().await.unwrap();

        let names: Vec<&str> = tree.schemas.iter().map(|s| s.name.as_str()).collect();
        assert!(!names.contains(&"pg_catalog"), "{names:?}");
        assert!(!names.contains(&"information_schema"), "{names:?}");
    }
}
