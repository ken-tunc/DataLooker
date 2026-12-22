use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::app::blanks::{self, Dialect, Filled, Values};
use crate::app::App;
use crate::db::connection;
use crate::db::template::{self, TemplateRecord};
use crate::drivers::QueryResult;
use crate::error::AppError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct QueryTemplate {
    pub id: String,
    pub name: String,
    pub sql: String,
    pub blanks: Blanks,
}

/// The names of a template's `@name` blanks. A template belongs to no
/// connection, and what is a blank depends on the driver that reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct Blanks {
    pub postgres: Vec<String>,
    pub bigquery: Vec<String>,
}

impl From<TemplateRecord> for QueryTemplate {
    fn from(record: TemplateRecord) -> Self {
        Self {
            blanks: Blanks {
                postgres: blanks::names(&record.sql, Dialect::Postgres),
                bigquery: blanks::names(&record.sql, Dialect::BigQuery),
            },
            id: record.id,
            name: record.name,
            sql: record.sql,
        }
    }
}

/// A template as one connection's driver reads it.
#[derive(Debug, PartialEq, Eq)]
pub struct AgentTemplate {
    pub name: String,
    pub sql: String,
    pub blanks: Vec<String>,
}

#[derive(Debug, Deserialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct SaveTemplateInput {
    /// Absent for a new template, present to update that one.
    pub id: Option<String>,
    pub name: String,
    pub sql: String,
}

impl App {
    pub async fn list_templates(&self) -> Result<Vec<QueryTemplate>, AppError> {
        let records = template::list(&self.pool).await?;
        Ok(records.into_iter().map(QueryTemplate::from).collect())
    }

    /// Writes the values into the template as the connection's driver reads
    /// them back. Nothing runs.
    pub async fn fill_template(
        &self,
        connection_id: &str,
        template_id: &str,
        values: &Values,
    ) -> Result<Filled, AppError> {
        let dialect = self.dialect(connection_id).await?;
        let template = template::find_by_id(&self.pool, template_id)
            .await?
            .ok_or_else(|| AppError::NotFound(template_id.into()))?;
        Ok(blanks::fill(&template.sql, dialect, values))
    }

    /// Every template: they belong to no connection, so none is closed to
    /// agents with one.
    pub async fn agent_templates(
        &self,
        connection_id: &str,
    ) -> Result<Vec<AgentTemplate>, AppError> {
        self.open_to_agents(connection_id).await?;
        let dialect = self.dialect(connection_id).await?;
        let records = template::list(&self.pool).await?;
        Ok(records
            .into_iter()
            .map(|record| AgentTemplate {
                blanks: blanks::names(&record.sql, dialect),
                name: record.name,
                sql: record.sql,
            })
            .collect())
    }

    /// Runs as any statement of an agent's does, read-only and logged. A value
    /// that is missing or fits no blank is refused rather than let through to
    /// the database, whose complaint would be about the statement.
    pub async fn run_agent_template(
        &self,
        connection_id: &str,
        name: &str,
        values: &Values,
    ) -> Result<QueryResult, AppError> {
        self.open_to_agents(connection_id).await?;
        let dialect = self.dialect(connection_id).await?;
        let template = template::find_by_name(&self.pool, name.trim())
            .await?
            .ok_or_else(|| AppError::NotFound(format!("no template is called {name}")))?;

        let filled = blanks::fill(&template.sql, dialect, values);
        let blanks = blanks::names(&template.sql, dialect);
        let complaints: Vec<String> = filled
            .invalid
            .iter()
            .map(|(name, complaint)| format!("@{name}: {complaint}"))
            .chain(
                values
                    .keys()
                    .filter(|name| !blanks.contains(name))
                    .map(|name| format!("@{name}: The template has no such blank")),
            )
            .collect();
        if !complaints.is_empty() {
            return Err(AppError::Validation(complaints.join("; ")));
        }
        self.run_agent_query(connection_id, &filled.sql).await
    }

    async fn dialect(&self, connection_id: &str) -> Result<Dialect, AppError> {
        let record = connection::find_by_id(&self.pool, connection_id)
            .await?
            .ok_or_else(|| AppError::NotFound(connection_id.into()))?;
        Ok(Dialect::from(&record.config))
    }

    /// Resolves to the template's id.
    pub async fn save_template(&self, input: SaveTemplateInput) -> Result<String, AppError> {
        let name = input.name.trim();
        if name.is_empty() {
            return Err(AppError::Validation("name is required".into()));
        }
        if input.sql.trim().is_empty() {
            return Err(AppError::Validation("SQL is required".into()));
        }
        match input.id {
            Some(id) => {
                if !template::update(&self.pool, &id, name, &input.sql).await? {
                    return Err(AppError::NotFound(id));
                }
                Ok(id)
            }
            None => {
                let id = uuid::Uuid::new_v4().to_string();
                template::insert(&self.pool, &id, name, &input.sql).await?;
                Ok(id)
            }
        }
    }

    pub async fn delete_template(&self, id: &str) -> Result<(), AppError> {
        if !template::delete(&self.pool, id).await? {
            return Err(AppError::NotFound(id.into()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::app;

    fn input(id: Option<&str>, name: &str, sql: &str) -> SaveTemplateInput {
        SaveTemplateInput {
            id: id.map(Into::into),
            name: name.into(),
            sql: sql.into(),
        }
    }

    #[tokio::test]
    async fn keeps_the_name_trimmed_and_the_sql_as_written() {
        let app = app().await;

        let id = app
            .save_template(input(None, "  Orders  ", "SELECT *\n  FROM orders\n"))
            .await
            .unwrap();

        assert_eq!(
            app.list_templates().await.unwrap(),
            [QueryTemplate {
                id,
                name: "Orders".into(),
                sql: "SELECT *\n  FROM orders\n".into(),
                blanks: Blanks {
                    postgres: vec![],
                    bigquery: vec![],
                },
            }]
        );
    }

    #[tokio::test]
    async fn refuses_a_blank_name_or_statement() {
        let app = app().await;

        for blank in [input(None, " ", "SELECT 1"), input(None, "Orders", "\n")] {
            let refused = app.save_template(blank).await.unwrap_err();
            assert!(matches!(refused, AppError::Validation(_)), "{refused}");
        }
        assert_eq!(app.list_templates().await.unwrap(), []);
    }

    #[tokio::test]
    async fn saving_under_an_id_changes_that_template() {
        let app = app().await;
        let id = app
            .save_template(input(None, "Orders", "SELECT 1"))
            .await
            .unwrap();

        let saved = app
            .save_template(input(Some(&id), "Orders", "SELECT 2"))
            .await
            .unwrap();

        assert_eq!(saved, id);
        let templates = app.list_templates().await.unwrap();
        assert_eq!(templates.len(), 1);
        assert_eq!(templates[0].sql, "SELECT 2");
    }

    #[tokio::test]
    async fn a_template_that_is_gone_is_not_found() {
        let app = app().await;

        let saved = app
            .save_template(input(Some("ghost"), "Orders", "SELECT 1"))
            .await
            .unwrap_err();
        assert!(matches!(saved, AppError::NotFound(_)), "{saved}");

        let deleted = app.delete_template("ghost").await.unwrap_err();
        assert!(matches!(deleted, AppError::NotFound(_)), "{deleted}");
    }

    use crate::app::blanks::{BlankValue, ValueType};
    use crate::app::tests::app_reaching_postgres;

    fn values(given: &[(&str, ValueType, &str)]) -> Values {
        given
            .iter()
            .map(|(name, kind, text)| {
                let value = BlankValue {
                    kind: *kind,
                    text: (*text).into(),
                };
                ((*name).to_string(), value)
            })
            .collect()
    }

    #[tokio::test]
    async fn names_the_blanks_as_each_driver_reads_them() {
        let app = app().await;
        app.save_template(input(None, "Orders", "# @a\nSELECT @b"))
            .await
            .unwrap();

        let templates = app.list_templates().await.unwrap();
        assert_eq!(templates[0].blanks.postgres, ["a", "b"]);
        assert_eq!(templates[0].blanks.bigquery, ["b"]);
    }

    #[tokio::test]
    async fn runs_a_template_for_an_agent_with_its_blanks_filled() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };
        app.save_template(input(None, "Greeting", "SELECT @who::text, @n + 1"))
            .await
            .unwrap();

        let result = app
            .run_agent_template(
                &id,
                "greeting",
                &values(&[
                    ("who", ValueType::Text, "it's me"),
                    ("n", ValueType::Number, "-3"),
                ]),
            )
            .await
            .unwrap();

        assert_eq!(result.rows, [[serde_json::json!("it's me"), (-2).into()]]);
        let log = app.query_history(&id).await.unwrap();
        assert_eq!(log[0].sql, "SELECT 'it''s me'::text, (-3) + 1");
        assert_eq!(log[0].source, crate::db::history::Source::Agent);
    }

    #[tokio::test]
    async fn a_template_that_writes_is_refused_to_an_agent() {
        let Some((app, id)) = app_reaching_postgres().await else {
            return;
        };
        app.save_template(input(None, "Make", "CREATE TABLE @t (id integer)"))
            .await
            .unwrap();

        let refused = app
            .run_agent_template(
                &id,
                "Make",
                &values(&[("t", ValueType::Raw, "template_was_here")]),
            )
            .await
            .unwrap_err();
        assert!(refused.to_string().contains("read-only"), "{refused}");
    }
}
