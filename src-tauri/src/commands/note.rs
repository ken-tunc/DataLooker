use std::sync::Arc;

use tauri::State;

use crate::app::notes::AddNoteInput;
use crate::app::App;
use crate::commands::{KeepNoteArgs, NoteArgs};
use crate::db::note::TableNote;
use crate::error::AppError;

#[tauri::command]
pub async fn list_notes(app: State<'_, Arc<App>>) -> Result<Vec<TableNote>, AppError> {
    app.list_notes().await
}

#[tauri::command]
pub async fn add_note(args: AddNoteInput, app: State<'_, Arc<App>>) -> Result<String, AppError> {
    app.add_note(args).await
}

#[tauri::command]
pub async fn keep_note(args: KeepNoteArgs, app: State<'_, Arc<App>>) -> Result<(), AppError> {
    app.keep_note(&args.note_id, &args.note).await
}

#[tauri::command]
pub async fn delete_note(args: NoteArgs, app: State<'_, Arc<App>>) -> Result<(), AppError> {
    app.delete_note(&args.note_id).await
}
