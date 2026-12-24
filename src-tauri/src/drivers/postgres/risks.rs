use pg_query::protobuf::{AlterTableType, RawStmt};
use pg_query::{Node, NodeEnum, NodeRef};

use crate::drivers::{Hazard, Risk};

/// What in `sql` is easy to regret, read from libpg_query's parse tree rather
/// than the text, so a word in a comment or a string is not mistaken for one.
/// A statement inside another — a `DELETE` in a `WITH`, an `EXPLAIN ANALYZE`
/// of one — counts, since it runs all the same; one a plain `EXPLAIN` only
/// plans does not.
///
/// On a `production` connection, a statement that writes and has nothing
/// worse to say is asked about too.
///
/// Text that does not parse has nothing to ask about: PostgreSQL parses the
/// whole of it before running any, and refuses it too.
pub fn risks(sql: &str, production: bool) -> Vec<Risk> {
    let Ok(parsed) = pg_query::parse(sql, pg_query::ParserOptions::DEFAULT) else {
        return Vec::new();
    };
    parsed
        .protobuf
        .stmts
        .iter()
        .flat_map(|raw| {
            let statement = text(sql, raw);
            let Some(node) = raw.stmt.as_ref().and_then(|stmt| stmt.node.as_ref()) else {
                return Vec::new();
            };
            if only_plans(node) {
                return Vec::new();
            }
            let node = prepared(node);
            let mut found: Vec<(Hazard, Vec<String>)> = node
                .nodes()
                .into_iter()
                .filter_map(|(node, ..)| hazard(node))
                .collect();
            if production && found.is_empty() && !reads(node) {
                found.push((Hazard::Write, written(node)));
            }
            found
                .into_iter()
                .map(|(hazard, targets)| Risk {
                    statement: statement.to_string(),
                    hazard,
                    targets,
                })
                .collect()
        })
        .collect()
}

/// Named rather than ruled out, so a statement this does not know — a `CALL`,
/// a `DO`, an `EXECUTE` — is taken to write. A function a `SELECT` calls may
/// write too, and is not asked about: this guards against slips, and a
/// statement that means to write says so.
fn reads(node: &NodeEnum) -> bool {
    let alone = match node {
        NodeEnum::SelectStmt(select) => select.into_clause.is_none(),
        NodeEnum::CopyStmt(copy) => !copy.is_from,
        NodeEnum::ExplainStmt(_)
        | NodeEnum::VariableShowStmt(_)
        | NodeEnum::VariableSetStmt(_)
        | NodeEnum::TransactionStmt(_)
        | NodeEnum::DeclareCursorStmt(_)
        | NodeEnum::FetchStmt(_)
        | NodeEnum::ClosePortalStmt(_)
        | NodeEnum::ListenStmt(_)
        | NodeEnum::UnlistenStmt(_) => true,
        _ => false,
    };
    alone && (only_plans(node) || !node.nodes().into_iter().any(|(node, ..)| writes(node)))
}

/// What writes from inside a statement that otherwise reads: a `WITH` or an
/// `EXPLAIN ANALYZE`.
fn writes(node: NodeRef<'_>) -> bool {
    match node {
        NodeRef::InsertStmt(_)
        | NodeRef::UpdateStmt(_)
        | NodeRef::DeleteStmt(_)
        | NodeRef::MergeStmt(_)
        | NodeRef::CreateTableAsStmt(_) => true,
        NodeRef::SelectStmt(select) => select.into_clause.is_some(),
        _ => false,
    }
}

/// The tables a write names, each once; none for a write that names none.
fn written(node: &NodeEnum) -> Vec<String> {
    let mut tables: Vec<String> = Vec::new();
    for (node, ..) in node.nodes() {
        let table = match node {
            NodeRef::InsertStmt(insert) => insert.relation.as_ref(),
            NodeRef::UpdateStmt(update) => update.relation.as_ref(),
            NodeRef::DeleteStmt(delete) => delete.relation.as_ref(),
            NodeRef::MergeStmt(merge) => merge.relation.as_ref(),
            NodeRef::CreateStmt(create) => create.relation.as_ref(),
            NodeRef::AlterTableStmt(alter) => alter.relation.as_ref(),
            NodeRef::CreateTableAsStmt(create) => {
                create.into.as_ref().and_then(|into| into.rel.as_ref())
            }
            NodeRef::SelectStmt(select) => select
                .into_clause
                .as_ref()
                .and_then(|into| into.rel.as_ref()),
            NodeRef::CopyStmt(copy) if copy.is_from => copy.relation.as_ref(),
            _ => None,
        };
        if let Some(table) = table.map(relation) {
            if !tables.contains(&table) {
                tables.push(table);
            }
        }
    }
    tables
}

fn hazard(node: NodeRef<'_>) -> Option<(Hazard, Vec<String>)> {
    match node {
        // A prepared statement, or a block's code, is not in the text to read.
        NodeRef::ExecuteStmt(_) | NodeRef::DoStmt(_) => Some((Hazard::Dynamic, Vec::new())),
        NodeRef::DeleteStmt(delete) if delete.where_clause.is_none() => Some((
            Hazard::DeleteWithoutWhere,
            delete.relation.iter().map(relation).collect(),
        )),
        NodeRef::UpdateStmt(update) if update.where_clause.is_none() => Some((
            Hazard::UpdateWithoutWhere,
            update.relation.iter().map(relation).collect(),
        )),
        NodeRef::TruncateStmt(truncate) => Some((
            Hazard::Truncate,
            truncate.relations.iter().filter_map(named).collect(),
        )),
        NodeRef::DropStmt(drop) => Some((
            Hazard::Drop,
            drop.objects.iter().filter_map(named).collect(),
        )),
        NodeRef::DropdbStmt(drop) => Some((Hazard::Drop, vec![drop.dbname.clone()])),
        NodeRef::AlterTableStmt(alter) => {
            let table = alter.relation.as_ref().map(relation);
            let columns: Vec<String> = alter
                .cmds
                .iter()
                .filter_map(|cmd| match cmd.node.as_ref()? {
                    NodeEnum::AlterTableCmd(cmd)
                        if cmd.subtype == AlterTableType::AtDropColumn as i32 =>
                    {
                        Some(match &table {
                            Some(table) => format!("{table}.{}", cmd.name),
                            None => cmd.name.clone(),
                        })
                    }
                    _ => None,
                })
                .collect();
            (!columns.is_empty()).then_some((Hazard::DropColumn, columns))
        }
        _ => None,
    }
}

/// What a `PREPARE` will run, asked about where it is written: the
/// `EXECUTE` that runs it names it only.
fn prepared(node: &NodeEnum) -> &NodeEnum {
    match node {
        NodeEnum::PrepareStmt(prepare) => prepare
            .query
            .as_ref()
            .and_then(|query| query.node.as_ref())
            .unwrap_or(node),
        _ => node,
    }
}

/// An `EXPLAIN` without `ANALYZE`, which plans its statement without running it.
fn only_plans(node: &NodeEnum) -> bool {
    let NodeEnum::ExplainStmt(explain) = node else {
        return false;
    };
    !explain
        .options
        .iter()
        .any(|option| match option.node.as_ref() {
            Some(NodeEnum::DefElem(option)) if option.defname == "analyze" => {
                match option.arg.as_ref().and_then(|arg| arg.node.as_ref()) {
                    None => true,
                    Some(NodeEnum::Boolean(on)) => on.boolval,
                    Some(NodeEnum::String(word)) => !matches!(word.sval.as_str(), "false" | "off"),
                    Some(NodeEnum::Integer(number)) => number.ival != 0,
                    Some(_) => true,
                }
            }
            _ => false,
        })
}

/// `stmt_len` is 0 for a statement that runs to the end of the text.
fn text<'a>(sql: &'a str, raw: &RawStmt) -> &'a str {
    let start = usize::try_from(raw.stmt_location).unwrap_or(0);
    let end = match usize::try_from(raw.stmt_len) {
        Ok(0) | Err(_) => sql.len(),
        Ok(len) => start + len,
    };
    sql.get(start..end).unwrap_or(sql).trim()
}

fn relation(range: &pg_query::protobuf::RangeVar) -> String {
    if range.schemaname.is_empty() {
        range.relname.clone()
    } else {
        format!("{}.{}", range.schemaname, range.relname)
    }
}

/// A dropped table is a list of name parts, a dropped schema one name, and a
/// truncated table a `RangeVar`. What is named otherwise — a function by its
/// arguments — is left for the statement to show.
fn named(node: &Node) -> Option<String> {
    match node.node.as_ref()? {
        NodeEnum::RangeVar(range) => Some(relation(range)),
        NodeEnum::String(name) => Some(name.sval.clone()),
        NodeEnum::List(list) => {
            let parts: Option<Vec<&str>> = list
                .items
                .iter()
                .map(|item| match item.node.as_ref()? {
                    NodeEnum::String(name) => Some(name.sval.as_str()),
                    _ => None,
                })
                .collect();
            parts.map(|parts| parts.join("."))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hazards(sql: &str) -> Vec<(Hazard, Vec<String>)> {
        risks(sql, false)
            .into_iter()
            .map(|risk| (risk.hazard, risk.targets))
            .collect()
    }

    fn one(hazard: Hazard, targets: &[&str]) -> Vec<(Hazard, Vec<String>)> {
        vec![(hazard, targets.iter().map(ToString::to_string).collect())]
    }

    #[test]
    fn a_delete_without_a_where_is_a_risk() {
        assert_eq!(
            hazards("DELETE FROM public.users"),
            one(Hazard::DeleteWithoutWhere, &["public.users"])
        );
    }

    #[test]
    fn an_update_without_a_where_is_a_risk() {
        assert_eq!(
            hazards("UPDATE users SET name = 'x'"),
            one(Hazard::UpdateWithoutWhere, &["users"])
        );
    }

    #[test]
    fn a_delete_or_update_with_a_where_is_not() {
        assert!(hazards("DELETE FROM users WHERE id = 1").is_empty());
        assert!(hazards("UPDATE users SET name = 'x' WHERE true").is_empty());
    }

    #[test]
    fn where_in_a_comment_or_a_string_does_not_count() {
        assert_eq!(
            hazards("DELETE FROM users -- WHERE id = 1"),
            one(Hazard::DeleteWithoutWhere, &["users"])
        );
        assert_eq!(
            hazards("UPDATE users SET note = 'WHERE id = 1'"),
            one(Hazard::UpdateWithoutWhere, &["users"])
        );
    }

    #[test]
    fn a_delete_inside_a_with_or_an_explain_analyze_counts() {
        assert_eq!(
            hazards("WITH gone AS (DELETE FROM users RETURNING *) SELECT count(*) FROM gone"),
            one(Hazard::DeleteWithoutWhere, &["users"])
        );
        assert_eq!(
            hazards("EXPLAIN ANALYZE DELETE FROM users"),
            one(Hazard::DeleteWithoutWhere, &["users"])
        );
        assert_eq!(
            hazards("EXPLAIN (ANALYZE, BUFFERS) DELETE FROM users"),
            one(Hazard::DeleteWithoutWhere, &["users"])
        );
    }

    #[test]
    fn a_statement_an_explain_only_plans_is_not_run() {
        assert!(hazards("EXPLAIN DELETE FROM users").is_empty());
        assert!(hazards("EXPLAIN (ANALYZE false) DELETE FROM users").is_empty());
        assert!(hazards("EXPLAIN (ANALYZE off) DELETE FROM users").is_empty());
        assert!(hazards("EXPLAIN (ANALYZE 0) DELETE FROM users").is_empty());
        assert!(hazards("EXPLAIN (COSTS off, VERBOSE) DELETE FROM users").is_empty());
    }

    #[test]
    fn drop_and_truncate_name_what_they_remove() {
        assert_eq!(
            hazards("DROP TABLE public.users, orders"),
            one(Hazard::Drop, &["public.users", "orders"])
        );
        assert_eq!(hazards("DROP SCHEMA sales"), one(Hazard::Drop, &["sales"]));
        assert_eq!(hazards("DROP DATABASE shop"), one(Hazard::Drop, &["shop"]));
        assert_eq!(
            hazards("TRUNCATE users, public.orders"),
            one(Hazard::Truncate, &["users", "public.orders"])
        );
    }

    #[test]
    fn dropping_a_column_names_it_with_its_table() {
        assert_eq!(
            hazards("ALTER TABLE users ADD COLUMN age int, DROP COLUMN email"),
            one(Hazard::DropColumn, &["users.email"])
        );
        assert!(hazards("ALTER TABLE users ADD COLUMN age int").is_empty());
    }

    #[test]
    fn what_a_prepare_will_run_is_asked_about_where_it_is_written() {
        assert_eq!(
            hazards("PREPARE purge AS DELETE FROM users"),
            one(Hazard::DeleteWithoutWhere, &["users"])
        );
        assert!(hazards("PREPARE find AS SELECT * FROM users WHERE id = $1").is_empty());
    }

    #[test]
    fn sql_this_cannot_read_asks() {
        assert_eq!(hazards("EXECUTE purge"), one(Hazard::Dynamic, &[]));
        assert_eq!(
            hazards("EXPLAIN ANALYZE EXECUTE purge"),
            one(Hazard::Dynamic, &[])
        );
        assert_eq!(
            hazards("DO $$ BEGIN EXECUTE 'DROP TABLE users'; END $$"),
            one(Hazard::Dynamic, &[])
        );
        assert!(hazards("EXPLAIN EXECUTE purge").is_empty());
    }

    #[test]
    fn each_statement_is_checked_and_named_on_its_own() {
        let found = risks("SELECT 1;\nDELETE FROM users;\nTRUNCATE orders", false);

        let statements: Vec<&str> = found.iter().map(|risk| risk.statement.as_str()).collect();
        assert_eq!(statements, ["DELETE FROM users", "TRUNCATE orders"]);
    }

    #[test]
    fn reading_and_text_that_does_not_parse_ask_nothing() {
        assert!(hazards("SELECT * FROM users").is_empty());
        assert!(hazards("INSERT INTO users VALUES (1)").is_empty());
        assert!(hazards("DELETE FROM").is_empty());
        assert!(hazards("").is_empty());
    }

    fn on_production(sql: &str) -> Vec<(Hazard, Vec<String>)> {
        risks(sql, true)
            .into_iter()
            .map(|risk| (risk.hazard, risk.targets))
            .collect()
    }

    #[test]
    fn on_production_every_write_asks_and_names_its_tables() {
        assert_eq!(
            on_production("INSERT INTO public.users VALUES (1)"),
            one(Hazard::Write, &["public.users"])
        );
        assert_eq!(
            on_production("UPDATE users SET name = 'x' WHERE id = 1"),
            one(Hazard::Write, &["users"])
        );
        assert_eq!(
            on_production(
                "WITH moved AS (INSERT INTO archive SELECT 1 RETURNING *) SELECT * FROM moved"
            ),
            one(Hazard::Write, &["archive"])
        );
        assert_eq!(
            on_production("SELECT * INTO copy FROM users"),
            one(Hazard::Write, &["copy"])
        );
        assert_eq!(
            on_production("CREATE TABLE t (id int)"),
            one(Hazard::Write, &["t"])
        );
        assert_eq!(
            on_production("DELETE FROM users WHERE id = 1"),
            one(Hazard::Write, &["users"])
        );
        assert_eq!(
            on_production(
                "MERGE INTO users USING staged ON users.id = staged.id \
                 WHEN MATCHED THEN UPDATE SET name = staged.name"
            ),
            one(Hazard::Write, &["users"])
        );
        assert_eq!(
            on_production("ALTER TABLE users ADD COLUMN age int"),
            one(Hazard::Write, &["users"])
        );
        assert_eq!(
            on_production("COPY users FROM STDIN"),
            one(Hazard::Write, &["users"])
        );
        assert_eq!(
            on_production(
                "COPY (WITH gone AS (DELETE FROM old WHERE id = 1 RETURNING *) \
                 SELECT * FROM gone) TO STDOUT"
            ),
            one(Hazard::Write, &["old"])
        );
        assert_eq!(on_production("CALL refresh()"), one(Hazard::Write, &[]));
        assert_eq!(
            on_production("EXPLAIN ANALYZE SELECT * INTO copy FROM users"),
            one(Hazard::Write, &["copy"])
        );
        assert_eq!(
            on_production("EXPLAIN ANALYZE CREATE TABLE t AS SELECT 1"),
            one(Hazard::Write, &["t"])
        );
    }

    #[test]
    fn on_production_what_only_reads_asks_nothing() {
        for sql in [
            "SELECT * FROM users",
            "SELECT * FROM users FOR UPDATE",
            "SHOW search_path",
            "SET search_path = sales",
            "BEGIN",
            "COMMIT",
            "COPY users TO STDOUT",
            "EXPLAIN INSERT INTO users VALUES (1)",
            "EXPLAIN ANALYZE SELECT 1",
        ] {
            assert!(on_production(sql).is_empty(), "{sql} asked");
        }
    }

    #[test]
    fn on_production_a_prepare_asks_as_what_it_will_run_does() {
        assert_eq!(
            on_production("PREPARE add AS INSERT INTO users VALUES ($1)"),
            one(Hazard::Write, &["users"])
        );
        assert!(on_production("PREPARE find AS SELECT * FROM users").is_empty());
    }

    #[test]
    fn on_production_an_analyzed_execute_asks_since_it_may_write() {
        assert_eq!(
            on_production("EXPLAIN ANALYZE EXECUTE purge"),
            one(Hazard::Dynamic, &[])
        );
    }

    #[test]
    fn on_production_a_worse_hazard_is_asked_about_instead() {
        assert_eq!(
            on_production("DELETE FROM users"),
            one(Hazard::DeleteWithoutWhere, &["users"])
        );
    }
}
