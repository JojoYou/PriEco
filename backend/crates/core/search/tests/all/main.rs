//! All prieco_core_search integration tests in ONE binary.
//!
//! Everything runs in a temp sandbox (see `support::init`).

#![allow(dead_code, unused_imports, unused_variables)]

mod support;

mod decentralized;
mod discover;
mod goggles;
mod hand;
mod meaning;
mod rrf;
mod search_db;
