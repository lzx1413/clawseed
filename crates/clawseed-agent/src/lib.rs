//! Agent loop, tool dispatch, cost control, and cron engine for ClawSeed.
//!
//! The Agent is a registry — it holds `Vec<Box<dyn Tool>>`, `Vec<Box<dyn Hook>>`,
//! and `Vec<Box<dyn Hook>>`. Adding features only requires adding
//! entries to these vectors; the core code never changes.

pub mod agent;
pub mod agent_loop;
pub mod approval;
pub mod context;
pub mod cost;
pub mod cron;
pub mod dispatcher;
pub mod health;
pub mod history;
pub mod hooks;
pub mod identity;
pub mod knowledge;
mod knowledge_coordinator;
pub mod mcp;
pub use knowledge_coordinator::{EvalExtraction, EvalFact, extract_facts_for_eval};
pub mod observability;
pub mod observer;
pub mod parser;
pub mod persona;
pub mod personality;
pub mod platform;
pub mod prompt;
pub mod security;
pub mod skills;
pub mod tool_compat;
pub mod tool_registry;
pub mod tools;
pub mod user_model;
