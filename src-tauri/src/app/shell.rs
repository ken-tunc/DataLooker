use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::{TcpStream, UnixStream};
use tokio::sync::broadcast;

use crate::app::App;
use crate::db::connection::{self, DriverConfig};
use crate::drivers::session::Whose;
use crate::error::AppError;
use crate::shell::{ShellExit, ShellRun, ShellStart};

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
        let taken = port.is_some_and(|port| {
            self.shells
                .forwarding(port)
                .iter()
                .any(|run| run.connection_id != connection_id && run.command != *command)
        });
        if taken {
            return Err(AppError::Conflict(
                "another connection's command is using this connection's local port; ask the \
                 reader to stop that command first"
                    .into(),
            ));
        }

        let failed = if let Some(run) = self.shells.get(connection_id) {
            run.failed()
        } else {
            let reachable = match &address {
                Some(address) => address.answers().await,
                // Nothing to knock on, so it is run once for each session.
                None => self.sessions.peek(connection_id, Whose::Agent).is_some(),
            };
            if reachable {
                let left = port.and_then(|port| self.shells.left_on(port));
                if left.is_some_and(|left| left != *command) {
                    return Err(AppError::Conflict(
                        "what another connection's command left running may be using this \
                         connection's local port; ask the reader to stop it, or to run this \
                         connection's command"
                            .into(),
                    ));
                }
                return Ok(());
            }
            if let Some(port) = port {
                self.shells.forget_left(port);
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
    /// agent holds. They did not open that tunnel, so nothing would tell them
    /// that what they write lands in the other connection's database.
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
        // One with no command may be meant to share the tunnel.
        let (Some(command), Some(port)) = (&record.command, local_port(&record.config)) else {
            return Ok(());
        };
        let taken = self.shells.forwarding(port).iter().any(|run| {
            run.is_for_agent() && run.connection_id != connection_id && run.command != *command
        });
        if taken {
            return Err(AppError::Conflict(
                "a command started for an agent on another connection is using this connection's \
                 local port; run this connection's command to take it"
                    .into(),
            ));
        }
        Ok(())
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
    use crate::app::tests::app;
    use crate::db::connection::DriverConfig;

    async fn connection_running(command: Option<&str>) -> (App, String) {
        let app = app().await;
        let id = app
            .save_connection(SaveConnectionInput {
                id: None,
                label: "Local".into(),
                config: DriverConfig::Postgres {
                    host: "localhost".into(),
                    port: 5432,
                    database: "datalooker".into(),
                    username: "admin".into(),
                },
                secret: Some("hunter2".into()),
                command: command.map(str::to_string),
                command_while_selected: false,
                production: false,
                open_to_agents: false,
                agent_scan_limit: None,
                time_zone: None,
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
            command_while_selected: false,
            production: false,
            open_to_agents: false,
            agent_scan_limit: None,
            time_zone: None,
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
            id: None,
            label: "Shop".into(),
            config: DriverConfig::Postgres {
                host: "127.0.0.1".into(),
                port,
                database: "shop".into(),
                username: "reader".into(),
            },
            secret: Some("opensesame".into()),
            command: Some(command.into()),
            command_while_selected: false,
            production,
            open_to_agents: true,
            agent_scan_limit: None,
            time_zone: None,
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
            label: "Shop".into(),
            config: DriverConfig::Postgres {
                host: "127.0.0.1".into(),
                port,
                database: "shop".into(),
                username: "reader".into(),
            },
            secret: None,
            command: Some("sleep 120".into()),
            command_while_selected: false,
            production: true,
            open_to_agents: true,
            agent_scan_limit: None,
            time_zone: None,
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
                id: None,
                label: "Shop".into(),
                config: DriverConfig::Postgres {
                    host: dir.to_str().unwrap().into(),
                    port: 5432,
                    database: "shop".into(),
                    username: "reader".into(),
                },
                secret: Some("opensesame".into()),
                command: Some("sleep 120".into()),
                command_while_selected: false,
                production: false,
                open_to_agents: true,
                agent_scan_limit: None,
                time_zone: None,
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
