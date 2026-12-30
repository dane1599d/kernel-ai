//! The model channel (ADR 0008 §6; P4 task 10): what `updated` decides about a
//! model, apart from the handles it decides with.
//!
//! - [`import`]: a model read from an attached disk, hashed as it streams and
//!   held to the signed `models` role before it is kept (`comp_models::check`);
//! - [`trial`]: `kai-modeltrial 1`, the record of a model chosen for the next
//!   restart, and the probation that keeps it or goes back to the model before;
//! - [`listing`]: `kai-models 1`, the list `updated` answers `models` with;
//! - [`asker`]: who may ask `updated` what.
//! - [`fetch`]: a model downloaded in the OS (P5 task 9): which targets fit,
//!   the one ask, and the job `kainet`'s verified download runs;
//! - [`offered`]: `kai-offers 1`, the targets `updated` answers `models
//!   offers` with, and whether each fits;
//! - [`osupdate`]: the person's `update`: a new release from the update disk;
//! - [`remove`]: `models remove`, the undo of a `model_fetch`, and when it may
//!   not.
//!
//! All are pure: `updated` reads the disk, writes the store through `fs`, and
//! asks `llm` for its health, and hands what it got to these.

#![no_std]

extern crate alloc;

pub mod asker;
pub mod fetch;
pub mod import;
pub mod listing;
pub mod offered;
pub mod osupdate;
pub mod remove;
pub mod trial;

pub use comp_models::Sha256;
