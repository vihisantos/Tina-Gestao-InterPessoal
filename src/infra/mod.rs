//! Infrastructure - database, telemetry, etc.

mod agent_model_profile;
mod assignment;
pub mod audit;
pub mod chat;
/// Ferramentas administrativas do chat e propostas persistidas.
pub mod chat_tools;
mod company;
mod db;
mod department;
mod employee;
/// Execução experimental isolada de funcionários.
pub mod employee_runtime;
mod hierarchy;
mod hr_contracts;
mod hr_tools;
mod installation;
/// Catálogo e testes sintéticos NVIDIA.
pub mod nvidia_evaluation;
mod position;
mod redis;
mod telemetry;
/// Catálogo de aplicativos e controle de ferramentas por funcionário.
pub mod tool_access;

pub(crate) use audit::begin_owner_write;
pub(crate) use audit::commit_owner_write;
pub(crate) use audit::record_denied_owner_audit_write;

pub use agent_model_profile::*;
pub use assignment::*;
pub use company::*;
pub use db::*;
pub use department::*;
pub use employee::*;
pub use hierarchy::*;
pub use installation::*;
pub use position::*;
pub use redis::*;
pub use telemetry::*;

pub mod migration_repair;
