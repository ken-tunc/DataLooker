//! What the reader knows about a table that its schema does not say: that
//! `status = 9` means a customer left, that a total is before tax. Agents
//! suggest notes and are given the ones the reader kept, so what one of them
//! misread, or was told by the data itself, does not become what the next one
//! believes.

use serde::Deserialize;
use tokio::sync::broadcast;
use ts_rs::TS;

use crate::app::App;
use crate::db::note::{self, TableNote};
use crate::drivers::session::Whose;
use crate::error::AppError;

/// An agent is handed every note of a table it asks about, so each is a fact
/// or two rather than a page. In characters.
const LONGEST: usize = 500;

/// The reader judges each by hand, so an agent that loops is stopped before
/// the list is too long to read.
const WAITING: u32 = 20;

/// A note the reader writes themselves.
#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct AddNoteInput {
    pub connection_id: String,
    pub schema: String,
    pub table: String,
    /// Absent for a note about the whole table.
    pub column: Option<String>,
    pub note: String,
}

pub struct SuggestedNote<'a> {
    pub connection_id: &'a str,
    pub schema: &'a str,
    pub table: &'a str,
    pub column: Option<&'a str>,
    pub note: &'a str,
    pub reason: &'a str,
}

impl App {
    /// Every connection's, suggestions included.
    pub async fn list_notes(&self) -> Result<Vec<TableNote>, AppError> {
        note::list(&self.pool).await
    }

    /// Resolves to the note's id. Approved as it is written: it is the
    /// reader's own.
    pub async fn add_note(&self, input: AddNoteInput) -> Result<String, AppError> {
        let id = uuid::Uuid::new_v4().to_string();
        let written = TableNote {
            id: id.clone(),
            connection_id: input.connection_id,
            schema: input.schema,
            table: input.table,
            column: input.column,
            note: worded(&input.note, "a note")?,
            reason: None,
            approved: true,
        };
        note::insert(&self.pool, &written, WAITING).await?;
        Ok(id)
    }

    /// Approves a suggestion, or rewords a note already kept. The wording is
    /// the caller's to give, so what is approved is what the reader was shown.
    pub async fn keep_note(&self, id: &str, text: &str) -> Result<(), AppError> {
        if !note::keep(&self.pool, id, &worded(text, "a note")?).await? {
            return Err(AppError::NotFound(id.into()));
        }
        Ok(())
    }

    pub async fn delete_note(&self, id: &str) -> Result<(), AppError> {
        if !note::delete(&self.pool, id).await? {
            return Err(AppError::NotFound(id.into()));
        }
        Ok(())
    }

    /// Kept apart from what agents are given until the reader approves it.
    pub async fn suggest_note(&self, suggested: SuggestedNote<'_>) -> Result<(), AppError> {
        let SuggestedNote {
            connection_id,
            schema,
            table,
            column,
            note,
            reason,
        } = suggested;
        self.open_to_agents(connection_id).await?;
        let note = worded(note, "a note")?;
        let reason = worded(reason, "a reason")?;

        // A name that is not there would be approved and then never read:
        // notes are found by the table's exact name.
        let columns = self
            .within(connection_id, Whose::Agent, async {
                self.session_for(connection_id, Whose::Agent)
                    .await?
                    .columns(schema, table)
                    .await
            })
            .await?;
        if columns.is_empty() {
            return Err(AppError::NotFound(format!("{schema}.{table}")));
        }
        if let Some(column) = column {
            if !columns.iter().any(|held| held.name == column) {
                return Err(AppError::NotFound(format!(
                    "{schema}.{table} has no column {column}; name one as describe_table does"
                )));
            }
        }
        // The reader may have closed the connection while it was read.
        self.open_to_agents(connection_id).await?;

        let suggestion = TableNote {
            id: uuid::Uuid::new_v4().to_string(),
            connection_id: connection_id.to_string(),
            schema: schema.to_string(),
            table: table.to_string(),
            column: column.map(str::to_string),
            note,
            reason: Some(reason),
            approved: false,
        };
        if !note::insert(&self.pool, &suggestion, WAITING).await? {
            return Err(AppError::Conflict(format!(
                "{WAITING} suggestions already wait on this connection; \
                 ask the reader to go through them before suggesting another"
            )));
        }
        // With no window listening it still waits there for the next one.
        let _ = self.suggestions.send(suggestion);
        Ok(())
    }

    pub fn suggestions(&self) -> broadcast::Receiver<TableNote> {
        self.suggestions.subscribe()
    }
}

/// `text` without the space around it, unless there is nothing else or too
/// much.
fn worded(text: &str, what: &str) -> Result<String, AppError> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > LONGEST {
        return Err(AppError::Validation(format!(
            "{what} is needed, of at most {LONGEST} characters"
        )));
    }
    Ok(text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::connections::SaveConnectionInput;
    use crate::app::tests::app;
    use crate::db::connection::DriverConfig;

    async fn app_with_connection() -> (App, String) {
        let app = app().await;
        let id = app
            .save_connection(SaveConnectionInput {
                id: None,
                label: "Shop".into(),
                config: DriverConfig::Postgres {
                    host: "localhost".into(),
                    // Nothing listens there.
                    port: 1,
                    database: "shop".into(),
                    username: "reader".into(),
                },
                secret: Some("opensesame".into()),
                command: None,
                command_while_selected: false,
                production: false,
                open_to_agents: true,
                time_zone: None,
            })
            .await
            .unwrap();
        (app, id)
    }

    fn input(connection_id: &str, column: Option<&str>, note: &str) -> AddNoteInput {
        AddNoteInput {
            connection_id: connection_id.into(),
            schema: "public".into(),
            table: "customers".into(),
            column: column.map(Into::into),
            note: note.into(),
        }
    }

    fn suggestion(connection_id: &str, note: &str) -> TableNote {
        TableNote {
            id: uuid::Uuid::new_v4().to_string(),
            connection_id: connection_id.into(),
            schema: "public".into(),
            table: "customers".into(),
            column: Some("status".into()),
            note: note.into(),
            reason: Some("every row with it has left_at".into()),
            approved: false,
        }
    }

    async fn given(app: &App, connection_id: &str) -> Vec<String> {
        note::approved(&app.pool, connection_id, "public", "customers")
            .await
            .unwrap()
            .into_iter()
            .map(|note| note.note)
            .collect()
    }

    #[tokio::test]
    async fn a_suggestion_is_given_to_agents_only_once_kept_and_as_kept() {
        let (app, id) = app_with_connection().await;
        let waiting = suggestion(&id, "9 means gone");
        assert!(note::insert(&app.pool, &waiting, WAITING).await.unwrap());

        assert!(given(&app, &id).await.is_empty());
        assert_eq!(
            app.list_notes().await.unwrap(),
            std::slice::from_ref(&waiting)
        );

        app.keep_note(&waiting.id, " 9 means the customer left ")
            .await
            .unwrap();

        assert_eq!(given(&app, &id).await, ["9 means the customer left"]);
        let kept = app.list_notes().await.unwrap().remove(0);
        assert!(kept.approved);
        assert_eq!(kept.reason, waiting.reason);
    }

    #[tokio::test]
    async fn the_reader_s_own_note_needs_no_approval() {
        let (app, id) = app_with_connection().await;

        app.add_note(input(&id, None, "One row per household\n"))
            .await
            .unwrap();

        assert_eq!(given(&app, &id).await, ["One row per household"]);
    }

    #[tokio::test]
    async fn refuses_a_note_that_says_nothing_too_much_or_the_same_again() {
        let (app, id) = app_with_connection().await;

        for text in ["  ".to_string(), "x".repeat(LONGEST + 1)] {
            let refused = app.add_note(input(&id, None, &text)).await.unwrap_err();
            assert!(matches!(refused, AppError::Validation(_)), "{refused}");
        }

        for column in [None, Some("status")] {
            app.add_note(input(&id, column, "Before tax"))
                .await
                .unwrap();
            let refused = app
                .add_note(input(&id, column, "Before tax"))
                .await
                .unwrap_err();
            assert!(matches!(refused, AppError::Conflict(_)), "{refused}");
        }
    }

    #[tokio::test]
    async fn only_suggestions_are_held_to_a_number_waiting() {
        let (app, id) = app_with_connection().await;
        for n in 0..WAITING {
            let waiting = suggestion(&id, &format!("suggestion {n}"));
            assert!(note::insert(&app.pool, &waiting, WAITING).await.unwrap());
        }

        let one_more = suggestion(&id, "one more");
        assert!(!note::insert(&app.pool, &one_more, WAITING).await.unwrap());
        app.add_note(input(&id, None, "The reader's own"))
            .await
            .unwrap();

        let first = app.list_notes().await.unwrap().remove(0);
        app.delete_note(&first.id).await.unwrap();
        assert!(note::insert(&app.pool, &one_more, WAITING).await.unwrap());
    }

    #[tokio::test]
    async fn notes_go_with_their_connection() {
        let (app, id) = app_with_connection().await;
        app.add_note(input(&id, None, "Before tax")).await.unwrap();

        app.delete_connection(&id).await.unwrap();

        assert_eq!(app.list_notes().await.unwrap(), []);
        let refused = app
            .add_note(input(&id, None, "Before tax"))
            .await
            .unwrap_err();
        assert!(matches!(refused, AppError::NotFound(_)), "{refused}");
    }

    #[tokio::test]
    async fn a_note_that_is_gone_is_not_found() {
        let app = app().await;

        let kept = app.keep_note("ghost", "Before tax").await.unwrap_err();
        assert!(matches!(kept, AppError::NotFound(_)), "{kept}");
        let deleted = app.delete_note("ghost").await.unwrap_err();
        assert!(matches!(deleted, AppError::NotFound(_)), "{deleted}");
    }
}
