//! DeskNest core: data model, persistence, clock formatting, Pomodoro state
//! machine and dock geometry. Pure logic with no Win32 or UI dependencies.

pub mod clock;
pub mod models;
pub mod pomodoro;
pub mod store;
pub mod theme;
pub mod tiles;
