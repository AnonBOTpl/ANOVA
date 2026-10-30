//! Entry point. The window is created in `anova_lib::run`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    anova_lib::run();
}
