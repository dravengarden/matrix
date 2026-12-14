use super::*;
use parking_lot::Mutex;
use std::{collections::VecDeque, sync::LazyLock, time::Instant};

#[derive(Default, Clone, serde::Serialize)]
pub(super) struct Cost {
    pub kinds: BTreeSet<&'static str>,
    pub bytes: usize,
    pub nodes: usize,
    pub rows: usize,
    pub cards: usize,
    pub expanded: usize,
    pub heavy: usize,
    pub page: bool,
}
#[derive(Default, Clone)]
struct Program {
    count: usize,
    cost: Cost,
    pages: BTreeMap<String, usize>,
}
#[derive(Default)]
pub(crate) struct Budget(Mutex<Program>);
type Window = VecDeque<(Instant, usize, usize)>;
static WINDOWS: LazyLock<Mutex<BTreeMap<String, Window>>> = LazyLock::new(Default::default);
fn retry(w: &Window, now: Instant, count: usize, nodes: usize) -> u64 {
    let mut qs = count;
    let mut ns = nodes;
    let mut delay = 0;
    for &(t, q, n) in w.iter().rev() {
        let age = now.duration_since(t).as_secs();
        if age < 60 {
            qs += q;
            if qs > 60 {
                delay = delay.max(60 - age)
            }
        }
        ns += n;
        if ns > 2000 {
            delay = delay.max(300 - age)
        }
    }
    delay
}
impl Budget {
    pub(super) fn reserve(
        &self,
        session: &str,
        plans: &[Result<Plan>],
    ) -> std::result::Result<(), Value> {
        let mut guard = self.0.lock();
        let mut p = guard.clone();
        let mut windows = WINDOWS.lock();
        let now = Instant::now();
        windows.retain(|_, w| {
            while w
                .front()
                .is_some_and(|(t, _, _)| now.duration_since(*t).as_secs() >= 300)
            {
                w.pop_front();
            }
            !w.is_empty()
        });
        let w = windows.entry(session.to_owned()).or_default();
        let mut page_loop = false;
        p.count += plans.len();
        for plan in plans.iter().flatten() {
            let c = &plan.cost;
            p.cost.kinds.extend(&c.kinds);
            p.cost.bytes += c.bytes;
            p.cost.nodes += c.nodes;
            p.cost.rows += c.rows;
            p.cost.cards += c.cards;
            p.cost.expanded += c.expanded;
            p.cost.heavy += c.heavy;
            if c.page {
                let pages = p.pages.entry(plan.hash.clone()).or_default();
                *pages += 1;
                page_loop |= *pages > 2;
            }
        }
        let c = &p.cost;
        let nodes = c.nodes - guard.cost.nodes;
        let too_large = p.count > 10
            || c.kinds.len() > 6
            || c.bytes > 49152
            || c.nodes > 300
            || c.rows > 64
            || c.cards > 16
            || c.expanded > 48
            || c.heavy > 2;
        let delay = retry(w, now, plans.len(), if too_large { 0 } else { nodes });
        if delay > 0 {
            return Err(json!({"error":"rate_limited","status":429,"Retry-After":delay}));
        }
        guard.count = p.count;
        w.push_back((now, plans.len(), if too_large { 0 } else { nodes }));
        if page_loop {
            return Err(json!({"error":"E-PAGE-LOOP","hint":"narrow where using refine"}));
        }
        if too_large {
            return Err(problem(EXPENSIVE));
        }
        *guard = p;
        Ok(())
    }
}
