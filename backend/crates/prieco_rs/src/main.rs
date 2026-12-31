//! # PriEco
//!
//! The PriEco node: website, search and background services in one binary.
//!
//! ## Architecture
//!
//! 1. [**Config**:][prieco_core::set_up] Loads config or asks set up questions.
//! 2. **Decentralization:** Starts Iroh endpoint and gossip, see [prieco_core::search::decentralized].
//! 3. [**Threads**:][thread_manager] Background services, each one can be turned off in config.
//!     * Blob import every minute.
//!     * Inserter every minute.
//!     * PageRank every 3 hours.
//!     * Mini crawler, only with `PRIECO_TICKET`.
//!     * Index updater every hour.
//! 4. [**Web server**:][prieco_web::server::build] Rocket, routes in [prieco_web::routes].
//!     * '/static' assets, '/docs' MkDocs and API docs.
//!
//! [Stop file][prieco_core::STOP_FILE] stops background loops.
//!
//! ## Metadata
//!
//! * **Author:** Roman Láncoš (<support@prieco.net>)
//! * **License:** AGPL-3.0
//! * Date Created: 2025-09-20
//! * Last Modified: 2026-12-31
//!
//! ## Planned Improvements
//!
//! - [ ] None

/*
  Set global allovator
  Reason: Default was insufficient for deallocating RAM from crawler HTTP connections
  This one is modern
*/
#[cfg(not(target_env = "msvc"))]
use tikv_jemallocator::Jemalloc;
use tokio::{
    runtime::Runtime,
    signal::unix::{SignalKind, signal},
};
#[cfg(not(target_env = "msvc"))]
#[global_allocator]
static GLOBAL: prieco_core::work::CountingAlloc<Jemalloc> =
    prieco_core::work::CountingAlloc(Jemalloc);

static IROH_NODE: OnceLock<(Gossip, Router, TopicId)> = OnceLock::new();

/*
  Import system libraries
*/
use std::{
    path::Path,
    process::exit,
    str::FromStr,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{sleep, spawn},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/*
  Import external libraries
*/
use env_logger::Env;
use fjall::PersistMode;
use iroh::{Endpoint, PublicKey, SecretKey, endpoint::presets::N0, protocol::Router};
use iroh_gossip::{ALPN, Gossip, TopicId};
use once_cell::sync::Lazy;
#[cfg(feature = "cuda")]
use ort::ExecutionProvider;
use ort::{Environment, GraphOptimizationLevel, Session, SessionBuilder};
use rocket::{fairing::AdHoc, main};
use tokenizers::{PaddingDirection, PaddingParams, PaddingStrategy, Tokenizer};

/*
  Import own libraries
*/
use prieco_benchmark as benchmark;
use prieco_blob as blob;
use prieco_core::{
    ANALYTICS, EMBED_MODEL, EmbeddingService, PRIECO_BLOBS, PRIECO_CONFIG, PRIECO_META, STOP_FILE,
    TANTIVY_WRITER, VECTOR_EMBEDDING_TOKENIZER, colors, get_datetime, icons,
    search::decentralized::{
        IROH_ENDPOINT, PROFILE_CACHE, SearchProtocol, Ticket, build_node_profile, get_iroh_secret,
        gossip_sync,
    },
};
use prieco_insert::{
    db_insert,
    reindex::{self, REINDEX_FILE},
    update::UpdateEngine,
    updates::{ai_blocklist::AiBlocklistUpdate, no_domain::NoDomainUpdate},
};
use prieco_mini_crawler::mini_crawler;
use prieco_pagerank as pagerank;
use prieco_web::{
    functions::api::manage::{flush, flush_loop, purge_free_loop},
    server,
};

/// Starts PriEco.
///
/// Launches decentralization, background tasks, [thread_manager] and the Rocket web server.
///
/// # Returns
///
/// `Err` if Rocket fails to launch.
///
/// # Panics
///
/// If config or embedding model can't be loaded.
#[main]
#[allow(clippy::result_large_err)]
async fn main() -> Result<(), rocket::Error> {
    // Disable foster parenting warning
    env_logger::Builder::from_env(Env::default().default_filter_or("warn"))
        .filter_module("html5ever", log::LevelFilter::Error)
        .filter_module("markup5ever", log::LevelFilter::Error)
        .filter_module(
            "primp::async_impl::h2_client::pool",
            log::LevelFilter::Error,
        )
        .init();

    // Load .env
    match dotenvy::from_path("backend/.env") {
        Ok(_) => {}
        Err(e) if e.not_found() => {
            println!(
                "{} {}No backend/.env, using environment only{}",
                get_datetime(),
                colors::YELLOW,
                colors::RESET
            );
        }
        Err(e) => {
            eprintln!(
                "{} {}Failed loading .env file!{} {}",
                get_datetime(),
                colors::RED,
                colors::RESET,
                e
            );
            exit(1);
        }
    }

    // Print banner
    println!(
        "{}
     ____  ____  _  _____ ____ ____
    /  __\\/  __\\/ \\/  __//   _Y  _ \\
    |  \\/||  \\/|| ||  \\  |  / | / \\|
    |  __/|    /| ||  /_ |  \\_| \\_/|
    \\_/   \\_/\\_\\\\_/\\____\\\\____|____/
    {}",
        colors::GREEN,
        colors::RESET
    );
    println!("Info:");
    println!(
        "{}: Blob storage\n{}: Database inserter\n{}: Pagerank\n{}: Mini crawler\n{}: Updater\n",
        icons::BLOB,
        icons::DB_INSERT,
        icons::PAGERANK_ICON,
        icons::MINI_CRAWLER_ICON,
        icons::INDEX_UPDATER
    );

    // Load config
    let _ = PRIECO_CONFIG;

    // Vector Embeding
    let handover = std::env::var("PRIECO_HANDOVER").is_ok_and(|v| v == "1");
    let gpu_early = !handover || std::env::var("PRIECO_HANDOVER_GPU").as_deref() != Ok("late");
    let new_embedding_service = || {
        PRIECO_CONFIG.enable_web_server.then(|| EmbeddingService {
            tokenizer: Arc::new(tokio::sync::Mutex::new(create_tokenizer())),
            model: Arc::new(tokio::sync::Mutex::new(create_embeder())),
        })
    };
    let mut embedding_service = if gpu_early {
        new_embedding_service()
    } else {
        None
    };

    if handover {
        if gpu_early {
            Lazy::force(&prieco_core::RERANKER);
            Lazy::force(&prieco_core::VECTOR_CENTROPOIDS);
        }
        Lazy::force(&prieco_core::QU_PIPELINE);
        Lazy::force(&prieco_core::MATCHERS);
        Lazy::force(&prieco_core::PAGERANK);

        let _ = std::fs::write(HANDOVER_WARM_FILE, "");
        println!("Warm, waiting for {}", HANDOVER_GO_FILE);
        while !Path::new(HANDOVER_GO_FILE).exists() {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        let _ = std::fs::remove_file(HANDOVER_WARM_FILE);

        if !gpu_early {
            embedding_service = new_embedding_service();
            Lazy::force(&prieco_core::RERANKER);
            Lazy::force(&prieco_core::VECTOR_CENTROPOIDS);
        }
    }

    // Decentralization
    let iroh_secret_key: SecretKey = get_iroh_secret();
    let pub_key_bytes = *iroh_secret_key.public().as_bytes();

    tokio::spawn(async move {
        let peer_ticket_env = std::env::var("PRIECO_TICKET").unwrap_or_default();

        let iroh_endpoint: Endpoint = match Endpoint::builder(N0)
            .secret_key(iroh_secret_key)
            .bind()
            .await
        {
            Ok(endpoint) => endpoint,
            Err(e) => {
                eprintln!("{} Failed to start iroh! {}", get_datetime(), e);
                return;
            }
        };
        let _ = IROH_ENDPOINT.set(iroh_endpoint.clone());

        let iroh_gossip: Gossip = Gossip::builder().spawn(iroh_endpoint.clone());

        let Ok(my_profile) =
            tokio::task::spawn_blocking(move || build_node_profile(pub_key_bytes)).await
        else {
            eprintln!("{} Failed to build node profile!", get_datetime());
            return;
        };
        let search_protocol = SearchProtocol {
            profile: my_profile.clone(),
        };

        let iroh_router: Router = Router::builder(iroh_endpoint.clone())
            .accept(ALPN, iroh_gossip.clone())
            .accept(b"prieco-search/0", search_protocol)
            .spawn();
        let mut iroh_peers: Vec<PublicKey> = vec![];

        let mut iroh_topic_id = TopicId::from_bytes([23u8; 32]);
        if !peer_ticket_env.is_empty() {
            if let Ok(peer_ticket) = Ticket::from_str(&peer_ticket_env) {
                iroh_topic_id = peer_ticket.topic;

                for addr in peer_ticket.endpoints {
                    for ip in addr.ip_addrs() {
                        iroh_endpoint.add_external_addr(*ip).await;
                    }
                    iroh_peers.push(addr.id);
                }
                println!("Loaded peer ticket! Joining topic: {:?}", iroh_topic_id);
            } else {
                println!(
                    "{} Failed to parse the provided peer ticket.",
                    get_datetime()
                );
            }
        }

        let ticket = Ticket {
            topic: iroh_topic_id,
            endpoints: vec![iroh_endpoint.addr()],
        };

        println!("Your ticket to invite others is: {}", ticket);

        let _ = IROH_NODE.set((iroh_gossip.clone(), iroh_router, iroh_topic_id));

        if let Err(e) = gossip_sync(
            iroh_gossip,
            iroh_topic_id,
            iroh_peers,
            my_profile,
            PROFILE_CACHE.clone(),
        )
        .await
        {
            println!("{} Gossip sync failed: {}", get_datetime(), e);
        }
    });

    // Background tasks
    tokio::spawn(flush_loop());
    tokio::spawn(purge_free_loop());
    tokio::spawn(prieco_cse::cleanup_loop());

    // Spawn Thread Manager
    let _thread_handle = std::thread::spawn(move || {
        thread_manager();
    });

    // Analytics
    tokio::spawn(async { ANALYTICS.background_purge_task().await });

    // Launch Rocket web server
    if let Some(embedding_service) = embedding_service {
        // sends SIGUSR1 to Benchmark on "make benchmark"
        let benchmark_embedding = embedding_service.clone();
        tokio::spawn(async move {
            let mut benchmark_signal = match signal(SignalKind::user_defined1()) {
                Ok(s) => s,
                Err(e) => {
                    println!(
                        "{} {}Benchmark: Failed to listen for SIGUSR1: {}{}",
                        get_datetime(),
                        colors::RED,
                        e,
                        colors::RESET
                    );
                    return;
                }
            };

            while benchmark_signal.recv().await.is_some() {
                benchmark::run(&benchmark_embedding).await;
            }
        });

        let rocket_web =
            server::build(embedding_service).attach(AdHoc::on_shutdown("Flush DBs", move |_| {
                Box::pin(async move {
                    if let Some((gossip, router, topic)) = IROH_NODE.get() {
                        println!("Broadcasting offline status to peers...");
                        let offline_msg = serde_json::json!({
                            "offline": pub_key_bytes
                        });

                        if let Ok(payload) = serde_json::to_vec(&offline_msg)
                            && let Ok(ticket) = gossip.subscribe(*topic, vec![]).await
                        {
                            let (sender, _) = ticket.split();
                            let _ = sender.broadcast(payload.into()).await;
                        }

                        tokio::time::sleep(std::time::Duration::from_millis(200)).await;

                        if let Err(e) = router.shutdown().await {
                            eprintln!("{} Failed to shut down iroh router! {}", get_datetime(), e);
                        };
                    }

                    println!("Flushing Analytics to disk...");
                    ANALYTICS.flush();

                    println!("Flushing Fjall to disk...");
                    let _ = PRIECO_META.meta_db.persist(PersistMode::SyncAll);
                    if let Some(blobs) = Lazy::get(&PRIECO_BLOBS) {
                        println!("Flushing Blob DB to disk...");
                        let _ = blobs.blob_db.persist(PersistMode::SyncAll);
                    }

                    println!("Flushing Tantivy to disk...");
                    let _ = TANTIVY_WRITER.lock().commit();

                    println!("{}Shutdown!{}", colors::GREEN, colors::RESET);
                })
            }));

        rocket_web.launch().await?;
        println!("Flushing Polar billing events...");
        flush().await;
    } else {
        println!(
            "{}Web server was disabled in config!{}",
            colors::GREEN,
            colors::RESET
        );

        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                println!("Shutdown triggered by Ctrl+C.");
            }
            _ = async {
                loop {
                    if stop_requested() {
                        println!("Shutdown triggered by stop.txt");
                        break;
                    }

                    tokio::time::sleep(std::time::Duration::from_millis(3_000)).await;
                }
            } => {}
        }

        if let Some((gossip, router, topic)) = IROH_NODE.get() {
            println!("Broadcasting offline status to peers...");
            let offline_msg = serde_json::json!({
                "offline": pub_key_bytes
            });

            if let Ok(payload) = serde_json::to_vec(&offline_msg)
                && let Ok(ticket) = gossip.subscribe(*topic, vec![]).await
            {
                let (sender, _) = ticket.split();
                let _ = sender.broadcast(payload.into()).await;
            }

            tokio::time::sleep(std::time::Duration::from_millis(200)).await;

            if let Err(e) = router.shutdown().await {
                eprintln!("{} Failed to shut down iroh router! {}", get_datetime(), e);
            };
        }

        println!("Flushing Fjall to disk...");
        let _ = PRIECO_META.meta_db.persist(PersistMode::SyncAll);
        if let Some(blobs) = Lazy::get(&PRIECO_BLOBS) {
            println!("Flushing Blob DB to disk...");
            let _ = blobs.blob_db.persist(PersistMode::SyncAll);
        }

        println!("Flushing Tantivy to disk...");
        let _ = TANTIVY_WRITER.lock().commit();

        println!("{}Shutdown!{}", colors::GREEN, colors::RESET);
    }

    Ok(())
}

/// Runs enabled background services in their own threads and waits for them.
///
/// Inserter thread gets idle IO priority.
///
/// # Arguments
///
/// None
///
/// # Returns
///
/// When all threads stopped.
fn thread_manager() {
    // Initialize
    let _ = &*PRIECO_META;

    // Blob storage
    let blob_thread = if PRIECO_CONFIG.enable_blob_storage {
        Some(spawn(move || {
            while !stop_requested() {
                blob::run();
                sleep(Duration::from_mins(1));
            }
        }))
    } else {
        None
    };

    // Result database inserter
    let insert_thread = if PRIECO_CONFIG.enable_db_inserter {
        Some(spawn(move || {
            unsafe {
                libc::syscall(libc::SYS_ioprio_set, 1, 0, (3 << 13) | 7);
            }
            while !stop_requested() {
                if let Err(e) = db_insert::run() {
                    println!(
                        "{} {}Error inserting results: {}{}",
                        get_datetime(),
                        colors::RED,
                        e,
                        colors::RESET
                    );
                };
                sleep(Duration::from_mins(1));
            }
        }))
    } else {
        None
    };

    // Pagerank
    let pagerank_thread = if PRIECO_CONFIG.enable_pagerank {
        Some(spawn(move || {
            while !stop_requested() {
                pagerank::compute::run();
                sleep(Duration::from_hours(3));
            }
        }))
    } else {
        None
    };

    // Mini crawler
    let peer_ticket_env = std::env::var("PRIECO_TICKET").unwrap_or_default();
    let mini_crawler_thread = if !PRIECO_CONFIG.enable_mini_crawler
        || peer_ticket_env.is_empty()
        || PRIECO_CONFIG.worker_concurrent < 1
    {
        None
    } else {
        Some(spawn(move || {
            let rt = Runtime::new().expect("Failed to create Tokio runtime for mini crawler");
            while !stop_requested() {
                rt.block_on(async {
                    crate::mini_crawler::run().await;
                });
            }
        }))
    };

    // Index updater
    let updater_thread = if PRIECO_CONFIG.enable_index_updater {
        Some(spawn(move || {
            let mut engine = UpdateEngine::new();
            engine.add(Box::new(AiBlocklistUpdate::new()));
            engine.add(Box::new(NoDomainUpdate));

            while !stop_requested() {
                engine.run();
                sleep(Duration::from_secs(3600));
            }
        }))
    } else {
        None
    };

    // Tantivy reindex, once
    let reindex_thread = Path::new(REINDEX_FILE).exists().then(|| {
        spawn(move || {
            unsafe {
                libc::syscall(libc::SYS_ioprio_set, 1, 0, (3 << 13) | 7);
            }
            match reindex::run(
                &PRIECO_META.meta_ks,
                &format!("{}2", PRIECO_CONFIG.tantivy_path),
                stop_requested,
            ) {
                Ok(()) => {
                    let _ = std::fs::remove_file(REINDEX_FILE);
                }
                Err(e) => println!(
                    "{} {}Reindex failed: {}{}",
                    get_datetime(),
                    colors::RED,
                    e,
                    colors::RESET
                ),
            }
        })
    });

    if let Some(thread) = blob_thread {
        let _ = thread.join();
    }
    if let Some(thread) = reindex_thread {
        let _ = thread.join();
    }
    if let Some(thread) = insert_thread {
        let _ = thread.join();
    }
    if let Some(thread) = pagerank_thread {
        let _ = thread.join();
    }
    if let Some(thread) = mini_crawler_thread {
        let _ = thread.join();
    }
    if let Some(thread) = updater_thread {
        let _ = thread.join();
    }

    println!("{}Threads finished!{}", colors::GREEN, colors::RESET);
}

/* Helper functions */
/// Loads tokenizer of the embedding model with right padding.
///
/// Exits the process if it can't be loaded.
fn create_tokenizer() -> Tokenizer {
    let mut tokenizer: Tokenizer = match Tokenizer::from_bytes(VECTOR_EMBEDDING_TOKENIZER) {
        Ok(tokenizer) => tokenizer,
        Err(e) => {
            println!(
                "{} {}Main: Failed to create tokenizer: {}{}",
                get_datetime(),
                colors::RED,
                e,
                colors::RESET
            );
            exit(1);
        }
    };
    tokenizer.with_padding(Some(PaddingParams {
        strategy: PaddingStrategy::BatchLongest,
        direction: PaddingDirection::Right,
        pad_to_multiple_of: None,
        pad_id: 0,
        pad_type_id: 0,
        pad_token: "[PAD]".into(),
    }));

    tokenizer
}

/// Loads embedding model, on CUDA when the `cuda` feature is on.
///
/// Falls back to CPU if CUDA fails. Exits the process if model can't be loaded.
fn create_embeder() -> Session {
    let environment: Arc<Environment> = match Environment::builder()
        .with_name("embedder")
        .with_log_level(ort::LoggingLevel::Warning)
        .build()
    {
        Ok(env) => Arc::new(env),
        Err(e) => {
            println!(
                "{} {}Main: Failed to create env: {}{}",
                get_datetime(),
                colors::RED,
                e,
                colors::RESET
            );
            std::process::exit(1);
        }
    };

    let create_base_builder = || {
        let mut builder = SessionBuilder::new(&environment).unwrap();
        builder = builder
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .unwrap();
        builder = builder.with_parallel_execution(true).unwrap();
        builder
    };

    #[allow(unused_mut)]
    let mut session_builder = create_base_builder();

    #[cfg(feature = "cuda")]
    {
        session_builder = match session_builder
            .with_execution_providers([ExecutionProvider::CUDA(Default::default())])
        {
            Ok(builder) => {
                println!("CUDA Execution Provider registered for embeddings.");
                builder
            }
            Err(e) => {
                println!(
                    "{} {}Main: Failed to register CUDA for embeddings: {}{}\nFalling back to CPU.",
                    get_datetime(),
                    colors::RED,
                    e,
                    colors::RESET
                );
                create_base_builder()
            }
        };
    }

    match session_builder.with_model_from_file(EMBED_MODEL) {
        Ok(emb) => emb,
        Err(e) => {
            println!(
                "{} {}Main: Failed to create embeder: {}{}",
                get_datetime(),
                colors::RED,
                e,
                colors::RESET
            );
            exit(1);
        }
    }
}

/// Written by a `PRIECO_HANDOVER=1` start once models are loaded.
const HANDOVER_WARM_FILE: &str = "runtime/handover_warm.txt";
/// Lets a `PRIECO_HANDOVER=1` start open the stores, after the old instance exited.
const HANDOVER_GO_FILE: &str = "runtime/handover_go.txt";

/// Unix time of last [stop file][prieco_core::STOP_FILE] check.
static LAST_CHECK: AtomicU64 = AtomicU64::new(0);
/// Last result of the check.
static STOP_FLAG: AtomicBool = AtomicBool::new(false);

/// Checks if [stop file][prieco_core::STOP_FILE] exists, used for stopping threads.
///
/// File is checked at most once a second.
///
/// # Returns
///
/// True if threads should stop.
pub fn stop_requested() -> bool {
    if STOP_FLAG.load(Ordering::Relaxed) {
        return true;
    }

    let now = match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_secs(),
        Err(e) => {
            println!(
                "{} {}Error getting system time: {}{}",
                get_datetime(),
                colors::YELLOW,
                e,
                colors::RESET
            );
            return false;
        }
    };

    let last = LAST_CHECK.load(Ordering::Relaxed);
    if now - last >= 1 {
        let exists = Path::new(STOP_FILE).exists();
        STOP_FLAG.store(exists, Ordering::Relaxed);
        LAST_CHECK.store(now, Ordering::Relaxed);
    }

    STOP_FLAG.load(Ordering::Relaxed)
}
