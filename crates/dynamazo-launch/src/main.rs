//! `dynamazo-launch`: the "PhotoCraft (Dynamazo linked)" shortcut (BUILD_PLAN §1). All logic lives in the
//! shared `azo_link::launcher`: if a linked PhotoCraft already runs, only Dynamazo starts; otherwise
//! PhotoCraft starts linked, then every installed azo app in the tray.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    azo_link::launcher::main(&azo_link::DYNAMAZO, Vec::new());
}
