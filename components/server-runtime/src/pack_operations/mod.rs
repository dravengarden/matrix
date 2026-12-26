//! Inactive operation host. Only trusted ingress builds a request and grants
//! access. A returned value conveys no authority to perform an action.
pub mod contract;
mod descriptor;
mod reply;
mod rows;
mod turn;

#[cfg(test)]
mod tests;
