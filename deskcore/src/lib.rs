//! `desktop`'s logic without a screen (ADR 0005 §1): the scene, damage, focus,
//! window moves and resizes, the chrome's geometry, and the scale. `desktop`
//! turns the kernel's input and the clients' `kai-surface 1` messages into calls
//! on [`desk::Desk`], carries out the [`desk::Effect`]s it answers with, and
//! draws what [`desk::Desk::take_damage`] says changed. Everything here is
//! tested on the host from recorded input.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod agent;
pub mod askcard;
pub mod catalog;
pub mod chat;
pub mod chrome;
pub mod clip;
pub mod clock;
pub mod compose;
pub mod damage;
pub mod desk;
pub mod effects;
pub mod files;
pub mod geom;
pub mod kept;
pub mod keymap;
pub mod keymaps;
pub mod lease;
pub mod models_wire;
mod monogram;
pub mod net_wire;
pub mod overlay;
pub mod paint;
pub mod paint_card;
pub mod paint_chat;
pub mod paint_pane;
pub mod paint_panel;
pub mod paint_preview;
pub mod paint_start;
pub mod paint_taskbar;
pub mod paint_tray;
pub mod panel;
pub mod panel_agents;
pub mod panel_wire;
pub mod reap;
pub mod running;
pub mod scale;
pub mod scrolled;
pub mod sends;
pub mod sendview;
pub mod server;
pub mod settings_wire;
pub mod start;
pub mod taskbar;
pub mod tray;
pub mod trusted;
pub mod upscale;
pub mod view;
pub mod warmth;
pub mod watch;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod clip_tests;

#[cfg(test)]
mod server_tests;

#[cfg(test)]
mod chrome_tests;
#[cfg(test)]
mod paint_sizes_tests;
#[cfg(test)]
mod paint_tests;
#[cfg(test)]
mod pane_tests;
#[cfg(test)]
mod start_agents_tests;
#[cfg(test)]
mod start_tests;

#[cfg(test)]
mod agent_tests;

#[cfg(test)]
mod files_tests;

#[cfg(test)]
mod lease_tests;

#[cfg(test)]
mod taskbar_tests;
