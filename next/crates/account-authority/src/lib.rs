//! One actor per account: it alone says whether something may be sent for it.
//!
//! `rules` is pure: state, policy, time and an operation in, a new state and an
//! answer out. It also builds as Wasm, for replay. `native` holds the states,
//! stores each change before it counts, and does the last look directly before
//! the first byte. Only its answer lets anything out.
//!
//! No Provider is named here. What an account needs is its [`Policy`].
//!
//! Stopping a turn and answering a question of a running one do not ask here:
//! a hold lets running turns go on.
#[cfg(not(target_arch = "wasm32"))]
mod native;
mod policy;
mod replay;
mod rules;
mod state;

#[cfg(not(target_arch = "wasm32"))]
pub use native::{Authority, Clock, Failed, Lease, Sent, Store, Stream, Taken};
pub use policy::{Alone, Aside, Extra, Lift, Limits, Place, Points, Policy, SignalRule};
pub use replay::replay;
pub use rules::{Answer, Op, Reason, Refusal, apply};
pub use state::{
    Attempt, Brake, By, Carried, CarriedHold, CarriedSession, Charge, End, Entry, Hold, Import,
    ImportGate, Item, Kind, Leaving, Login, Now, Owner, Report, Reported, Round, Session, Signal,
    SignedIn, Stage, Stamp, State, Step, Used,
};
