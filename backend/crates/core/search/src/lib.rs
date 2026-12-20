//! # PriEco Core Search
//!
//! Searching the index of this node and of peers.
//!
//! * [answer] - Best sentence of the top results.
//! * [search_db] - Index search: Tantivy + vectors, reranking, peers.
//! * [ranking] - Ranking and query understanding.
//! * [decentralized] - Peers find each other and search each other's index over Iroh.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2025-09-20
//! * Last Modified: 2026-12-09

pub mod answer;
pub mod decentralized;
pub mod search_db;

/// Ranking and query understanding.
pub mod ranking {
    pub mod hand;
    pub mod rrf;

    /// Query understanding: intent, entities, synonyms.
    pub mod meaning {
        pub mod call;
        pub mod entities;
        pub mod intent;
        pub mod optimize;
    }

    pub mod goggles;
}
