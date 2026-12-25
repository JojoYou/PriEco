//! # PriEco Web
//!
//! Everything served by the PriEco website. Started by `prieco_rs`.
//!
//! * [server] - Rocket server: headers, routes, assets.
//! * [routes] - Rocket endpoints.
//! * [modules] - Settings shared by pages.
//! * [functions] - Search endpoint, widgets and remote APIs. Index search is in [prieco_core::search].

pub mod server;

/// Rocket endpoints.
pub mod routes {
    pub mod apis;
    pub mod assets;
    pub mod cse;
    pub mod mcp;
    pub mod pages;
    pub mod stats_tree;
    pub mod tier;

    /// Search Quality Benchmark
    pub mod benchmark_r;
}

/// Settings shared by pages.
pub mod modules {
    pub mod settings;
}

/// Search pipeline and everything around it.
pub mod functions {
    pub mod general;
    pub mod search_endpoint;

    /// Extra search features.
    pub mod additional {
        pub mod ip_widget;
        pub mod spell_check;
    }

    /// Results from other services.
    pub mod remote_api {
        pub mod currency;
        pub mod img;
        pub mod news;
        pub mod video;
        pub mod yadore;
    }

    /// Search API.
    pub mod api {
        pub mod manage;
    }
}
