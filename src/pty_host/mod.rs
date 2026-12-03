pub mod budget;
pub mod client;
pub mod codec;
pub mod control;
pub mod discovery;
pub mod disk_history;
pub mod engine;
pub mod executable;
pub mod fixture_cleanup;
pub mod generation;
pub mod observations;
pub(crate) mod profile;
pub mod retention;
pub mod runtime;
pub mod server;
pub mod shell_integration;
pub mod wire;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod runtime_tests;

#[cfg(test)]
mod socket_tests;
