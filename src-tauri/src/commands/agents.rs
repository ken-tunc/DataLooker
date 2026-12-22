use std::sync::Arc;

use tauri::{AppHandle, Manager, State};
use tokio::sync::broadcast::{error::RecvError, Receiver};

use crate::app::agents::AgentAccess;
use crate::app::sharing::{SharedCells, SharedSummary};
use crate::app::App;
use crate::commands::{
    agent_handoff, agent_note, agent_shown, AgentAccessArgs, ConnectionArgs, HiddenColumnArgs,
};
use crate::db::limits::HiddenColumn;
use crate::error::AppError;

#[tauri::command]
pub async fn agent_access(app: State<'_, Arc<App>>) -> Result<AgentAccess, AppError> {
    app.agent_access().await
}

#[tauri::command]
pub async fn set_agent_access(
    args: AgentAccessArgs,
    app: State<'_, Arc<App>>,
) -> Result<AgentAccess, AppError> {
    app.set_agent_access(args.enabled).await
}

#[tauri::command]
pub async fn hidden_columns(
    args: ConnectionArgs,
    app: State<'_, Arc<App>>,
) -> Result<Vec<HiddenColumn>, AppError> {
    app.hidden_columns(&args.connection_id).await
}

#[tauri::command]
pub async fn hide_column(args: HiddenColumnArgs, app: State<'_, Arc<App>>) -> Result<(), AppError> {
    app.hide_column(&args.connection_id, &args.column).await
}

#[tauri::command]
pub async fn unhide_column(
    args: HiddenColumnArgs,
    app: State<'_, Arc<App>>,
) -> Result<(), AppError> {
    app.unhide_column(&args.connection_id, &args.column).await
}

#[tauri::command]
pub async fn share_cells(args: SharedCells, app: State<'_, Arc<App>>) -> Result<(), AppError> {
    app.share_cells(args).await
}

#[tauri::command]
pub async fn shared_cells(app: State<'_, Arc<App>>) -> Result<Option<SharedSummary>, AppError> {
    app.shared_summary().await
}

#[tauri::command]
pub async fn stop_sharing(app: State<'_, Arc<App>>) -> Result<(), AppError> {
    app.stop_sharing();
    Ok(())
}

/// Turns each tab an agent opens, on a statement or on rows, and each note it
/// suggests into a window event.
pub fn forward_handoffs(handle: AppHandle, app: &App) {
    forward(handle.clone(), app.handoffs(), agent_handoff::emit, true);
    forward(handle.clone(), app.shown(), agent_shown::emit, true);
    // A suggestion waits until the reader looks, so it does not interrupt.
    forward(handle, app.suggestions(), agent_note::emit, false);
}

/// `to_front` brings the window forward with each: the agent's reader is
/// usually in another app.
fn forward<T: Clone + Send + 'static>(
    handle: AppHandle,
    mut opened: Receiver<T>,
    emit: fn(&AppHandle, T),
    to_front: bool,
) {
    tauri::async_runtime::spawn(async move {
        loop {
            match opened.recv().await {
                Ok(payload) => {
                    emit(&handle, payload);
                    let window = handle.get_webview_window("main").filter(|_| to_front);
                    if let Some(window) = window {
                        // Each is a nicety; the tab is open either way.
                        let _ = window.unminimize();
                        let _ = window.show();
                        let _ = window.set_focus();
                    }
                }
                // An agent is held to a few a minute, so this is a window that
                // stopped listening.
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            }
        }
    });
}
