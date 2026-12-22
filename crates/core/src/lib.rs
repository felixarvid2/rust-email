//! The engine of Kuvert: logging in, fetching, storing, reading and sending
//! mail, and asking the AI agent about it. Nothing here draws anything.

pub mod address;
pub mod compose;
pub mod config;
pub mod files;
pub mod html;
pub mod i18n;
pub mod links;
pub mod message;
pub mod oauth;
pub mod provider;
pub mod query;
pub mod remote;
pub mod secrets;
pub mod store;
pub mod trust;
pub mod when;

pub use i18n::{mails, size, sv, tr};
