//! For one guest run only: the last words of each line, kept in memory.
use std::{collections::VecDeque, sync::Mutex, time::SystemTime};
static LAST: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
pub fn note(what: String) {
    let at = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    let mut last = LAST.lock().unwrap();
    if last.len() >= 60 {
        last.pop_front();
    }
    last.push_back(format!("{:.3} {what}", at.as_secs_f64()));
}
pub fn all() -> Vec<String> {
    LAST.lock().unwrap().drain(..).collect()
}
