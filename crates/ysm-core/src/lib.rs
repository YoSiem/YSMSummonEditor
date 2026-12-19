//! Pure domain logic of the YSM Summon Editor.
//!
//! Nothing in this crate performs IO. The data layer (`ysm-data`) feeds it
//! snapshots and the UI drives it through [`session::EditSession`].

pub mod assistant;
pub mod commit;
pub mod effects;
pub mod evolution;
pub mod model;
pub mod random_group;
pub mod review;
pub mod save_plan;
pub mod scaling;
pub mod scaling_edit;
pub mod session;
pub mod skill_tooltip;
pub mod sql_script;
pub mod summon_creation;
pub mod tooltip;
pub mod value;

pub use rust_decimal::Decimal;
