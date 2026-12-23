//! The engine of Kuvert: logging in, fetching, storing, reading and sending
//! mail, and asking the AI agent about it. Nothing here draws anything.

pub mod acp;
pub mod address;
pub mod agent;
pub mod ask;
pub mod calendar;
pub mod codes;
pub mod compose;
pub mod config;
pub mod engine;
pub mod files;
pub mod fuzzy;
pub mod graph;
pub mod html;
pub mod i18n;
pub mod imap;
pub mod links;
pub mod message;
pub mod oauth;
pub mod paper;
pub mod provider;
pub mod query;
pub mod remote;
pub mod safely;
pub mod secrets;
pub mod spell;
pub mod standard;
pub mod store;
pub mod trust;
pub mod when;

pub use i18n::{mails, size, sv, tr};
