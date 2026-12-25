//! Tina Core - Coordenação central
//!
//! O núcleo da Tina responsável por orquestrar todos os componentes
//! e coordenar as operações entre eles.

pub mod assignment;
pub mod authorization;
pub mod capacity_report;
pub mod company;
pub mod delegation;
pub mod department;
pub mod employee;
pub mod execution_review;
pub mod execution_sandbox;
pub mod hierarchy;
pub mod hiring;
pub mod installation;
pub mod key_recovery;
pub mod memory;
pub mod operational_state;
pub mod owner_auth;
pub mod performance;
pub mod position;
pub mod prontuario;
pub mod routing;
mod scheduler;
mod tina;

pub use assignment::*;
pub use capacity_report::*;
pub use company::*;
pub use delegation::*;
pub use department::*;
pub use employee::*;
pub use execution_review::*;
pub use hierarchy::*;
pub use hiring::*;
pub use installation::*;
pub use memory::*;
pub use operational_state::*;
pub use position::*;
pub use routing::*;
pub use scheduler::*;
pub use tina::*;
