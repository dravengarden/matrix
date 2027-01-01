//! Let unrelated sessions pass a worker exit. An admitted command survives
//! the controller task, so its place belongs to the broker, not the socket.
use super::{Broker, CORE_COMMAND_QUEUE_CAPACITY, CoreCommand, wrap_up::PendingCoreCommandGuard};
use std::{
    collections::{HashSet, VecDeque},
    sync::Arc,
};
use tokio::sync::{mpsc, watch};

const MAX_SLEEPING: usize = 4;
type Item = (u64, CoreCommand, PendingCoreCommandGuard);

#[derive(Default)]
struct Active {
    sleeping: HashSet<String>,
    // A machine-wide command is a barrier even across a reconnect.
    ordinary: bool,
}

pub(super) struct Running(watch::Sender<Active>);

impl Default for Running {
    fn default() -> Self {
        Self(watch::Sender::new(Active::default()))
    }
}

struct Permit {
    broker: Arc<Broker>,
    sleeping: Option<String>,
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.broker.running_commands.0.send_modify(|active| {
            if let Some(id) = &self.sleeping {
                active.sleeping.remove(id);
            } else {
                active.ordinary = false;
            }
        });
    }
}

impl Active {
    fn pick(&self, waiting: &VecDeque<Item>) -> Option<usize> {
        if self.ordinary {
            return None;
        }
        let mut skipped = HashSet::new();
        for (i, (_, cmd, _)) in waiting.iter().enumerate() {
            let Some(id) = cmd.session_id() else {
                return (i == 0 && self.sleeping.is_empty()).then_some(i);
            };
            if self.sleeping.contains(id) || !skipped.insert(id) {
                continue;
            }
            if matches!(cmd, CoreCommand::HibernateSession { .. })
                && self.sleeping.len() >= MAX_SLEEPING
            {
                continue;
            }
            return Some(i);
        }
        None
    }
}

fn claim(broker: &Arc<Broker>, waiting: &mut VecDeque<Item>) -> Option<(Item, Permit)> {
    let mut result = None;
    broker.running_commands.0.send_if_modified(|active| {
        let Some(i) = active.pick(waiting) else {
            return false;
        };
        let item = waiting.remove(i).expect("selected command");
        let sleeping = if let CoreCommand::HibernateSession { session_id, .. } = &item.1 {
            active.sleeping.insert(session_id.clone());
            Some(session_id.clone())
        } else {
            active.ordinary = true;
            None
        };
        result = Some((
            item,
            Permit {
                broker: broker.clone(),
                sleeping,
            },
        ));
        true
    });
    result
}

pub(super) fn spawn_core_command_loop(
    broker: Arc<Broker>,
) -> (mpsc::Sender<Item>, tokio::task::JoinHandle<()>) {
    let (tx, mut rx) = mpsc::channel(CORE_COMMAND_QUEUE_CAPACITY);
    let task = tokio::spawn(async move {
        let mut changed = broker.running_commands.0.subscribe();
        let mut waiting = VecDeque::new();
        loop {
            // Subscribe before looking for work so even a very quick exit
            // wakes a full queue. Never spawn a task merely to wait for a slot.
            changed.borrow_and_update();
            if let Some(((lease, command, guard), permit)) = claim(&broker, &mut waiting) {
                let background = permit.sleeping.is_some();
                let job = tokio::spawn(super::COMMAND_LEASE.scope(lease, async move {
                    super::ENSURE_INGRESS_SEQ
                        .scope(
                            guard.ensure_seq,
                            super::handle_core_command(&permit.broker, command),
                        )
                        .await;
                    drop(guard);
                    drop(permit);
                }));
                if !background {
                    let _ = job.await;
                }
                continue;
            }
            tokio::select! {
                _=changed.changed()=>{},
                item=rx.recv(), if waiting.len()<CORE_COMMAND_QUEUE_CAPACITY=>{
                    let Some(item)=item else {return};
                    waiting.push_back(item);
                }
            }
        }
    });
    (tx, task)
}
