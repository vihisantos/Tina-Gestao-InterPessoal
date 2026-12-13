//! Infrastructure - database, telemetry, etc.

pub mod agent_audit_chain;
pub mod agent_credentials;
mod agent_crypto;
mod agent_model_profile;
mod agent_permissions;
mod assignment;
pub mod audit;
pub mod chat;
mod company;
mod db;
mod department;
mod employee;
mod employee_memory;
mod hierarchy;
mod installation;
mod operational_state;
mod performance;
mod position;
mod professional_records;
mod redis;
mod telemetry;

pub(crate) use audit::begin_owner_write;
pub(crate) use audit::begin_owner_write_immediate;
pub(crate) use audit::commit_owner_write;
pub(crate) use audit::record_denied_owner_audit_write;

pub use agent_model_profile::*;
pub use assignment::*;
pub use company::*;
pub use db::*;
pub use department::*;
pub use employee::*;
pub use employee_memory::*;
pub use hierarchy::*;
pub use installation::*;
pub use operational_state::*;
pub use performance::*;
pub use position::*;
pub use professional_records::*;
pub use redis::*;
pub use telemetry::*;

pub mod migration_repair;
