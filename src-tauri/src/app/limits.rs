//! What agents are held to on a connection open to them: columns whose values
//! they are not given, and how much of BigQuery they may scan in a day.

use crate::app::sharing::{CellsSource, SharedCells};
use crate::app::App;
use crate::db::connection;
use crate::db::limits::{self, HiddenColumn};
use crate::drivers::session::Whose;
use crate::drivers::Scan;
use crate::error::AppError;

impl App {
    pub async fn hidden_columns(&self, connection_id: &str) -> Result<Vec<HiddenColumn>, AppError> {
        limits::hidden(&self.pool, connection_id).await
    }

    pub async fn hide_column(
        &self,
        connection_id: &str,
        column: &HiddenColumn,
    ) -> Result<(), AppError> {
        limits::hide(&self.pool, connection_id, column).await?;
        // It may hold the column's values.
        self.stop_sharing_from(connection_id);
        Ok(())
    }

    pub async fn unhide_column(
        &self,
        connection_id: &str,
        column: &HiddenColumn,
    ) -> Result<(), AppError> {
        limits::unhide(&self.pool, connection_id, column).await
    }

    /// Refuses cells of a column hidden from agents, under whatever name the
    /// reader's statement gave it. Refused rather than left out, as a closed
    /// connection is: the reader should know what they were about to give.
    pub(super) async fn refuse_hidden(
        &self,
        cells: &SharedCells,
        hidden: &[HiddenColumn],
    ) -> Result<(), AppError> {
        if hidden.is_empty() {
            return Ok(());
        }
        let id = &cells.connection_id;
        let (all, visible) = self
            .within(id, Whose::Agent, async {
                let session = self.session_for(id, Whose::Agent).await?;
                match &cells.source {
                    CellsSource::Statement { sql } => session.returned(sql, hidden).await,
                    CellsSource::Table { schema, table, .. } => {
                        session.returned_by_table(schema, table, hidden).await
                    }
                }
            })
            .await
            .map_err(|e| {
                AppError::Conflict(format!(
                    "some columns of this connection are hidden from agents, and whether these \
                     cells hold one cannot be told: {e}"
                ))
            })?;
        let mut kept_back: Vec<&str> = cells
            .columns
            .iter()
            .map(|column| column.name.as_str())
            .filter(|name| !surely_visible(name, &all, &visible))
            .collect();
        kept_back.dedup();
        if kept_back.is_empty() {
            return Ok(());
        }
        Err(AppError::Conflict(format!(
            "hidden from agents: {}; leave it out of the selection, or show it to agents again \
             in the schema tree",
            kept_back.join(", ")
        )))
    }

    /// Counts what a statement will scan towards today's, or refuses it before
    /// it runs. By the estimate: what is billed is known only afterwards, and
    /// not at all for a statement given up on.
    pub(super) async fn take_scan(&self, connection_id: &str, scan: Scan) -> Result<(), AppError> {
        let limit = self.scan_limit(connection_id).await?;
        if limit.is_some() && !scan.at_most {
            return Err(AppError::Conflict(
                "BigQuery cannot say beforehand how much this statement scans, and the reader \
                 limits what agents scan in a day"
                    .into(),
            ));
        }
        let bytes = i64::try_from(scan.bytes).unwrap_or(i64::MAX);
        if limits::take(&self.pool, connection_id, bytes, limit).await? {
            return Ok(());
        }
        let left = self.scan_left(connection_id).await?.unwrap_or_default();
        Err(AppError::Conflict(format!(
            "this statement would scan {bytes} bytes, and {left} are left of what the reader lets \
             agents scan today; read fewer columns or partitions, or hand it to the reader with \
             open_in_editor"
        )))
    }

    /// In bytes, or `None` where there is no limit.
    pub async fn scan_left(&self, connection_id: &str) -> Result<Option<u64>, AppError> {
        let Some(limit) = self.scan_limit(connection_id).await? else {
            return Ok(None);
        };
        let scanned = limits::scanned_today(&self.pool, connection_id).await?;
        Ok(Some(u64::try_from(limit - scanned).unwrap_or_default()))
    }

    async fn scan_limit(&self, connection_id: &str) -> Result<Option<i64>, AppError> {
        Ok(connection::find_by_id(&self.pool, connection_id)
            .await?
            .and_then(|record| record.agent_scan_limit))
    }
}

/// `SELECT *` drops a hidden column without a word, so one is noticed by there
/// being fewer of its name. Two of a name are not told apart.
fn surely_visible(name: &str, all: &[String], visible: &[String]) -> bool {
    let count = |names: &[String]| names.iter().filter(|other| *other == name).count();
    count(all) > 0 && count(all) == count(visible)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::agent_queries::ROWS;
    use crate::app::tests::{app, app_reaching_postgres};
    use crate::drivers::QueryColumn;

    #[test]
    fn a_name_with_fewer_columns_than_it_had_is_hidden() {
        let names = |names: &[&str]| names.iter().map(ToString::to_string).collect::<Vec<_>>();
        let all = names(&["id", "email", "email"]);

        assert!(surely_visible("id", &all, &names(&["id", "email"])));
        assert!(!surely_visible("email", &all, &names(&["id", "email"])));
        assert!(!surely_visible("other", &all, &all));
    }

    fn column(schema: &str, column: &str) -> HiddenColumn {
        HiddenColumn {
            schema: schema.into(),
            table: "people".into(),
            column: column.into(),
        }
    }

    async fn limited(limit: Option<i64>) -> (App, String) {
        let app = app().await;
        let id = app
            .save_connection(crate::app::connections::SaveConnectionInput {
                id: None,
                label: "Warehouse".into(),
                config: connection::DriverConfig::BigQuery {
                    project_id: "analytics".into(),
                    location: "US".into(),
                    credentials: Default::default(),
                },
                secret: None,
                command: None,
                command_while_selected: false,
                production: false,
                open_to_agents: true,
                agent_scan_limit: limit,
                time_zone: None,
            })
            .await
            .unwrap();
        (app, id)
    }

    #[tokio::test]
    async fn a_statement_past_the_day_s_limit_is_refused_with_what_is_left() {
        let (app, id) = limited(Some(1_000)).await;
        let scan = |bytes| Scan {
            bytes,
            at_most: true,
        };

        app.take_scan(&id, scan(700)).await.unwrap();
        let refusal = app.take_scan(&id, scan(301)).await.unwrap_err().to_string();
        assert!(refusal.contains("300 are left"), "{refusal}");
        assert_eq!(app.scan_left(&id).await.unwrap(), Some(300));

        let unknown = Scan {
            bytes: 0,
            at_most: false,
        };
        assert!(app.take_scan(&id, unknown).await.is_err());
    }

    #[tokio::test]
    async fn nothing_is_refused_without_a_limit() {
        let (app, id) = limited(None).await;
        let scan = Scan {
            bytes: u64::MAX,
            at_most: false,
        };

        app.take_scan(&id, scan).await.unwrap();
        assert_eq!(app.scan_left(&id).await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_column_hidden_while_a_statement_runs_is_not_in_its_answer() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };
        let schema = format!("limits_{}", uuid::Uuid::new_v4().simple());
        for sql in [
            format!("CREATE SCHEMA {schema}"),
            format!("CREATE TABLE {schema}.people AS SELECT 'ada@example.com' AS email"),
        ] {
            app.execute_query(&id, &sql, "making").await.unwrap();
        }

        let sql = format!("SELECT email, pg_sleep(1)::text FROM {schema}.people");
        let (read, ()) = tokio::join!(app.run_agent_query(&id, &sql), async {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            app.hide_column(&id, &column(&schema, "email"))
                .await
                .unwrap();
        });
        let gone = format!("DROP SCHEMA {schema} CASCADE");
        app.execute_query(&id, &gone, "dropping").await.unwrap();

        assert!(matches!(read, Err(AppError::Conflict(_))), "{read:?}");
    }

    #[tokio::test]
    async fn an_agent_and_what_is_shared_with_it_go_without_a_hidden_column() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };
        let schema = format!("limits_{}", uuid::Uuid::new_v4().simple());
        for sql in [
            format!("CREATE SCHEMA {schema}"),
            format!("CREATE TABLE {schema}.people AS SELECT 1 AS id, 'ada@example.com' AS email"),
        ] {
            app.execute_query(&id, &sql, "making").await.unwrap();
        }
        app.hide_column(&id, &column(&schema, "email"))
            .await
            .unwrap();

        let sql = format!("SELECT * FROM {schema}.people");
        let read = app.run_agent_query(&id, &sql).await.unwrap();
        assert_eq!(read.columns.len(), 1);
        assert!(read.rows.len() <= ROWS);
        for (name, template) in [
            ("Everyone", &sql),
            ("Addresses", &sql.replace('*', "email")),
        ] {
            app.save_template(crate::app::templates::SaveTemplateInput {
                id: None,
                name: name.into(),
                sql: template.clone(),
            })
            .await
            .unwrap();
        }
        let none = Default::default();
        let read = app.run_agent_template(&id, "Everyone", &none).await;
        assert_eq!(read.unwrap().columns.len(), 1);
        let read = app.run_agent_template(&id, "Addresses", &none).await;
        assert!(matches!(read, Err(AppError::Conflict(_))), "{read:?}");
        assert!(app
            .explain_agent_query(&id, &format!("{sql} WHERE email = 'a'"), false)
            .await
            .is_err());
        let described = app.describe_table(&id, &schema, "people").await.unwrap();
        assert_eq!(described.hidden, ["email"]);

        let share = async |source: CellsSource, name: &str| {
            let cells = SharedCells {
                connection_id: id.clone(),
                source,
                columns: vec![QueryColumn {
                    name: name.into(),
                    type_name: "TEXT".into(),
                    instant: false,
                }],
                rows: vec![vec!["ada@example.com".into()]],
                unsaved: false,
            };
            app.refuse_hidden(&cells, &app.hidden_columns(&id).await.unwrap())
                .await
        };
        let statement = |sql: String| CellsSource::Statement { sql };
        let table = || CellsSource::Table {
            schema: schema.clone(),
            table: "people".into(),
            as_of: None,
        };
        assert!(share(table(), "id").await.is_ok());
        assert!(share(table(), "email").await.is_err());
        assert!(share(statement(sql.clone()), "id").await.is_ok());
        assert!(share(statement(sql), "email").await.is_err());
        let renamed = format!("SELECT email AS id FROM {schema}.people");
        assert!(share(statement(renamed), "id").await.is_err());

        // The reader's own statements may have values written in them.
        let said = app.agent_query_history(&id, 100).await.unwrap();
        assert!(said.iter().all(|entry| !entry.sql.starts_with("CREATE")));
        assert!(!said.is_empty());

        app.unhide_column(&id, &column(&schema, "email"))
            .await
            .unwrap();
        let said = app.agent_query_history(&id, 100).await.unwrap();
        assert!(said.iter().any(|entry| entry.sql.starts_with("CREATE")));

        let gone = format!("DROP SCHEMA {schema} CASCADE");
        app.execute_query(&id, &gone, "dropping").await.unwrap();
    }
}
