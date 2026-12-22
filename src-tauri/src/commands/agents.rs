use std::sync::Arc;

use tauri::{AppHandle, Manager, State};
use tokio::sync::broadcast::{error::RecvError, Receiver};

use crate::app::agents::AgentAccess;
use crate::app::sharing::{SharedCells, SharedSummary};
use crate::app::App;
use crate::commands::{agent_handoff, agent_shown, AgentAccessArgs};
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

/// Turns each tab an agent opens, on a statement or on rows, into a window
/// event.
pub fn forward_handoffs(handle: AppHandle, app: &App) {
    forward(handle.clone(), app.handoffs(), agent_handoff::emit);
    forward(handle, app.shown(), agent_shown::emit);
}

/// Brings the window forward with each: the agent's reader is usually in
/// another app.
fn forward<T: Clone + Send + 'static>(
    handle: AppHandle,
    mut opened: Receiver<T>,
    emit: fn(&AppHandle, T),
) {
    tauri::async_runtime::spawn(async move {
        loop {
            match opened.recv().await {
                Ok(payload) => {
                    emit(&handle, payload);
                    if let Some(window) = handle.get_webview_window("main") {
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
