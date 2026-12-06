//! Route middleware of the management API.

pub mod authenticate;

pub use authenticate::{Caller, authenticate_management};
