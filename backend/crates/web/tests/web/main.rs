//! Integration tests for the prieco_web library crate.
//!
//! `prieco_web` is re-exported as `web`, so tests reach the library as `crate::web::...`.
//!
//! Everything runs in a temp sandbox (see `support::init`).

#![allow(dead_code, unused_imports, unused_variables)]

pub use prieco_web as web;

mod support;

mod api_manage;
mod apis;
mod assets;
mod currency;
mod decentralized;
mod general;
mod goggles;
mod hand;
mod meaning;
mod pages;
mod rrf;
mod search;
mod server;
mod settings;
mod spell_check;
