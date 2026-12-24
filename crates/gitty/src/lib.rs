//! gitty: a fast terminal git client. The binary is a thin wrapper over [`run`].

pub mod askpass;
pub mod text;
pub mod dates;
pub mod editor;
pub mod textedit;
pub mod theme;
pub mod config;
pub mod exec;
pub mod external;
pub mod msg;
pub mod netjob;
pub mod workers;
pub mod write;
pub mod ui;
pub mod app;
pub mod input;
pub mod keymap;
pub mod term;
pub mod run;
pub use run::run;
