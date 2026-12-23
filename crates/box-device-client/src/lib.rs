//! Host-side client for communicating with `device-server` over forwarded TCP.

pub mod agent;

mod client;
mod error;

#[cfg(test)]
mod tests;

pub use client::{RemoteClient, UiUpdate};
pub use error::RemoteError;
