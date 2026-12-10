//! AniWorld Requests for Fliks: the H0melab Downloader's request page inside Fliks.
//! Users search only what the Downloader can deliver, pick language, subtitles and hoster,
//! and the Downloader writes the files into the Fliks libraries.

#[macro_use]
extern crate fliks_plugin_sdk;

pub mod client;
pub mod config;
pub mod db;
pub mod downloads;
pub mod error;
pub mod grants;
pub mod library;
pub mod ownership;
pub mod plan;
pub mod relevance;
pub mod routes;
pub mod sources;
pub mod store;
pub mod util;
pub mod worker;

use fliks_plugin_sdk::rt::{Budget, budgets};
use fliks_plugin_sdk::{HealthReport, HttpRequest, HttpResponse, Plugin};
use std::time::Duration;

fn budget(limit: Duration) -> Budget {
    Budget::new(Budget::host().cap(limit))
}

struct AniWorldRequests;

impl Plugin for AniWorldRequests {
    fn health() -> HealthReport {
        match fliks_plugin_sdk::db::query("SELECT 1 AS one", &[]) {
            Ok(_) => HealthReport { ok: true, detail: None },
            Err(e) => HealthReport { ok: false, detail: Some(e.message) },
        }
    }

    fn start() -> Result<(), String> {
        let applied = fliks_plugin_sdk::db::migrate(&db::MIGRATIONS).map_err(|e| format!("{}: {}", e.code, e.message))?;
        if !applied.is_empty() {
            info!("migrations applied: {}", applied.join(", "));
        }
        // Requests interrupted by a restart continue once their lease ends.
        worker::schedule_process(5_000);
        Ok(())
    }

    fn job(name: String, _job_id: String, _args: Option<String>) -> Result<(), String> {
        let budget = budget(budgets::JOB);
        match name.as_str() {
            "ProcessRequests" => worker::process_due(&budget).map_err(|e| e.message),
            "SyncQueue" => {
                grants::prune().map_err(|e| e.message)?;
                worker::sync(None).map(|_| ()).map_err(|e| e.message)
            }
            other => Err(format!("no handler registered for job \"{other}\"")),
        }
    }

    fn scheduled(key: String, _payload: String, _attempt: u32) -> Result<(), String> {
        let budget = budget(budgets::SCHEDULED);
        let mut parts = key.split(':');
        match (parts.next(), parts.next(), parts.next()) {
            (Some("process"), None, None) => worker::process_due(&budget).map_err(|e| e.message),
            (Some("delete"), Some(job), Some(admin)) => downloads::run_delete(job, admin == "1").map_err(|e| e.message),
            _ => {
                warn!("scheduled call \"{key}\" has no handler, dropped");
                Ok(())
            }
        }
    }

    fn http(req: HttpRequest) -> Result<HttpResponse, String> {
        routes::ROUTER.handle(req)
    }

    fn config_changed(_keys: Vec<String>) {
        client::Downloader::forget_cache();
    }
}

fliks_plugin_sdk::export!(AniWorldRequests);
