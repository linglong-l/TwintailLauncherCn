use serde::Serialize;
use std::time::{Duration, Instant};

/// Connectivity probes used by both the startup check and the background
/// connection monitor. China endpoints come first so the launcher reports
/// online quickly on mainland networks; global endpoints remain as fallbacks.
pub const CONNECTIVITY_ENDPOINTS: [&str; 6] = [
    "https://autopatchcn.yuanshen.com",
    "https://hyp-api.mihoyo.com",
    "https://api-takumi.mihoyo.com",
    "https://store.steampowered.com",
    "https://one.one.one.one",
    "https://twintaillauncher.app",
];

const PROBE_TIMEOUT: Duration = Duration::from_secs(6);
const ONLINE_LATENCY_MS: u64 = 5_000;

#[derive(Serialize, Clone)]
pub struct NetworkStatus {
    pub status: String, // "online", "slow", "offline"
    pub latency_ms: Option<u64>,
    pub message: String,
}

pub async fn probe_endpoint(endpoint: &str) -> Option<u64> {
    let start = Instant::now();
    match tokio::time::timeout(
        PROBE_TIMEOUT,
        fischl::utils::check_network_status(endpoint.to_string()),
    )
    .await
    {
        Ok(Ok(response)) => {
            let code = response.status().as_u16();
            // Some official endpoints reject HEAD with 405 but are otherwise reachable.
            if response.status().is_success() || code == 204 || code == 405 {
                Some(start.elapsed().as_millis() as u64)
            } else {
                None
            }
        }
        Ok(Err(_)) | Err(_) => None,
    }
}

/// Probe all endpoints concurrently and return the first successful result;
/// fast responses return immediately and abort slower probes.
pub async fn probe_first_online() -> Option<(String, u64)> {
    let mut set = tokio::task::JoinSet::new();
    for endpoint in CONNECTIVITY_ENDPOINTS {
        set.spawn(async move {
            probe_endpoint(endpoint)
                .await
                .map(|latency| (endpoint.to_string(), latency))
        });
    }
    let mut best: Option<(String, u64)> = None;
    while let Some(result) = set.join_next().await {
        if let Ok(Some((endpoint, latency))) = result {
            if best.as_ref().is_none_or(|(_, best_latency)| latency < *best_latency) {
                best = Some((endpoint.clone(), latency));
            }
            if latency < ONLINE_LATENCY_MS {
                set.abort_all();
                return Some((endpoint, latency));
            }
        }
    }
    best
}

#[tauri::command]
pub async fn check_network_connectivity() -> NetworkStatus {
    if let Some((endpoint, latency)) = probe_first_online().await {
        if latency < ONLINE_LATENCY_MS {
            log::debug!("Network check: online ({}ms via {})", latency, endpoint);
            return NetworkStatus {
                status: "online".to_string(),
                latency_ms: Some(latency),
                message: "Connection is good".to_string(),
            };
        }
        log::warn!(
            "Network check: slow (best {}ms via {})",
            latency,
            endpoint
        );
        return NetworkStatus {
            status: "slow".to_string(),
            latency_ms: Some(latency),
            message: "Connection is slow".to_string(),
        };
    }

    log::warn!("Network check: offline, all endpoints unreachable");
    NetworkStatus {
        status: "offline".to_string(),
        latency_ms: None,
        message: "Unable to connect to the internet".to_string(),
    }
}
