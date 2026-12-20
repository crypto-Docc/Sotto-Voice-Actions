//! Only this standalone helper compiles the fixed keyboard action.
#![cfg_attr(all(windows,not(test)), windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
include!("mic_windows.rs");
