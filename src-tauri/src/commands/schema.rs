use std::sync::Arc;

use tauri::State;

use crate::app::App;
use crate::commands::{ConnectionArgs, HiddenTablesArgs, RoutineArgs, SchemaArgs, TableArgs};
use crate::drivers::session::Whose;
use crate::drivers::{Column, Index, SchemaDiagram, SchemaTree, TableDefinition, TableKeys};
use crate::error::AppError;

#[tauri::command]
pub async fn schema_tree(
    args: ConnectionArgs,
    app: State<'_, Arc<App>>,
) -> Result<SchemaTree, AppError> {
    app.schema_tree(&args.connection_id, Whose::Reader).await
}

#[tauri::command]
pub async fn hidden_tables(
    args: ConnectionArgs,
    app: State<'_, Arc<App>>,
) -> Result<String, AppError> {
    app.hidden_tables(&args.connection_id).await
}

#[tauri::command]
pub async fn set_hidden_tables(
    args: HiddenTablesArgs,
    app: State<'_, Arc<App>>,
) -> Result<(), AppError> {
    app.set_hidden_tables(&args.connection_id, &args.patterns)
        .await
}

#[tauri::command]
pub async fn schema_diagram(
    args: SchemaArgs,
    app: State<'_, Arc<App>>,
) -> Result<SchemaDiagram, AppError> {
    app.schema_diagram(&args.connection_id, &args.schema).await
}

#[tauri::command]
pub async fn table_columns(
    args: TableArgs,
    app: State<'_, Arc<App>>,
) -> Result<Vec<Column>, AppError> {
    app.table_columns(&args.connection_id, &args.schema, &args.table)
        .await
}

#[tauri::command]
pub async fn table_indexes(
    args: TableArgs,
    app: State<'_, Arc<App>>,
) -> Result<Vec<Index>, AppError> {
    app.table_indexes(&args.connection_id, &args.schema, &args.table)
        .await
}

#[tauri::command]
pub async fn table_keys(args: TableArgs, app: State<'_, Arc<App>>) -> Result<TableKeys, AppError> {
    app.table_keys(&args.connection_id, &args.schema, &args.table)
        .await
}

#[tauri::command]
pub async fn table_definition(
    args: TableArgs,
    app: State<'_, Arc<App>>,
) -> Result<TableDefinition, AppError> {
    app.table_definition(&args.connection_id, &args.schema, &args.table)
        .await
}

#[tauri::command]
pub async fn routine_definition(
    args: RoutineArgs,
    app: State<'_, Arc<App>>,
) -> Result<String, AppError> {
    app.routine_definition(
        &args.connection_id,
        &args.schema,
        &args.name,
        &args.arguments,
    )
    .await
}
