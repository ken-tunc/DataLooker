use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::{TcpStream, UnixStream};
use tokio::sync::broadcast;

use crate::app::App;
use crate::db::connection::{self, ConnectionRecord, DriverConfig};
use crate::drivers::postgres::Gate;
use crate::drivers::session::Whose;
use crate::error::AppError;
use crate::shell::{ShellExit, ShellRegistry, ShellRun, ShellStart};

/// How long one attempt to reach the database's address may take.
const KNOCK: Duration = Duration::from_secs(2);

const BETWEEN_KNOCKS: Duration = Duration::from_millis(100);

/// How long a command started for an agent has to make the database reachable.
/// Less than an agent's statement is given, so it is told why it waited.
#[cfg(not(test))]
const COMING_UP: Duration = Duration::from_secs(30);
#[cfg(test)]
const COMING_UP: Duration = Duration::from_secs(5);

impl App {
    /// A second click is not a second tunnel on the same port.
    pub async fn run_command(&self, connection_id: &str) -> Result<(), AppError> {
        let _starting = self.starting.lock().await;
        if let Some(run) = self.shells.get(connection_id) {
            run.keep_for_reader();
            return Ok(());
        }
        let record = connection::find_by_id(&self.pool, connection_id)
            .await?
            .ok_or_else(|| AppError::NotFound(connection_id.to_string()))?;
        let command = record
            .command
            .ok_or_else(|| AppError::Validation(format!("{} has no command", record.label)))?;
        let port = local_port(&record.config);

        // The reader's command wins the port over one an agent had started.
        for run in port.map_or_else(Vec::new, |port| self.shells.forwarding(port)) {
            if run.is_for_agent() {
                self.stop_command(&run.connection_id).await;
            }
        }
        self.forget_left_if_gone(&record.config).await;
        // Nothing here can stop what a command left, and this one, unable to
        // take the port, may run on without it.
        if let Some(port) = port {
            let left = self.shells.left_on(port);
            if left.is_some_and(|left| left.is_for_agent() && left.command != command) {
                return Err(left_by_agent());
            }
        }
        self.start(connection_id, &command, port, false)?;
        Ok(())
    }

    /// Starts the connection's command for an agent about to use it, unless the
    /// database can be reached without, and waits until it can be. Never on
    /// production: there the reader decides when a way in is open.
    pub(super) async fn reach_for_agent(&self, connection_id: &str) -> Result<(), AppError> {
        let starting = self.starting.lock().await;
        let record = connection::find_by_id(&self.pool, connection_id)
            .await?
            .ok_or_else(|| AppError::NotFound(connection_id.to_string()))?;
        let Some(command) = &record.command else {
            return Ok(());
        };
        let address = address(&record.config);
        let port = local_port(&record.config);

        // Whatever answers on that port may be the other connection's database,
        // unless both have the same command and so share a tunnel. Asked even
        // while this connection's own command is up: `ssh` runs on without a
        // port it could not take.
        if let Some(port) = port {
            port_not_forwarded(&self.shells, connection_id, command, port, Whose::Agent)?;
        }

        let failed = if let Some(run) = self.shells.get(connection_id) {
            run.failed()
        } else {
            let left = port.and_then(|port| self.shells.left_on(port));
            let reachable = match &address {
                Some(address) => address.answers().await,
                // Nothing to knock on, so it is run once for each session.
                None => self.sessions.peek(connection_id, Whose::Agent).is_some(),
            };
            if reachable {
                if left.is_some_and(|left| left.command != *command) {
                    return Err(left_by_another());
                }
                return Ok(());
            }
            if let (Some(port), Some(left)) = (port, &left) {
                self.shells.forget_left(port, left);
                let left = self.shells.left_on(port);
                if left.is_some_and(|left| left.command != *command) {
                    return Err(left_by_another());
                }
            }
            if record.production {
                return match address {
                    Some(_) => Err(AppError::Conflict(
                        "the database cannot be reached, and this connection is marked \
                         production, so its command is not started for an agent; ask the reader \
                         to run it"
                            .into(),
                    )),
                    None => Ok(()),
                };
            }
            // Knocking can take seconds, in which the reader may have marked it
            // production or closed it to agents.
            let now = connection::find_by_id(&self.pool, connection_id).await?;
            if now.as_ref() != Some(&record) {
                return Err(AppError::Conflict(
                    "the reader changed this connection meanwhile; try again".into(),
                ));
            }
            // It connected through whatever is gone.
            self.sessions.drop_one(connection_id, Whose::Agent);
            self.start(connection_id, command, port, true)?.failed()
        };
        drop(starting);

        let Some(address) = address else {
            return Ok(());
        };
        let reached = async {
            while !address.answers().await {
                tokio::time::sleep(BETWEEN_KNOCKS).await;
            }
        };
        tokio::select! {
            () = reached => Ok(()),
            // Why is in what it wrote, which may name hosts the agent was never
            // told of. The window shows it to the reader.
            () = failed.cancelled() => Err(AppError::Shell(
                "the connection's command ended before the database could be reached; ask the \
                 reader to look at it"
                    .into(),
            )),
            () = tokio::time::sleep(COMING_UP) => Err(AppError::Shell(
                "the connection's command was started, but the database cannot be reached yet; \
                 try again, or ask the reader to look at the command"
                    .into(),
            )),
        }
    }

    fn start(
        &self,
        connection_id: &str,
        command: &str,
        local_port: Option<u16>,
        for_agent: bool,
    ) -> Result<Arc<ShellRun>, AppError> {
        let run = ShellRun::spawn(connection_id.to_string(), command, local_port, for_agent)?;
        // Registered before it is watched, since the watcher removes it on exit.
        if self.shells.insert(Arc::clone(&run)) {
            run.watch(Arc::clone(&self.shells), self.exits.clone());
            let _ = self.starts.send(ShellStart {
                connection_id: connection_id.to_string(),
            });
        } else {
            // Lost the race. Dropping it reaps only the shell, not what it forked.
            run.kill_group();
        }
        Ok(run)
    }

    /// Returns once the command is gone, so a command started next can take
    /// the port it held. The run stays registered until then, so a start in
    /// the meantime finds it rather than racing it for the port, and a second
    /// stop waits for it too.
    pub async fn stop_command(&self, connection_id: &str) {
        if let Some(run) = self.shells.get(connection_id) {
            run.stop().await;
            self.shells.remove_run(connection_id, &run.id);
        }
    }

    /// For a connection that has just lost its command. Waits for a start being
    /// decided on, which may have read the command before it went and would
    /// leave it running with no stop button.
    pub(super) async fn retire_command(&self, connection_id: &str) {
        let _starting = self.starting.lock().await;
        self.stop_command(connection_id).await;
    }

    /// For a connection now marked production: an agent's way in goes, while
    /// one the reader opened is theirs to close.
    pub(super) async fn retire_agents_command(&self, connection_id: &str) {
        let _starting = self.starting.lock().await;
        if let Some(run) = self.shells.get(connection_id) {
            if run.is_for_agent() {
                self.stop_command(connection_id).await;
            }
        }
    }

    /// Refuses the reader a connection whose port a command started for an
    /// agent holds, or left something on. They did not open that tunnel, so
    /// nothing would tell them that what they write lands in the other
    /// connection's database. `port_gate` holds the same where they connect;
    /// this also refuses a session connected before.
    pub(super) async fn keep_reader_from_agents_port(
        &self,
        connection_id: &str,
    ) -> Result<(), AppError> {
        if !self.shells.any_for_agent() {
            return Ok(());
        }
        let Some(record) = connection::find_by_id(&self.pool, connection_id).await? else {
            return Ok(());
        };
        self.forget_left_if_gone(&record.config).await;
        self.port_gate(&record, Whose::Reader)()
    }

    /// Asked where a session connects, because a command can start between a
    /// caller being let through and its session connecting: it may first wait
    /// for the keychain, or behind another statement.
    ///
    /// Asked once connected, it misses no tunnel it could have gone through:
    /// a run is registered as it is spawned, long before it can forward
    /// anything, and stays so until it is killed or what it left is noted.
    pub(super) fn port_gate(&self, record: &ConnectionRecord, whose: Whose) -> Gate {
        // One with no command may be meant to share the tunnel.
        let (Some(command), Some(port)) = (record.command.clone(), local_port(&record.config))
        else {
            return Box::new(|| Ok(()));
        };
        let shells = Arc::clone(&self.shells);
        let connection_id = record.id.clone();
        Box::new(move || {
            // Before what was left, which is noted before the run is taken out.
            port_not_forwarded(&shells, &connection_id, &command, port, whose)?;
            match shells.left_on(port) {
                Some(left) if left.command == command => Ok(()),
                Some(_) if whose == Whose::Agent => Err(left_by_another()),
                Some(left) if left.is_for_agent() => Err(left_by_agent()),
                _ => Ok(()),
            }
        })
    }

    /// Nothing says when what a command left has ended, but a port that does
    /// not answer has nothing on it, once there was time for it to come up.
    pub(super) async fn forget_left_if_gone(&self, config: &DriverConfig) {
        let (Some(address), Some(port)) = (address(config), local_port(config)) else {
            return;
        };
        let Some(left) = self.shells.left_on(port) else {
            return;
        };
        if !address.answers().await {
            self.shells.forget_left(port, &left);
        }
    }

    /// Refuses a connection whose command has yet to make its database
    /// reachable. For a language server, which starts without a database all
    /// the same and then never looks for one again.
    pub(super) async fn command_reached_database(
        &self,
        record: &ConnectionRecord,
    ) -> Result<(), AppError> {
        let (Some(_), Some(address)) = (&record.command, address(&record.config)) else {
            return Ok(());
        };
        if address.answers().await {
            return Ok(());
        }
        Err(AppError::Database(
            "the database cannot be reached yet; run this connection's command".into(),
        ))
    }

    /// For an app on its way out, synchronously: the runtime is going, and a
    /// tunnel that outlives the app is one nothing can stop.
    pub fn stop_all_commands(&self) {
        for run in self.shells.take_all() {
            run.kill_group();
        }
    }

    pub fn running_commands(&self) -> Vec<String> {
        self.shells.running()
    }

    pub fn command_exits(&self) -> broadcast::Receiver<ShellExit> {
        self.exits.subscribe()
    }

    pub fn command_starts(&self) -> broadcast::Receiver<ShellStart> {
        self.starts.subscribe()
    }
}

/// Refuses a port that another connection's command is up to forward: any
/// command to an agent, and to the reader one started for an agent. One with
/// the same command is the same tunnel.
fn port_not_forwarded(
    shells: &ShellRegistry,
    connection_id: &str,
    command: &str,
    port: u16,
    whose: Whose,
) -> Result<(), AppError> {
    let taken = shells.forwarding(port).iter().any(|run| {
        run.connection_id != connection_id
            && run.command != command
            && (whose == Whose::Agent || run.is_for_agent())
    });
    if !taken {
        return Ok(());
    }
    Err(AppError::Conflict(
        match whose {
            Whose::Agent => {
                "another connection's command is using this connection's local port; ask the \
                 reader to stop that command first"
            }
            Whose::Reader => {
                "a command started for an agent on another connection is using this connection's \
                 local port; run this connection's command to take it"
            }
        }
        .into(),
    ))
}

fn left_by_another() -> AppError {
    AppError::Conflict(
        "what another connection's command left running may be using this connection's local \
         port; ask the reader to stop it, or to run this connection's command"
            .into(),
    )
}

fn left_by_agent() -> AppError {
    AppError::Conflict(
        "what a command started for an agent on another connection left running may be using this \
         connection's local port; stop what is listening there, then try again"
            .into(),
    )
}

/// Where the database is knocked for.
enum Address<'a> {
    Tcp(&'a str, u16),
    Socket(PathBuf),
}

impl Address<'_> {
    async fn answers(&self) -> bool {
        let knocking = async {
            match self {
                Self::Tcp(host, port) => TcpStream::connect((*host, *port)).await.is_ok(),
                Self::Socket(path) => UnixStream::connect(path).await.is_ok(),
            }
        };
        tokio::time::timeout(KNOCK, knocking).await.unwrap_or(false)
    }
}

/// `None` for BigQuery, which is no one place.
fn address(config: &DriverConfig) -> Option<Address<'_>> {
    match config {
        // PostgreSQL's own name for the socket in a directory.
        DriverConfig::Postgres { host, port, .. } if host.starts_with('/') => Some(
            Address::Socket(PathBuf::from(format!("{host}/.s.PGSQL.{port}"))),
        ),
        DriverConfig::Postgres { host, port, .. } => Some(Address::Tcp(host, *port)),
        DriverConfig::BigQuery { .. } => None,
    }
}

/// The port on this machine the database is reached through, which only one
/// command can forward.
fn local_port(config: &DriverConfig) -> Option<u16> {
    let Some(Address::Tcp(host, port)) = address(config) else {
        return None;
    };
    let here = host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
    here.then_some(port)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::connections::SaveConnectionInput;
    use crate::app::tests::{app, shop};
    use crate::db::connection::DriverConfig;
    use crate::drivers::postgres::testing;
    use crate::lsp::server::{self, Server};
    use std::path::Path;

    async fn connection_running(command: Option<&str>) -> (App, String) {
        let app = app().await;
        let id = app
            .save_connection(SaveConnectionInput {
                label: "Local".into(),
                config: DriverConfig::Postgres {
                    host: "localhost".into(),
                    port: 5432,
                    database: "datalooker".into(),
                    username: "admin".into(),
                },
                secret: Some("hunter2".into()),
                command: command.map(str::to_string),
                open_to_agents: false,
                ..shop()
            })
            .await
            .unwrap();
        (app, id)
    }

    #[tokio::test]
    async fn a_command_runs_until_it_is_stopped() {
        let (app, id) = connection_running(Some("sleep 120")).await;
        let mut exits = app.command_exits();

        app.run_command(&id).await.unwrap();
        assert_eq!(app.running_commands(), [id.as_str()]);
        // A second start is the same run, not another process.
        app.run_command(&id).await.unwrap();
        assert_eq!(app.running_commands().len(), 1);

        app.stop_command(&id).await;

        let exit = exits.recv().await.unwrap();
        assert_eq!(exit.connection_id, id);
        assert!(exit.stopped);
        assert!(app.running_commands().is_empty());
    }

    #[tokio::test]
    async fn a_command_that_ends_on_its_own_says_so() {
        let (app, id) = connection_running(Some("echo up; exit 0")).await;
        let mut exits = app.command_exits();

        app.run_command(&id).await.unwrap();

        let exit = exits.recv().await.unwrap();
        assert_eq!(exit.code, Some(0));
        assert!(!exit.stopped);
        assert_eq!(exit.output, "up");
        assert!(app.running_commands().is_empty());
    }

    #[tokio::test]
    async fn there_is_nothing_to_run_without_one() {
        let (app, id) = connection_running(None).await;

        let err = app.run_command(&id).await.unwrap_err();

        assert!(matches!(err, AppError::Validation(_)));
        assert!(app.running_commands().is_empty());
    }

    #[tokio::test]
    async fn an_unknown_connection_has_no_command_either() {
        let app = app().await;
        assert!(matches!(
            app.run_command("ghost").await.unwrap_err(),
            AppError::NotFound(_)
        ));
    }

    #[tokio::test]
    async fn deleting_the_connection_stops_what_it_was_running() {
        let (app, id) = connection_running(Some("sleep 120")).await;
        let mut exits = app.command_exits();
        app.run_command(&id).await.unwrap();

        app.delete_connection(&id).await.unwrap();

        assert!(exits.recv().await.unwrap().stopped);
        assert!(app.running_commands().is_empty());
    }

    #[tokio::test]
    async fn taking_the_command_away_stops_it() {
        let (app, id) = connection_running(Some("sleep 120")).await;
        let mut exits = app.command_exits();
        app.run_command(&id).await.unwrap();
        let edited = |command: Option<&str>| SaveConnectionInput {
            id: Some(id.clone()),
            label: "Local".into(),
            config: DriverConfig::Postgres {
                host: "localhost".into(),
                port: 5432,
                database: "datalooker".into(),
                username: "admin".into(),
            },
            secret: None,
            command: command.map(str::to_string),
            open_to_agents: false,
            ..shop()
        };

        // Renaming it, or changing what it would run next time, leaves it up.
        app.save_connection(edited(Some("sleep 60"))).await.unwrap();
        assert_eq!(app.running_commands(), [id.as_str()]);

        app.save_connection(edited(Some("  "))).await.unwrap();

        assert!(exits.recv().await.unwrap().stopped);
        assert!(app.running_commands().is_empty());
    }

    #[tokio::test]
    async fn everything_running_can_be_killed_at_once() {
        let (app, id) = connection_running(Some("sleep 120")).await;
        let mut exits = app.command_exits();
        app.run_command(&id).await.unwrap();

        app.stop_all_commands();

        let exit = exits.recv().await.unwrap();
        assert!(exit.stopped, "nothing ended it but us");
        assert!(app.running_commands().is_empty());
    }

    #[tokio::test]
    async fn a_start_while_stopping_starts_nothing_beside_what_is_dying() {
        let (app, id) = connection_running(Some("sleep 120")).await;
        app.run_command(&id).await.unwrap();

        let ((), started) = tokio::join!(app.stop_command(&id), app.run_command(&id));

        started.unwrap();
        assert!(
            app.running_commands().is_empty(),
            "a second run would race the first for its port"
        );
    }

    #[tokio::test]
    async fn stopping_what_is_not_running_is_nothing() {
        let (app, id) = connection_running(Some("sleep 120")).await;
        app.stop_command(&id).await;
        assert!(app.running_commands().is_empty());
    }

    /// Saves a connection open to agents whose database is on `port` here.
    async fn open_to_agents(app: &App, port: u16, command: &str, production: bool) -> String {
        app.save_connection(SaveConnectionInput {
            config: DriverConfig::Postgres {
                host: "127.0.0.1".into(),
                port,
                database: "shop".into(),
                username: "reader".into(),
            },
            command: Some(command.into()),
            production,
            ..shop()
        })
        .await
        .unwrap()
    }

    /// A port nothing is listening on.
    async fn free_port() -> u16 {
        let listener = listen(0).await;
        listener.local_addr().unwrap().port()
    }

    async fn listen(port: u16) -> tokio::net::TcpListener {
        tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .unwrap()
    }

    async fn reach(app: &App, id: &str) -> Result<(), AppError> {
        app.session_for(id, Whose::Agent).await.map(|_| ())
    }

    #[tokio::test]
    async fn an_agent_has_the_command_started_and_waits_for_the_database() {
        let app = Arc::new(app().await);
        let port = free_port().await;
        let id = open_to_agents(&app, port, "sleep 120", false).await;
        let mut starts = app.command_starts();

        let reaching = tokio::spawn({
            let (app, id) = (Arc::clone(&app), id.clone());
            async move { reach(&app, &id).await }
        });
        assert_eq!(starts.recv().await.unwrap().connection_id, id);
        assert!(!reaching.is_finished());

        // The tunnel comes up.
        let _database = listen(port).await;
        reaching.await.unwrap().unwrap();
        assert_eq!(app.running_commands(), [id.as_str()]);
        app.stop_command(&id).await;
    }

    #[tokio::test]
    async fn an_agent_does_not_start_production_s_command() {
        let app = app().await;
        let id = open_to_agents(&app, free_port().await, "sleep 120", true).await;

        let refusal = reach(&app, &id).await.unwrap_err().to_string();

        assert!(refusal.contains("production"), "{refusal}");
        assert!(app.running_commands().is_empty());
    }

    #[tokio::test]
    async fn no_command_is_started_for_a_database_already_reachable() {
        let app = app().await;
        let database = listen(0).await;
        let port = database.local_addr().unwrap().port();
        for production in [false, true] {
            let id = open_to_agents(&app, port, "sleep 120", production).await;
            reach(&app, &id).await.unwrap();
        }
        assert!(app.running_commands().is_empty());
    }

    #[tokio::test]
    async fn an_agent_is_told_the_command_failed_but_not_what_it_wrote() {
        let app = app().await;
        let command = "echo bastion.internal refused >&2; exit 255";
        let id = open_to_agents(&app, free_port().await, command, false).await;

        let failure = reach(&app, &id).await.unwrap_err().to_string();

        assert!(failure.contains("ended before"), "{failure}");
        assert!(!failure.contains("bastion"), "{failure}");
    }

    #[tokio::test]
    async fn an_agent_is_kept_from_a_port_another_connection_forwards() {
        let app = app().await;
        let database = listen(0).await;
        let port = database.local_addr().unwrap().port();
        let other = open_to_agents(&app, port, "sleep 120", true).await;
        app.run_command(&other).await.unwrap();

        let id = open_to_agents(&app, port, "sleep 121", false).await;
        let refusal = reach(&app, &id).await.unwrap_err().to_string();
        assert!(refusal.contains("local port"), "{refusal}");

        // The same command is the same tunnel, to another database behind it.
        let beside = open_to_agents(&app, port, "sleep 120", false).await;
        reach(&app, &beside).await.unwrap();
        assert_eq!(app.running_commands(), [other.as_str()]);
        app.stop_command(&other).await;
    }

    #[tokio::test]
    async fn an_agent_is_kept_from_a_port_its_own_command_may_not_have_got() {
        let app = app().await;
        let database = listen(0).await;
        let port = database.local_addr().unwrap().port();
        let holding = open_to_agents(&app, port, "sleep 120", false).await;
        let beaten = open_to_agents(&app, port, "sleep 121", false).await;
        app.run_command(&holding).await.unwrap();
        app.run_command(&beaten).await.unwrap();

        let refusal = reach(&app, &beaten).await.unwrap_err().to_string();

        assert!(refusal.contains("local port"), "{refusal}");
        app.stop_all_commands();
    }

    #[tokio::test]
    async fn the_end_of_an_earlier_run_is_not_the_new_one_s() {
        let app = Arc::new(app().await);
        let port = free_port().await;
        // What left the group outlives a stop and holds the pipes, so the
        // ending is announced late.
        let command = "perl -e 'setpgrp; sleep 3' & sleep 120";
        let id = open_to_agents(&app, port, command, false).await;
        app.run_command(&id).await.unwrap();
        tokio::time::sleep(Duration::from_secs(1)).await;
        let mut starts = app.command_starts();
        let mut exits = app.command_exits();

        app.stop_command(&id).await;
        let reaching = tokio::spawn({
            let (app, id) = (Arc::clone(&app), id.clone());
            async move { reach(&app, &id).await }
        });
        starts.recv().await.unwrap();
        assert!(exits.recv().await.unwrap().stopped);
        tokio::time::sleep(Duration::from_millis(100)).await;
        let _database = listen(port).await;

        reaching.await.unwrap().unwrap();
        app.stop_command(&id).await;
    }

    #[tokio::test]
    async fn an_agent_waits_for_a_command_run_again_since_it_connected() {
        let app = Arc::new(app().await);
        let database = listen(0).await;
        let port = database.local_addr().unwrap().port();
        let id = open_to_agents(&app, port, "sleep 120", false).await;
        reach(&app, &id).await.unwrap();
        drop(database);
        app.run_command(&id).await.unwrap();

        let reaching = tokio::spawn({
            let (app, id) = (Arc::clone(&app), id.clone());
            async move { reach(&app, &id).await }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!reaching.is_finished());

        let _database = listen(port).await;
        reaching.await.unwrap().unwrap();
        app.stop_command(&id).await;
    }

    #[tokio::test]
    async fn deleting_a_connection_stops_a_command_being_started_for_an_agent() {
        let app = Arc::new(app().await);
        let port = free_port().await;
        let id = open_to_agents(&app, port, "sleep 120", false).await;

        let starting = app.starting.lock().await;
        let deleting = tokio::spawn({
            let (app, id) = (Arc::clone(&app), id.clone());
            async move { app.delete_connection(&id).await }
        });
        while !app.list_connections().await.unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        // Long enough for a delete that does not wait to find nothing to stop.
        tokio::time::sleep(Duration::from_millis(100)).await;
        app.start(&id, "sleep 120", Some(port), true).unwrap();
        drop(starting);

        deleting.await.unwrap().unwrap();
        assert!(app.running_commands().is_empty());
    }

    #[tokio::test]
    async fn an_agent_is_kept_from_what_another_command_left_on_the_port() {
        let app = app().await;
        let database = listen(0).await;
        let port = database.local_addr().unwrap().port();
        let mut exits = app.command_exits();
        // Stands in for `ssh -f`: it ends well and the port goes on answering.
        let other = open_to_agents(&app, port, "true", false).await;
        app.run_command(&other).await.unwrap();
        assert_eq!(exits.recv().await.unwrap().code, Some(0));

        let id = open_to_agents(&app, port, "sleep 121", false).await;
        let refusal = reach(&app, &id).await.unwrap_err().to_string();

        assert!(refusal.contains("local port"), "{refusal}");
        reach(&app, &other).await.unwrap();
    }

    #[tokio::test]
    async fn the_reader_is_kept_from_a_port_an_agent_s_command_holds() {
        let app = app().await;
        let port = free_port().await;
        let agents = open_to_agents(&app, port, "sleep 120", false).await;
        let readers = open_to_agents(&app, port, "sleep 121", true).await;
        app.start(&agents, "sleep 120", Some(port), true).unwrap();

        let refusal = app.session(&readers).await.map(|_| ()).unwrap_err();
        assert!(refusal.to_string().contains("local port"), "{refusal}");
        app.session(&agents).await.unwrap();

        // Running theirs takes the port, as the refusal says.
        app.run_command(&readers).await.unwrap();
        app.session(&readers).await.unwrap();
        app.stop_all_commands();
    }

    #[tokio::test]
    async fn marking_production_closes_only_the_way_in_an_agent_opened() {
        let app = app().await;
        let port = free_port().await;
        let id = open_to_agents(&app, port, "sleep 120", false).await;
        let marked = || SaveConnectionInput {
            id: Some(id.clone()),
            config: DriverConfig::Postgres {
                host: "127.0.0.1".into(),
                port,
                database: "shop".into(),
                username: "reader".into(),
            },
            secret: None,
            command: Some("sleep 120".into()),
            production: true,
            ..shop()
        };

        app.run_command(&id).await.unwrap();
        app.save_connection(marked()).await.unwrap();
        assert_eq!(app.running_commands(), [id.as_str()]);
        app.stop_command(&id).await;

        app.start(&id, "sleep 120", Some(port), true).unwrap();
        app.save_connection(marked()).await.unwrap();
        assert!(app.running_commands().is_empty());
    }

    #[tokio::test]
    async fn an_agent_has_the_command_started_again_for_a_socket_that_went() {
        let app = Arc::new(app().await);
        // Short, since a socket's path may be no longer than about a hundred bytes.
        let dir = PathBuf::from(format!("/tmp/dl-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir(&dir).unwrap();
        let socket = dir.join(".s.PGSQL.5432");
        let id = app
            .save_connection(SaveConnectionInput {
                config: DriverConfig::Postgres {
                    host: dir.to_str().unwrap().into(),
                    port: 5432,
                    database: "shop".into(),
                    username: "reader".into(),
                },
                command: Some("sleep 120".into()),
                ..shop()
            })
            .await
            .unwrap();
        let database = tokio::net::UnixListener::bind(&socket).unwrap();
        reach(&app, &id).await.unwrap();
        assert!(app.running_commands().is_empty());
        drop(database);
        std::fs::remove_file(&socket).unwrap();

        let mut starts = app.command_starts();
        let reaching = tokio::spawn({
            let (app, id) = (Arc::clone(&app), id.clone());
            async move { reach(&app, &id).await }
        });
        let started = tokio::time::timeout(Duration::from_secs(2), starts.recv()).await;
        let _database = tokio::net::UnixListener::bind(&socket).unwrap();
        let reached = reaching.await.unwrap();
        app.stop_all_commands();
        std::fs::remove_dir_all(&dir).unwrap();

        assert_eq!(started.unwrap().unwrap().connection_id, id);
        reached.unwrap();
    }

    #[tokio::test]
    async fn the_reader_s_command_takes_the_port_from_an_agent_s() {
        let app = app().await;
        let port = free_port().await;
        let agents = open_to_agents(&app, port, "sleep 120", false).await;
        let readers = open_to_agents(&app, port, "sleep 121", false).await;
        let last = open_to_agents(&app, port, "sleep 122", false).await;
        app.start(&agents, "sleep 120", Some(port), true).unwrap();

        app.run_command(&readers).await.unwrap();
        assert_eq!(app.running_commands(), [readers.as_str()]);

        // One the reader asked for as well is no longer an agent's.
        app.stop_command(&readers).await;
        app.start(&agents, "sleep 120", Some(port), true).unwrap();
        app.run_command(&agents).await.unwrap();
        app.run_command(&last).await.unwrap();
        assert_eq!(app.running_commands().len(), 2);
        app.stop_all_commands();
    }

    /// Carries what reaches `port` to the PostgreSQL the tests share, as a
    /// tunnel would, once `coming_up` has run.
    fn tunnel_once(
        port: tokio::net::TcpListener,
        coming_up: impl FnOnce() + Send + 'static,
    ) -> tokio::task::JoinHandle<()> {
        let DriverConfig::Postgres { host, port: to, .. } = testing::config().0 else {
            unreachable!("the shared database is a PostgreSQL");
        };
        tokio::spawn(async move {
            let (mut near, _) = port.accept().await.unwrap();
            coming_up();
            let mut far = TcpStream::connect((host, to)).await.unwrap();
            let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
        })
    }

    /// Like `open_to_agents`, but what is behind the port is the PostgreSQL the
    /// tests share.
    async fn behind_a_tunnel(app: &App, port: u16, command: &str) -> String {
        let (config, password) = testing::config();
        let DriverConfig::Postgres {
            database, username, ..
        } = config
        else {
            unreachable!("the shared database is a PostgreSQL");
        };
        app.save_connection(SaveConnectionInput {
            config: DriverConfig::Postgres {
                host: "127.0.0.1".into(),
                port,
                database,
                username,
            },
            secret: Some(password),
            command: Some(command.into()),
            ..shop()
        })
        .await
        .unwrap()
    }

    /// Stands in for `ssh -f` run for an agent: it ends well and its tunnel
    /// stays.
    async fn leave_for_agent(app: &App, id: &str, port: u16) {
        let mut exits = app.command_exits();
        app.start(id, "true", Some(port), true).unwrap();
        assert_eq!(exits.recv().await.unwrap().code, Some(0));
    }

    fn refused_the_port<T: std::fmt::Debug>(outcome: Result<T, AppError>) {
        match outcome {
            Err(AppError::Conflict(why)) => assert!(why.contains("local port"), "{why}"),
            other => panic!("it went through another connection's tunnel: {other:?}"),
        }
    }

    #[tokio::test]
    async fn the_reader_is_kept_from_a_tunnel_opened_since_they_were_let_through() {
        let app = app().await;
        let port = free_port().await;
        let agents = open_to_agents(&app, port, "sleep 120", false).await;
        let readers = open_to_agents(&app, port, "sleep 121", false).await;
        let session = app.session(&readers).await.unwrap();

        app.start(&agents, "sleep 120", Some(port), true).unwrap();

        refused_the_port(session.test().await);
        app.stop_all_commands();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn nobody_runs_a_statement_through_a_tunnel_opened_while_they_connected() {
        if testing::session_or_skip().await.is_none() {
            return;
        }
        // The reader is kept from an agent's tunnel, and an agent from anyone's.
        for (whose, for_agent) in [
            (Whose::Reader, true),
            (Whose::Agent, true),
            (Whose::Agent, false),
        ] {
            let app = Arc::new(app().await);
            let listener = listen(0).await;
            let port = listener.local_addr().unwrap().port();
            let other = behind_a_tunnel(&app, port, "sleep 120").await;
            let id = behind_a_tunnel(&app, port, "sleep 121").await;
            let session = app
                .sessions
                .get(&id, whose, &app.pool, app.secrets.as_ref(), |record| {
                    app.port_gate(record, whose)
                })
                .await
                .unwrap();
            let tunnel = tunnel_once(listener, {
                let app = Arc::clone(&app);
                move || {
                    app.start(&other, "sleep 120", Some(port), for_agent)
                        .unwrap();
                }
            });

            let outcome = session
                .execute("SELECT 1", 1, &tokio_util::sync::CancellationToken::new())
                .await;

            app.stop_all_commands();
            tunnel.abort();
            refused_the_port(outcome);
        }
    }

    #[tokio::test]
    async fn no_language_server_reads_what_another_connection_forwards() {
        let app = app().await;
        let port = free_port().await;
        let other = open_to_agents(&app, port, "sleep 120", false).await;
        let id = open_to_agents(&app, port, "sleep 121", false).await;

        for for_agent in [false, true] {
            app.start(&other, "sleep 120", Some(port), for_agent)
                .unwrap();
            refused_the_port(app.start_language_server(&id).await);
            app.stop_command(&other).await;
        }

        // The port is free, but this connection's own tunnel is not up: a
        // server started now would have no names to offer, and be kept.
        let outcome = app.start_language_server(&id).await;
        assert!(matches!(outcome, Err(AppError::Database(_))), "{outcome:?}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_language_server_that_met_another_tunnel_while_starting_is_not_kept() {
        if testing::session_or_skip().await.is_none() {
            return;
        }
        if let Err(e) = server::find(Server::Sqls, Path::new("/nowhere")).await {
            eprintln!("skipping: {e}");
            return;
        }
        let app = Arc::new(app().await);
        let listener = listen(0).await;
        let port = listener.local_addr().unwrap().port();
        let other = behind_a_tunnel(&app, port, "sleep 120").await;
        let id = behind_a_tunnel(&app, port, "sleep 121").await;
        let tunnel = tokio::spawn({
            let app = Arc::clone(&app);
            async move {
                // The first to connect only knocks; the server comes after it.
                drop(listener.accept().await.unwrap());
                let _ = tunnel_once(listener, move || {
                    app.start(&other, "sleep 120", Some(port), false).unwrap();
                })
                .await;
            }
        });

        let outcome = app.start_language_server(&id).await;

        app.stop_all_commands();
        tunnel.abort();
        refused_the_port(outcome);
        assert!(app.send_to_language_server(&id, "{}".into()).is_err());
    }

    #[tokio::test]
    async fn the_reader_is_kept_from_what_an_agent_s_command_left_on_the_port() {
        let app = app().await;
        let database = listen(0).await;
        let port = database.local_addr().unwrap().port();
        let agents = open_to_agents(&app, port, "true", false).await;
        let readers = open_to_agents(&app, port, "sleep 121", false).await;
        leave_for_agent(&app, &agents, port).await;

        refused_the_port(app.session(&readers).await.map(|_| ()));
        // Their command could not take the port either.
        refused_the_port(app.run_command(&readers).await);
        assert!(app.running_commands().is_empty());
        app.session(&agents).await.unwrap();

        // Whoever stops what was left has the port back, once it cannot be
        // something that has yet to come up.
        drop(database);
        tokio::time::timeout(Duration::from_secs(5), async {
            while app.session(&readers).await.is_err() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap();
        app.run_command(&readers).await.unwrap();
        app.stop_all_commands();
    }

    #[tokio::test]
    async fn stopping_a_command_that_has_just_ended_keeps_what_it_left() {
        let app = app().await;
        let database = listen(0).await;
        let port = database.local_addr().unwrap().port();
        // What it backgrounds holds its output open, so its watcher is still
        // reading when the reader's command looks for the port.
        let command = "sleep 5 & true";
        let agents = open_to_agents(&app, port, command, false).await;
        let readers = open_to_agents(&app, port, "sleep 121", false).await;
        app.start(&agents, command, Some(port), true).unwrap();
        while app.shells.left_on(port).is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(app.running_commands(), [agents.as_str()]);

        refused_the_port(app.run_command(&readers).await);
        refused_the_port(app.session(&readers).await.map(|_| ()));
        app.stop_all_commands();
    }

    #[tokio::test]
    async fn a_port_is_kept_for_what_a_command_left_that_is_yet_to_come_up() {
        let app = app().await;
        let port = free_port().await;
        let agents = open_to_agents(&app, port, "true", false).await;
        let others = open_to_agents(&app, port, "sleep 121", false).await;
        leave_for_agent(&app, &agents, port).await;

        refused_the_port(app.session(&others).await.map(|_| ()));
        refused_the_port(app.run_command(&others).await);
        refused_the_port(reach(&app, &others).await);
        assert!(app.running_commands().is_empty());
    }

    #[test]
    fn a_local_port_is_one_on_this_machine() {
        let at = |host: &str| {
            local_port(&DriverConfig::Postgres {
                host: host.into(),
                port: 5432,
                database: "shop".into(),
                username: "reader".into(),
            })
        };

        for host in ["localhost", "127.0.0.1", "::1"] {
            assert_eq!(at(host), Some(5432), "{host}");
        }
        for host in ["db.internal", "10.0.0.1", "/tmp"] {
            assert_eq!(at(host), None, "{host}");
        }
    }
}
