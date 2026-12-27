mod capabilities;
mod manager;
mod package;
pub(crate) mod web;

pub(crate) use manager::migrate_terminal_shell;
pub use manager::PluginManager;
