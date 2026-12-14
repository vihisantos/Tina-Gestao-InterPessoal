//! Commands Tauri - comunicação frontend ↔ backend

pub mod auth;
pub mod company;
pub mod department;
pub mod employee;
pub mod memory;
pub mod performance;
pub mod position;

pub use auth::*;
pub use company::*;
pub use department::*;
pub use employee::*;
pub use memory::*;
pub use performance::*;
pub use position::*;
