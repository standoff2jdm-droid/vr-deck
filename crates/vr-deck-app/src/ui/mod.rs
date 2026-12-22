//! GTK4 + libadwaita native GUI & StatusNotifierItem system tray for VR Deck.

pub mod headset_art;
pub mod icons;
pub mod main_window;
pub mod rssi_window;
pub mod setup_wizard;
pub mod tab_games;
pub mod tab_headset;
pub mod tab_home;
pub mod tab_osc;
pub mod tab_perf;
pub mod tab_settings;
pub mod theme;
pub mod tray;
pub mod widgets;

pub use main_window::run_gui;
pub use rssi_window::run_rssi_gui;
