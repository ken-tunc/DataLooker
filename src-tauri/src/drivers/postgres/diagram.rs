//! What an entity-relationship diagram of one schema is drawn from.

use std::collections::HashSet;

use sqlx::{PgConnection, Row};

use crate::drivers::{DiagramColumn, DiagramTable, ForeignKey, SchemaDiagram};

/// The schema's tables, and any table of another schema that a foreign key
/// joins to one of them, without which the key would lead nowhere.
///
/// Views and foreign tables can be on neither end of a key. A partition is
/// its parent's storage: its columns and keys are the parent's again. One that
/// has a key of its own still comes in through the key.
///
/// `indkey` lists the columns an index only `INCLUDE`s after those it is on.
const TABLES: &str = "
    WITH keyed AS (
        SELECT k.conrelid, k.confrelid
          FROM pg_constraint k
          JOIN pg_class f ON f.oid = k.conrelid
          JOIN pg_class t ON t.oid = k.confrelid
          JOIN pg_namespace n ON n.nspname = $1 AND n.oid IN (f.relnamespace, t.relnamespace)
         WHERE k.contype = 'f' AND k.conparentid = 0
    ), shown AS (
        SELECT c.oid
          FROM pg_class c
          JOIN pg_namespace n ON n.oid = c.relnamespace
         WHERE n.nspname = $1 AND c.relkind IN ('r', 'p') AND NOT c.relispartition
        UNION SELECT conrelid FROM keyed
        UNION SELECT confrelid FROM keyed
    )
    SELECT n.nspname AS schema_name,
           c.relname AS table_name,
           a.attname AS column_name,
           format_type(a.atttypid, a.atttypmod) AS data_type,
           NOT a.attnotnull AS nullable,
           EXISTS (SELECT 1 FROM pg_index i
                    WHERE i.indrelid = c.oid AND i.indisprimary
                      AND a.attnum = ANY ((i.indkey::int2[])[0:i.indnkeyatts - 1])) AS primary_key
      FROM shown
      JOIN pg_class c ON c.oid = shown.oid
      JOIN pg_namespace n ON n.oid = c.relnamespace
      LEFT JOIN pg_attribute a
             ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
     ORDER BY n.nspname, c.relname, a.attnum
";

/// A key on a partitioned table is written again for each partition, with
/// `conparentid` naming the one the reader made.
///
/// At most one row can hold a given reference when a unique index covers no
/// column but the key's. A partial index says so only of some rows, and an
/// expression, which `indkey` holds as 0, is not a column.
const FOREIGN_KEYS: &str = "
    SELECT k.conname AS name,
           fn.nspname AS from_schema,
           f.relname AS from_table,
           ARRAY(SELECT a.attname::text
                   FROM unnest(k.conkey) WITH ORDINALITY AS u (attnum, at)
                   JOIN pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = u.attnum
                  ORDER BY u.at) AS from_columns,
           tn.nspname AS to_schema,
           t.relname AS to_table,
           ARRAY(SELECT a.attname::text
                   FROM unnest(k.confkey) WITH ORDINALITY AS u (attnum, at)
                   JOIN pg_attribute a ON a.attrelid = k.confrelid AND a.attnum = u.attnum
                  ORDER BY u.at) AS to_columns,
           EXISTS (SELECT 1 FROM pg_attribute a
                    WHERE a.attrelid = k.conrelid AND a.attnum = ANY (k.conkey)
                      AND NOT a.attnotnull) AS optional,
           EXISTS (SELECT 1 FROM pg_index i
                    WHERE i.indrelid = k.conrelid AND i.indisunique AND i.indisvalid
                      AND i.indpred IS NULL
                      AND (i.indkey::int2[])[0:i.indnkeyatts - 1] <@ k.conkey) AS one_to_one
      FROM pg_constraint k
      JOIN pg_class f ON f.oid = k.conrelid
      JOIN pg_namespace fn ON fn.oid = f.relnamespace
      JOIN pg_class t ON t.oid = k.confrelid
      JOIN pg_namespace tn ON tn.oid = t.relnamespace
     WHERE k.contype = 'f' AND k.conparentid = 0 AND $1 IN (fn.nspname, tn.nspname)
     ORDER BY fn.nspname, f.relname, k.conname
";

pub async fn read(conn: &mut PgConnection, schema: &str) -> Result<SchemaDiagram, sqlx::Error> {
    let mut tables: Vec<DiagramTable> = Vec::new();
    for row in &sqlx::query(TABLES)
        .bind(schema)
        .fetch_all(&mut *conn)
        .await?
    {
        let schema: String = row.try_get("schema_name")?;
        let name: String = row.try_get("table_name")?;
        // The rows arrive grouped by table.
        if !tables
            .last()
            .is_some_and(|last| last.schema == schema && last.name == name)
        {
            tables.push(DiagramTable {
                schema,
                name,
                columns: Vec::new(),
            });
        }
        // A table with no columns still has a row, with the left join's nulls.
        let Some(column) = row.try_get::<Option<String>, _>("column_name")? else {
            continue;
        };
        tables
            .last_mut()
            .expect("just pushed")
            .columns
            .push(DiagramColumn {
                name: column,
                data_type: row.try_get("data_type")?,
                nullable: row.try_get("nullable")?,
                primary_key: row.try_get("primary_key")?,
            });
    }

    let foreign_keys = sqlx::query(FOREIGN_KEYS)
        .bind(schema)
        .fetch_all(conn)
        .await?
        .iter()
        .map(|row| {
            Ok(ForeignKey {
                name: row.try_get("name")?,
                from_schema: row.try_get("from_schema")?,
                from_table: row.try_get("from_table")?,
                from_columns: row.try_get("from_columns")?,
                to_schema: row.try_get("to_schema")?,
                to_table: row.try_get("to_table")?,
                to_columns: row.try_get("to_columns")?,
                optional: row.try_get("optional")?,
                one_to_one: row.try_get("one_to_one")?,
            })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()?;

    Ok(SchemaDiagram {
        foreign_keys: joined(&tables, foreign_keys),
        tables,
    })
}

/// The keys are read after the tables, so one can have been made in between
/// on a table that was not there yet.
fn joined(tables: &[DiagramTable], keys: Vec<ForeignKey>) -> Vec<ForeignKey> {
    let known: HashSet<(&str, &str)> = tables
        .iter()
        .map(|table| (table.schema.as_str(), table.name.as_str()))
        .collect();
    keys.into_iter()
        .filter(|key| {
            known.contains(&(key.from_schema.as_str(), key.from_table.as_str()))
                && known.contains(&(key.to_schema.as_str(), key.to_table.as_str()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_to_a_table_that_was_not_read_is_left_out() {
        let table = |name: &str| DiagramTable {
            schema: "shop".into(),
            name: name.into(),
            columns: Vec::new(),
        };
        let key = |to: &str| ForeignKey {
            name: format!("to_{to}"),
            from_schema: "shop".into(),
            from_table: "orders".into(),
            from_columns: vec!["id".into()],
            to_schema: "shop".into(),
            to_table: to.into(),
            to_columns: vec!["id".into()],
            optional: false,
            one_to_one: false,
        };

        let kept = joined(
            &[table("orders"), table("customers")],
            vec![key("customers"), key("just_made")],
        );

        let names: Vec<&str> = kept.iter().map(|key| key.name.as_str()).collect();
        assert_eq!(names, ["to_customers"]);
    }
}

/// What only a PostgreSQL can say; see `testing` for which one, and when it is skipped.
#[cfg(test)]
mod live {
    use crate::drivers::postgres::testing::*;
    use crate::drivers::{DiagramColumn, ForeignKey};

    #[tokio::test(flavor = "multi_thread")]
    async fn a_schema_s_tables_are_read_with_the_keys_that_join_them() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        for statement in [
            "DROP SCHEMA IF EXISTS diagram_test, diagram_other CASCADE",
            "CREATE SCHEMA diagram_test",
            "CREATE SCHEMA diagram_other",
            "CREATE TABLE diagram_other.regions (id int PRIMARY KEY)",
            "CREATE TABLE diagram_other.unrelated (id int PRIMARY KEY)",
            // Out of the order they are declared in, so that a key's columns
            // are paired by the key and not by the table.
            "CREATE TABLE diagram_test.people (b int, a int NOT NULL, name numeric(10, 2), \
                 region int REFERENCES diagram_other.regions, \
                 PRIMARY KEY (a, b) INCLUDE (name))",
            "CREATE TABLE diagram_test.profiles (pa int NOT NULL, pb int NOT NULL UNIQUE, \
                 CONSTRAINT profile_of FOREIGN KEY (pa, pb) REFERENCES diagram_test.people (a, b))",
            // Unique only where a condition holds, which is not one to one.
            "CREATE TABLE diagram_test.notes (id int PRIMARY KEY, \
                 parent int CONSTRAINT reply_to REFERENCES diagram_test.notes)",
            "CREATE UNIQUE INDEX ON diagram_test.notes (parent) WHERE id > 10",
            "CREATE TABLE diagram_test.empty ()",
            "CREATE VIEW diagram_test.names AS SELECT name FROM diagram_test.people",
            "CREATE TABLE diagram_test.visits (at date NOT NULL, \
                 note int NOT NULL CONSTRAINT visit_note REFERENCES diagram_test.notes) \
                 PARTITION BY RANGE (at)",
            "CREATE TABLE diagram_test.visits_2025 PARTITION OF diagram_test.visits \
                 FOR VALUES FROM ('2025-01-01') TO ('2026-01-01')",
        ] {
            run(&session, statement).await.unwrap();
        }

        let diagram = session.schema_diagram("diagram_test").await.unwrap();
        let other = session.schema_diagram("diagram_other").await.unwrap();
        run(&session, "DROP SCHEMA diagram_test, diagram_other CASCADE")
            .await
            .unwrap();

        let names = |diagram: &crate::drivers::SchemaDiagram| -> Vec<String> {
            diagram
                .tables
                .iter()
                .map(|table| format!("{}.{}", table.schema, table.name))
                .collect()
        };
        assert_eq!(
            names(&diagram),
            [
                "diagram_other.regions",
                "diagram_test.empty",
                "diagram_test.notes",
                "diagram_test.people",
                "diagram_test.profiles",
                "diagram_test.visits",
            ]
        );
        // The table a key comes from is brought in as well as the one it goes to.
        assert_eq!(
            names(&other),
            [
                "diagram_other.regions",
                "diagram_other.unrelated",
                "diagram_test.people",
            ]
        );

        assert!(diagram.tables[1].columns.is_empty());
        let column = |name: &str, data_type: &str, nullable, primary_key| DiagramColumn {
            name: name.into(),
            data_type: data_type.into(),
            nullable,
            primary_key,
        };
        assert_eq!(
            diagram.tables[3].columns,
            [
                column("b", "integer", false, true),
                column("a", "integer", false, true),
                column("name", "numeric(10,2)", true, false),
                column("region", "integer", true, false),
            ]
        );

        let key = |name: &str, from: &str, columns: [&[&str]; 2], to: [&str; 2]| ForeignKey {
            name: name.into(),
            from_schema: "diagram_test".into(),
            from_table: from.into(),
            from_columns: columns[0].iter().map(ToString::to_string).collect(),
            to_schema: to[0].into(),
            to_table: to[1].into(),
            to_columns: columns[1].iter().map(ToString::to_string).collect(),
            optional: false,
            one_to_one: false,
        };
        assert_eq!(
            diagram.foreign_keys,
            [
                ForeignKey {
                    optional: true,
                    ..key(
                        "reply_to",
                        "notes",
                        [&["parent"], &["id"]],
                        ["diagram_test", "notes"]
                    )
                },
                ForeignKey {
                    optional: true,
                    ..key(
                        "people_region_fkey",
                        "people",
                        [&["region"], &["id"]],
                        ["diagram_other", "regions"]
                    )
                },
                ForeignKey {
                    one_to_one: true,
                    ..key(
                        "profile_of",
                        "profiles",
                        [&["pa", "pb"], &["a", "b"]],
                        ["diagram_test", "people"]
                    )
                },
                key(
                    "visit_note",
                    "visits",
                    [&["note"], &["id"]],
                    ["diagram_test", "notes"]
                ),
            ]
        );
    }
}
