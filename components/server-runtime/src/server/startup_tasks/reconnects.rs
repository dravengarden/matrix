//! Which Machines have a new connection that nobody has looked at.
use std::collections::HashMap;
use std::sync::{Arc, Weak};
use std::time::Duration;

use tokio::time::Instant;

use crate::remote_runtime::{RemoteRuntime, notice_recovery::Look};
use crate::runtime_router::RuntimeRouter;

/// By Machine: its connection.
#[derive(Default)]
pub(in crate::server) struct Reconnects(HashMap<String, Connection>);

struct Connection {
    runtime: Weak<RemoteRuntime>,
    /// When to look at it, unless that is done.
    at: Option<Instant>,
    look: Look,
}

impl Reconnects {
    /// The Machines to look at now. Each connection has a runtime of its own.
    pub(in crate::server) fn due(
        &mut self,
        router: &RuntimeRouter,
    ) -> Vec<(String, Arc<RemoteRuntime>)> {
        let connected = router.connections();
        self.0
            .retain(|machine, _| connected.iter().any(|(id, _)| id == machine));
        let now = Instant::now();
        let mut due = Vec::new();
        for (machine, runtime) in connected {
            let connection = Arc::downgrade(&runtime);
            let known = self.0.get(&machine);
            if known.is_none_or(|known| !known.runtime.ptr_eq(&connection)) {
                let new = Connection {
                    runtime: connection,
                    at: Some(now),
                    look: Look::default(),
                };
                self.0.insert(machine.clone(), new);
            }
            if self.0[&machine].at.is_some_and(|at| at <= now) {
                due.push((machine, runtime));
            }
        }
        due
    }

    /// Where the looks at one of [`Self::due`] stand.
    pub(in crate::server) fn look(&mut self, machine: &str) -> &mut Look {
        &mut self.0.get_mut(machine).expect("it is due").look
    }

    /// `again`: when to look once more, if something is left. A connection that came
    /// meanwhile is still new.
    pub(in crate::server) fn looked(&mut self, machine: &str, again: Option<Duration>) {
        if let Some(connection) = self.0.get_mut(machine) {
            connection.at = again.map(|wait| Instant::now() + wait);
        }
    }

    /// Look at each connection again from the beginning, also at one that had nothing left.
    pub(in crate::server) fn look_again(&mut self) {
        let now = Instant::now();
        for connection in self.0.values_mut() {
            connection.at = Some(now);
            connection.look = Look::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Hub;

    #[tokio::test(start_paused = true)]
    async fn delivery_a1_each_connection_is_looked_at_until_nothing_is_left() {
        let router = RuntimeRouter::new();
        let connect = |machine: &str| {
            let runtime = RemoteRuntime::for_test(Hub::new(), Vec::new());
            router.install(machine.to_owned(), runtime);
        };
        let mut machines = Reconnects::default();
        let due = |machines: &mut Reconnects| {
            let due = machines.due(&router).into_iter();
            let mut due: Vec<_> = due.map(|(machine, _)| machine).collect();
            due.sort();
            due
        };
        assert_eq!(due(&mut machines), [""; 0]);

        connect("one");
        connect("other");
        assert_eq!(due(&mut machines), ["one", "other"]);
        machines.looked("other", None);
        machines.looked("one", Some(Duration::from_secs(5)));
        assert_eq!(due(&mut machines), [""; 0]);
        tokio::time::advance(Duration::from_secs(5)).await;
        assert_eq!(due(&mut machines), ["one"]);
        machines.looked("one", None);
        tokio::time::advance(Duration::from_secs(3600)).await;
        assert_eq!(due(&mut machines), [""; 0]);

        // It connects again while the last connection is still looked at.
        connect("other");
        assert_eq!(due(&mut machines), ["other"]);
        connect("other");
        machines.looked("other", None);
        assert_eq!(due(&mut machines), ["other"]);

        // A worker of one of them left something.
        machines.looked("other", None);
        assert_eq!(due(&mut machines), [""; 0]);
        machines.look_again();
        assert_eq!(due(&mut machines), ["one", "other"]);
        machines.looked("one", None);

        // One that is away has nothing to say, and is new when it comes back.
        machines.looked("other", None);
        router.remove("one");
        assert_eq!(due(&mut machines), [""; 0]);
        connect("one");
        assert_eq!(due(&mut machines), ["one"]);
    }
}
