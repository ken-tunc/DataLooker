//! The commands a reader keeps beside a connection — a port forward, an SSH
//! tunnel — and the processes they become. Nothing here knows about Tauri or
//! about a database: it runs what it was handed and says when it ended.

mod session;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub use session::{login_shell, GroupKill, ShellExit, ShellRun, ShellStart};

/// How long after a command ended what it left may still be coming up: one that
/// backgrounds a tunnel, or `docker compose up -d`, ends before the port answers.
#[cfg(not(test))]
const STILL_COMING_UP: Duration = Duration::from_secs(30);
#[cfg(test)]
const STILL_COMING_UP: Duration = Duration::from_secs(2);

/// What is running, by connection; a connection runs one command.
#[derive(Default)]
pub struct ShellRegistry {
    running: Mutex<HashMap<String, Arc<ShellRun>>>,
    /// The command that last ended well, by the port it was to forward: one
    /// like `ssh -f` leaves its tunnel there with no run to show for it.
    left: Mutex<HashMap<u16, Arc<Left>>>,
}

/// What a command that ended well may have left running.
pub struct Left {
    pub command: String,
    /// The run's own, since the reader can ask for it until it is taken out.
    for_agent: Arc<AtomicBool>,
    since: Instant,
}

impl Left {
    fn new(command: String, for_agent: Arc<AtomicBool>) -> Self {
        Self {
            command,
            for_agent,
            since: Instant::now(),
        }
    }

    pub fn is_for_agent(&self) -> bool {
        self.for_agent.load(Ordering::Relaxed)
    }
}

impl ShellRegistry {
    pub fn get(&self, connection_id: &str) -> Option<Arc<ShellRun>> {
        self.running.lock().unwrap().get(connection_id).cloned()
    }

    /// `false` when the connection already has a run. The caller should kill
    /// the rejected run's group: dropping it reaps only the shell.
    pub fn insert(&self, run: Arc<ShellRun>) -> bool {
        let mut running = self.running.lock().unwrap();
        if running.contains_key(&run.connection_id) {
            return false;
        }
        running.insert(run.connection_id.clone(), run);
        true
    }

    /// Only if it is still the one registered, so a run that ended does not
    /// evict its successor.
    pub fn remove_run(&self, connection_id: &str, run_id: &str) -> Option<Arc<ShellRun>> {
        let mut running = self.running.lock().unwrap();
        match running.get(connection_id) {
            Some(run) if run.id == run_id => running.remove(connection_id),
            _ => None,
        }
    }

    pub fn take_all(&self) -> Vec<Arc<ShellRun>> {
        self.running
            .lock()
            .unwrap()
            .drain()
            .map(|(_, run)| run)
            .collect()
    }

    /// Those expected to forward `port` on this machine.
    pub fn forwarding(&self, port: u16) -> Vec<Arc<ShellRun>> {
        self.running
            .lock()
            .unwrap()
            .values()
            .filter(|run| run.local_port == Some(port))
            .cloned()
            .collect()
    }

    /// Whether an agent's command is up, or left something.
    pub fn any_for_agent(&self) -> bool {
        // In this order, since a run that ends is put in `left` before it is
        // taken out of `running`.
        self.running
            .lock()
            .unwrap()
            .values()
            .any(|run| run.is_for_agent())
            || self
                .left
                .lock()
                .unwrap()
                .values()
                .any(|left| left.is_for_agent())
    }

    pub fn leave(&self, port: u16, left: Left) {
        self.left.lock().unwrap().insert(port, Arc::new(left));
    }

    pub fn left_on(&self, port: u16) -> Option<Arc<Left>> {
        self.left.lock().unwrap().get(&port).cloned()
    }

    /// For a port found with nothing on it since `seen` was read. What another
    /// command has left there meanwhile stays, and so does what may yet come up.
    pub fn forget_left(&self, port: u16, seen: &Arc<Left>) {
        let mut left = self.left.lock().unwrap();
        let same = left.get(&port).is_some_and(|left| Arc::ptr_eq(left, seen));
        if same && seen.since.elapsed() >= STILL_COMING_UP {
            left.remove(&port);
        }
    }

    pub fn running(&self) -> Vec<String> {
        self.running.lock().unwrap().keys().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_command_to_a_connection() {
        let registry = ShellRegistry::default();
        assert!(registry.insert(ShellRun::for_registry_test("c1")));
        assert!(registry.get("c1").is_some());
        assert!(registry.get("c2").is_none());
        assert!(!registry.insert(ShellRun::for_registry_test("c1")));
    }

    #[test]
    fn removing_leaves_nothing_running() {
        let registry = ShellRegistry::default();
        let run = ShellRun::for_registry_test("c1");
        registry.insert(run.clone());

        assert!(registry.remove_run("c1", &run.id).is_some());
        assert!(registry.get("c1").is_none());
        assert!(registry.remove_run("c1", &run.id).is_none());
    }

    #[test]
    fn a_finished_run_cannot_evict_the_one_that_replaced_it() {
        let registry = ShellRegistry::default();
        let first = ShellRun::for_registry_test("c1");
        registry.insert(first.clone());
        registry.remove_run("c1", &first.id);
        let second = ShellRun::for_registry_test("c1");
        registry.insert(second.clone());

        assert!(registry.remove_run("c1", &first.id).is_none());
        assert!(registry.get("c1").is_some());
        assert!(registry.remove_run("c1", &second.id).is_some());
    }

    #[test]
    fn taking_them_all_leaves_none() {
        let registry = ShellRegistry::default();
        registry.insert(ShellRun::for_registry_test("c1"));
        registry.insert(ShellRun::for_registry_test("c2"));

        assert_eq!(registry.take_all().len(), 2);
        assert!(registry.running().is_empty());
    }

    #[test]
    fn what_was_left_since_a_port_was_knocked_on_is_not_forgotten() {
        let registry = ShellRegistry::default();
        let left = || Left {
            since: Instant::now()
                .checked_sub(STILL_COMING_UP)
                .expect("a clock that has run for longer"),
            ..Left::new("ssh -f".into(), Arc::new(AtomicBool::new(true)))
        };
        registry.leave(5432, left());
        let seen = registry.left_on(5432).unwrap();

        registry.leave(5432, left());
        registry.forget_left(5432, &seen);
        let since = registry.left_on(5432).unwrap();
        assert!(registry.any_for_agent());

        registry.forget_left(5432, &since);
        assert!(registry.left_on(5432).is_none());
        assert!(!registry.any_for_agent());
    }

    #[test]
    fn running_names_every_connection_with_a_command_up() {
        let registry = ShellRegistry::default();
        registry.insert(ShellRun::for_registry_test("c1"));
        registry.insert(ShellRun::for_registry_test("c2"));

        let mut running = registry.running();
        running.sort();
        assert_eq!(running, ["c1", "c2"]);
    }
}
