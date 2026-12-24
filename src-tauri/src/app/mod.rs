pub mod agent_queries;
pub mod agents;
pub mod blanks;
pub mod completion;
pub mod connections;
pub mod edit;
mod estimate;
pub mod handoffs;
pub mod history;
pub mod limits;
pub mod lsp;
pub mod notes;
pub mod preview;
mod query;
mod risks;
pub mod row_sql;
mod schema;
pub mod sharing;
pub mod shell;
pub mod statements;
pub mod syntax;
pub mod tabs;
pub mod templates;

use std::path::PathBuf;
use std::sync::Arc;

use sqlx::SqlitePool;
use tokio::sync::broadcast;

use crate::analyzer::Analyzer;
use crate::db::note::TableNote;
use crate::drivers::session::{Session, SessionRegistry, Whose};
use crate::error::AppError;
use crate::lsp::{LspNotice, LspRegistry};
use crate::mcp::Listening;
use crate::secrets::SecretStore;
use crate::shell::{ShellExit, ShellRegistry, ShellStart};
use completion::Catalogs;
use handoffs::{Handed, Handoff};
use query::QueryRegistry;
use sharing::{SharedCells, ShownRows};

/// Room for a busy listener, not a backlog.
const EXITS_HELD: usize = 16;

/// The window takes each one as it comes; an agent is held to a few a minute.
const HANDOFFS_HELD: usize = 16;

/// A server answers every keystroke, so falling this far behind means the
/// window stopped listening.
const NOTICES_HELD: usize = 256;

/// What DataLooker can do, with no Tauri in sight. The window (`commands/`) and
/// agents (`mcp/`) both call it. One file per feature.
pub struct App {
    pool: SqlitePool,
    /// meta.db, and any server DataLooker built.
    data_dir: PathBuf,
    secrets: Box<dyn SecretStore>,
    sessions: SessionRegistry,
    queries: QueryRegistry,
    /// Shared with the task watching each run, which takes its own entry out
    /// when the command ends.
    shells: Arc<ShellRegistry>,
    exits: broadcast::Sender<ShellExit>,
    starts: broadcast::Sender<ShellStart>,
    /// Held while deciding whether to start a command and starting it: two at
    /// once could each find a port free and both take it.
    starting: tokio::sync::Mutex<()>,
    /// Shared with the task reading each server, which takes its own entry out
    /// when the server stops answering.
    servers: Arc<LspRegistry>,
    notices: broadcast::Sender<LspNotice>,
    analyzer: Analyzer,
    catalogs: Catalogs,
    agents: std::sync::Mutex<Option<Listening>>,
    handoffs: broadcast::Sender<Handoff>,
    shown: broadcast::Sender<ShownRows>,
    suggestions: broadcast::Sender<TableNote>,
    handed: Handed,
    /// The cells the reader last shared with agents.
    shared: std::sync::Mutex<Option<SharedCells>>,
    /// Held across opening or shutting: two at once could each stop what the
    /// other started, leaving a server nothing holds.
    turning: tokio::sync::Mutex<()>,
    /// Held across reading the agents' token and making one, so two that find
    /// none cannot each make their own. Apart from `turning`, so a door can be
    /// shut while the keychain waits on the reader.
    making: std::sync::Mutex<()>,
}

impl App {
    pub fn new(pool: SqlitePool, data_dir: PathBuf, secrets: Box<dyn SecretStore>) -> Self {
        Self {
            pool,
            analyzer: Analyzer::new(data_dir.join("servers")),
            data_dir,
            secrets,
            sessions: SessionRegistry::default(),
            queries: QueryRegistry::default(),
            shells: Arc::new(ShellRegistry::default()),
            exits: broadcast::channel(EXITS_HELD).0,
            starts: broadcast::channel(EXITS_HELD).0,
            starting: tokio::sync::Mutex::new(()),
            servers: Arc::new(LspRegistry::default()),
            notices: broadcast::channel(NOTICES_HELD).0,
            catalogs: Catalogs::default(),
            agents: std::sync::Mutex::new(None),
            handoffs: broadcast::channel(HANDOFFS_HELD).0,
            shown: broadcast::channel(HANDOFFS_HELD).0,
            suggestions: broadcast::channel(HANDOFFS_HELD).0,
            handed: Handed::default(),
            shared: std::sync::Mutex::new(None),
            turning: tokio::sync::Mutex::new(()),
            making: std::sync::Mutex::new(()),
        }
    }

    async fn session(&self, id: &str) -> Result<Arc<Session>, AppError> {
        self.session_for(id, Whose::Reader).await
    }

    async fn session_for(&self, id: &str, whose: Whose) -> Result<Arc<Session>, AppError> {
        // Here rather than in each tool, so no way of reading for an agent can
        // leave it out.
        if whose == Whose::Agent {
            self.open_to_agents(id).await?;
            self.reach_for_agent(id).await?;
        } else {
            self.keep_reader_from_agents_port(id).await?;
        }
        let session = self
            .sessions
            .get(id, whose, &self.pool, self.secrets.as_ref(), |record| {
                self.port_gate(record, whose)
            })
            .await?;
        // Again, because the command or the keychain may have taken a while,
        // and the reader can close the connection to agents meanwhile.
        if whose == Whose::Agent {
            self.open_to_agents(id).await?;
        }
        Ok(session)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::app::connections::SaveConnectionInput;
    use crate::db::connection::DriverConfig;
    use crate::db::open_in_memory;
    use crate::drivers::postgres::testing::{config, listening};
    use crate::secrets::InMemorySecretStore;

    pub async fn app() -> App {
        App::new(
            open_in_memory().await.unwrap(),
            std::env::temp_dir().join("datalooker-test"),
            Box::new(InMemorySecretStore::default()),
        )
    }

    /// A new connection, open to agents, to a database that is not there. What
    /// a test changes about it is what the test is about.
    pub fn shop() -> SaveConnectionInput {
        SaveConnectionInput {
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
            agent_scan_limit: None,
            time_zone: None,
        }
    }

    pub async fn app_with_shop() -> (App, String) {
        let app = app().await;
        let id = app.save_connection(shop()).await.unwrap();
        (app, id)
    }

    /// An app with one connection to `compose.yaml`'s PostgreSQL, or `None`
    /// when nothing is listening there.
    pub async fn app_reaching_postgres() -> Option<(App, String)> {
        let (config, password) = config();
        let DriverConfig::Postgres { host, port, .. } = &config else {
            unreachable!("the compose database is a PostgreSQL");
        };
        if !listening(host, *port) {
            eprintln!("skipping: nothing is listening on {host}:{port}");
            return None;
        }

        let app = app().await;
        let id = app
            .save_connection(SaveConnectionInput {
                config,
                secret: Some(password),
                ..shop()
            })
            .await
            .expect("a connection to run against");
        Some((app, id))
    }
}
