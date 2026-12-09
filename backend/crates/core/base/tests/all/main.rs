//! All prieco_core_base integration tests in ONE binary (linking every tests/*.rs
//! separately took most of the test build time).
//! set_up.rs stays its own binary: it sets process wide env/cwd for the wizard.

mod common;

mod helpers;
mod types_and_constants;
mod work;
