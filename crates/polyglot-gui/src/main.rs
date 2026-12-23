//! Polyglot main.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    polyglot_gui::run();
}
