//! The keys PostgreSQL's catalog holds, of a whole schema or of one table.

use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};

use crate::drivers::{ForeignKey, TableKeys};

/// The keys `$condition` picks, where `k` is the constraint, `f` and `fn` the
/// table that holds the reference, and `t` and `tn` the one it names.
///
/// At most one row can hold a given reference when a unique index covers no
/// column but the key's. A partial index says so only of some rows, and an
/// expression, which `indkey` holds as 0, is not a column. `indkey` lists the
/// columns an index only `INCLUDE`s after those it is on. A key over a period
/// is never one to one: a unique one keeps periods apart, and many can still
/// fall within the one they name.
///
/// `conperiod` is read through JSON because a server before 18 has no such
/// column.
macro_rules! foreign_keys_where {
    ($condition:literal) => {
        concat!(
            "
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
           NOT k.convalidated
           OR EXISTS (SELECT 1 FROM pg_attribute a
                       WHERE a.attrelid = k.conrelid AND a.attnum = ANY (k.conkey)
                         AND NOT a.attnotnull) AS optional,
           NOT o.period
           AND EXISTS (SELECT 1 FROM pg_index i
                        WHERE i.indrelid = k.conrelid AND i.indisunique AND i.indisvalid
                          AND i.indpred IS NULL
                          AND (i.indkey::int2[])[0:i.indnkeyatts - 1] <@ k.conkey) AS one_to_one,
           o.period
      FROM pg_constraint k
      JOIN pg_class f ON f.oid = k.conrelid
      JOIN pg_namespace fn ON fn.oid = f.relnamespace
      JOIN pg_class t ON t.oid = k.confrelid
      JOIN pg_namespace tn ON tn.oid = t.relnamespace
     CROSS JOIN LATERAL (
           SELECT coalesce((to_jsonb(k) ->> 'conperiod')::boolean, false) AS period) o
     WHERE k.contype = 'f' AND ",
            $condition,
            "
     ORDER BY fn.nspname, f.relname, k.conname
"
        )
    };
}

/// A key on or to a partitioned table is written again for each partition,
/// with `conparentid` naming the one the reader made.
const OF_SCHEMA: &str = foreign_keys_where!("k.conparentid = 0 AND $1 IN (fn.nspname, tn.nspname)");

/// A partition is asked about as a table of its own, so the copies written for
/// it are kept, and only those for partitions at the other end are left out:
/// such a copy is held by the table that holds the key it was made from. That
/// the other end is a partition does not say so, since a key can name one.
const FROM_TABLE: &str = foreign_keys_where!(
    "fn.nspname = $1 AND f.relname = $2
       AND NOT EXISTS (SELECT 1 FROM pg_constraint p
                        WHERE p.oid = k.conparentid AND p.conrelid = k.conrelid)"
);

/// As `FROM_TABLE`, from the other end.
const TO_TABLE: &str = foreign_keys_where!(
    "tn.nspname = $1 AND t.relname = $2
       AND NOT EXISTS (SELECT 1 FROM pg_constraint p
                        WHERE p.oid = k.conparentid AND p.confrelid = k.confrelid)"
);

/// The constraint is asked rather than its index, whose columns include those
/// it only `INCLUDE`s.
const PRIMARY_KEY: &str = "
    SELECT a.attname
      FROM pg_constraint k
      JOIN pg_class c ON c.oid = k.conrelid
      JOIN pg_namespace n ON n.oid = c.relnamespace
     CROSS JOIN unnest(k.conkey) WITH ORDINALITY AS u (attnum, at)
      JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = u.attnum
     WHERE n.nspname = $1 AND c.relname = $2 AND k.contype = 'p'
     ORDER BY u.at
";

/// Those with either end in the schema.
pub async fn of_schema(
    conn: &mut PgConnection,
    schema: &str,
) -> Result<Vec<ForeignKey>, sqlx::Error> {
    let rows = sqlx::query(OF_SCHEMA).bind(schema).fetch_all(conn).await?;
    rows.iter().map(foreign_key).collect()
}

/// Empty for a relation that is not there, as for one with no keys.
pub async fn of_table(
    conn: &mut PgConnection,
    schema: &str,
    table: &str,
) -> Result<TableKeys, sqlx::Error> {
    let primary_key = sqlx::query_scalar(PRIMARY_KEY)
        .bind(schema)
        .bind(table)
        .fetch_all(&mut *conn)
        .await?;
    let mut ends = [Vec::new(), Vec::new()];
    for (end, sql) in ends.iter_mut().zip([FROM_TABLE, TO_TABLE]) {
        let rows = sqlx::query(sql)
            .bind(schema)
            .bind(table)
            .fetch_all(&mut *conn)
            .await?;
        *end = rows.iter().map(foreign_key).collect::<Result<_, _>>()?;
    }
    let [foreign_keys, referenced_by] = ends;
    Ok(TableKeys {
        primary_key,
        foreign_keys,
        referenced_by,
    })
}

fn foreign_key(row: &PgRow) -> Result<ForeignKey, sqlx::Error> {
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
        period: row.try_get("period")?,
    })
}

/// What only a PostgreSQL can say; see `testing` for which one, and when it is skipped.
#[cfg(test)]
mod live {
    use crate::drivers::postgres::testing::*;
    use crate::drivers::ForeignKey;

    #[tokio::test(flavor = "multi_thread")]
    async fn a_primary_key_is_read_in_its_own_order_without_what_it_includes() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        for statement in [
            "DROP SCHEMA IF EXISTS keys_primary CASCADE",
            "CREATE SCHEMA keys_primary",
            "CREATE TABLE keys_primary.visits (note text, person int, day date, \
                 PRIMARY KEY (day, person) INCLUDE (note))",
            "CREATE TABLE keys_primary.loose (id int UNIQUE NOT NULL)",
        ] {
            run(&session, statement).await.unwrap();
        }

        let visits = session.keys("keys_primary", "visits").await.unwrap();
        let loose = session.keys("keys_primary", "loose").await.unwrap();
        run(&session, "DROP SCHEMA keys_primary CASCADE")
            .await
            .unwrap();

        assert_eq!(visits.primary_key, ["day", "person"]);
        assert!(loose.primary_key.is_empty(), "{loose:?}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_key_never_checked_may_name_nothing() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        for statement in [
            "DROP SCHEMA IF EXISTS keys_unchecked CASCADE",
            "CREATE SCHEMA keys_unchecked",
            "CREATE TABLE keys_unchecked.people (id int PRIMARY KEY)",
            "CREATE TABLE keys_unchecked.visits (person int NOT NULL)",
            "INSERT INTO keys_unchecked.visits VALUES (1)",
            "ALTER TABLE keys_unchecked.visits ADD CONSTRAINT visitor \
                 FOREIGN KEY (person) REFERENCES keys_unchecked.people NOT VALID",
        ] {
            run(&session, statement).await.unwrap();
        }

        let unchecked = session.keys("keys_unchecked", "visits").await.unwrap();
        for statement in [
            "INSERT INTO keys_unchecked.people VALUES (1)",
            "ALTER TABLE keys_unchecked.visits VALIDATE CONSTRAINT visitor",
        ] {
            run(&session, statement).await.unwrap();
        }
        let checked = session.keys("keys_unchecked", "visits").await.unwrap();
        run(&session, "DROP SCHEMA keys_unchecked CASCADE")
            .await
            .unwrap();

        assert!(unchecked.foreign_keys[0].optional);
        assert!(!checked.foreign_keys[0].optional);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_key_over_a_period_says_so_and_is_not_one_to_one() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        let version = run(
            &session,
            "SELECT current_setting('server_version_num')::int >= 180000",
        )
        .await
        .unwrap();
        if version.rows != [[serde_json::json!(true)]] {
            eprintln!("skipping: a foreign key has no PERIOD before PostgreSQL 18");
            return;
        }
        for statement in [
            "DROP SCHEMA IF EXISTS keys_period CASCADE",
            "CREATE SCHEMA keys_period",
            // Ranges alone, since a scalar beside one needs `btree_gist`.
            "CREATE TABLE keys_period.rooms (room int4range, valid daterange, \
                 PRIMARY KEY (room, valid WITHOUT OVERLAPS))",
            "CREATE TABLE keys_period.bookings (room int4range, during daterange, \
                 PRIMARY KEY (room, during WITHOUT OVERLAPS), \
                 CONSTRAINT booked FOREIGN KEY (room, PERIOD during) \
                 REFERENCES keys_period.rooms (room, PERIOD valid))",
        ] {
            run(&session, statement).await.unwrap();
        }

        let bookings = session.keys("keys_period", "bookings").await.unwrap();
        run(&session, "DROP SCHEMA keys_period CASCADE")
            .await
            .unwrap();

        let booked = &bookings.foreign_keys[0];
        assert_eq!(booked.from_columns, ["room", "during"]);
        assert!(booked.period);
        assert!(!booked.one_to_one);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_table_s_keys_are_read_from_both_ends_and_a_partition_s_copies_once() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        for statement in [
            "DROP SCHEMA IF EXISTS keys_test, keys_other CASCADE",
            "CREATE SCHEMA keys_test",
            "CREATE SCHEMA keys_other",
            "CREATE TABLE keys_other.regions (id int PRIMARY KEY)",
            // Partitioned, so a key to it is written again for its partition.
            "CREATE TABLE keys_test.people (b int, a int, \
                 region int CONSTRAINT lives_in REFERENCES keys_other.regions, \
                 boss_a int, boss_b int, PRIMARY KEY (a, b), \
                 CONSTRAINT boss FOREIGN KEY (boss_a, boss_b) REFERENCES keys_test.people (a, b)) \
                 PARTITION BY RANGE (a)",
            "CREATE TABLE keys_test.people_1 PARTITION OF keys_test.people \
                 FOR VALUES FROM (0) TO (100)",
            "CREATE TABLE keys_test.visits (at date, pa int, pb int, qa int, qb int, \
                 CONSTRAINT visitor FOREIGN KEY (pa, pb) REFERENCES keys_test.people (a, b), \
                 CONSTRAINT guide FOREIGN KEY (qa, qb) REFERENCES keys_test.people_1 (a, b)) \
                 PARTITION BY RANGE (at)",
            "CREATE TABLE keys_test.visits_2025 PARTITION OF keys_test.visits \
                 FOR VALUES FROM ('2025-01-01') TO ('2026-01-01')",
            // A partition's own key, which no copy for the whole table stands for.
            "ALTER TABLE keys_test.visits_2025 ADD CONSTRAINT host \
                 FOREIGN KEY (pa, qb) REFERENCES keys_test.people (a, b)",
        ] {
            run(&session, statement).await.unwrap();
        }

        let mut read = Vec::new();
        for (schema, table) in [
            ("keys_test", "people"),
            ("keys_test", "visits_2025"),
            ("keys_other", "regions"),
            ("keys_other", "missing"),
        ] {
            read.push(session.keys(schema, table).await.unwrap());
        }
        let partition = session.keys("keys_test", "people_1").await.unwrap();
        run(&session, "DROP SCHEMA keys_test, keys_other CASCADE")
            .await
            .unwrap();

        let ends = |keys: &[ForeignKey]| -> Vec<String> {
            keys.iter()
                .map(|key| {
                    format!(
                        "{}({}) -> {}({})",
                        key.from_table,
                        key.from_columns.join(","),
                        key.to_table,
                        key.to_columns.join(",")
                    )
                })
                .collect()
        };
        let boss = "people(boss_a,boss_b) -> people(a,b)";
        let lives_in = "people(region) -> regions(id)";
        assert_eq!(ends(&read[0].foreign_keys), [boss, lives_in]);
        assert_eq!(
            ends(&read[0].referenced_by),
            [
                boss,
                "visits(pa,pb) -> people(a,b)",
                "visits_2025(pa,qb) -> people(a,b)"
            ]
        );
        assert_eq!(
            ends(&read[1].foreign_keys),
            [
                "visits_2025(qa,qb) -> people_1(a,b)",
                "visits_2025(pa,qb) -> people(a,b)",
                "visits_2025(pa,pb) -> people(a,b)"
            ]
        );
        assert!(read[1].referenced_by.is_empty());
        assert_eq!(ends(&read[2].referenced_by), [lives_in]);
        assert!(read[3].foreign_keys.is_empty() && read[3].referenced_by.is_empty());

        assert_eq!(
            ends(&partition.foreign_keys),
            [
                "people_1(boss_a,boss_b) -> people(a,b)",
                "people_1(region) -> regions(id)"
            ]
        );
        assert_eq!(
            ends(&partition.referenced_by),
            [
                "people(boss_a,boss_b) -> people_1(a,b)",
                "visits(qa,qb) -> people_1(a,b)",
                "visits(pa,pb) -> people_1(a,b)",
                "visits_2025(pa,qb) -> people_1(a,b)"
            ]
        );
    }
}
