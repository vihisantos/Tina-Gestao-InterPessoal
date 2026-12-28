//! Infrastructure - database, telemetry, etc.

pub mod agent_audit_chain;
pub mod agent_credentials;
mod agent_crypto;
/// Gateway de execução auditada de trabalho de agentes (#56 + #61).
pub mod agent_execution;
mod agent_model_profile;
mod agent_permissions;
mod assignment;
pub mod audit;
/// Backup completo da instalação: exportar, validar e importar (#44).
pub mod backup;
/// Reporte de incapacidade e escalonamento ao supervisor (#31/#22).
pub mod capacity_report;
pub mod chat;
/// Ferramentas administrativas do chat e propostas persistidas.
pub mod chat_tools;
mod company;
mod db;
/// Delegação controlada registrada e acompanhável (#24).
pub mod delegation;
mod department;
mod employee;
mod employee_memory;
/// Execução experimental isolada de funcionários.
pub mod employee_runtime;
/// Revisão do responsável na execução: retenção e decisão (#158).
pub mod execution_review;
mod hierarchy;
/// Contratação por aprovação do proprietário (#31).
pub mod hiring;
mod hr_contracts;
mod hr_tools;
mod installation;
/// Extração supervisionada de aprendizados de memória via chat (#59).
pub mod memory_extraction;
/// Catálogo e testes sintéticos NVIDIA.
pub mod nvidia_evaluation;
mod operational_state;
mod performance;
/// Rascunhos de avaliação da Tina Central com fontes vivas (#60).
pub mod performance_draft;
mod position;
mod professional_records;
mod redis;
/// Roteamento de demanda por habilidade publicada e carga (#34).
pub mod routing;
/// Tarefas programadas persistentes e claim idempotente (#26/#30).
pub mod scheduled_tasks;
/// Biblioteca de habilidades reutilizáveis e sua ligação com a execução (#39).
pub mod skills;
mod telemetry;
/// Catálogo de aplicativos e controle de ferramentas por funcionário.
pub mod tool_access;

pub(crate) use audit::begin_owner_write;
pub(crate) use audit::begin_owner_write_immediate;
pub(crate) use audit::commit_owner_write;
pub(crate) use audit::commit_owner_write_checked;
pub(crate) use audit::record_denied_owner_audit_write;
pub use audit::SessionGuard;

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
