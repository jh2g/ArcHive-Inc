//! ArcHive Inc anti-cheat HTTP service.
//!
//! Receives batches of events from a Roblox server (via HttpService) and
//! returns verdicts from the detection engine in `lib.rs`.
//!
//! Run:
//!   ANTICHEAT_API_KEY=some-long-random-string PORT=8080 cargo run --release
//!
//! Endpoints:
//!   GET  /health      -> "ok"
//!   POST /v1/events   -> header `x-api-key` required; JSON body, see `Batch`.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use archive_anticheat::{AntiCheat, Config, MovementSample, PlayerId, ShotSample, Vec3, Verdict};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

/// Hard cap on events per request, to bound the work one request can cause.
const MAX_EVENTS_PER_BATCH: usize = 5000;

struct AppState {
    api_key: String,
    engine: Mutex<AntiCheat>,
}

// ---------------------------------------------------------------------------
// Wire format
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct Batch {
    #[serde(default)]
    server_id: Option<String>,
    events: Vec<Event>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Event {
    Movement {
        player_id: PlayerId,
        time: f64,
        position: [f64; 3],
        #[serde(default)]
        seated: bool,
    },
    Shot {
        player_id: PlayerId,
        time: f64,
        weapon: String,
        hit: bool,
    },
    Respawn {
        player_id: PlayerId,
        time: f64,
    },
    AuthorizedTeleport {
        player_id: PlayerId,
        time: f64,
    },
    Leave {
        player_id: PlayerId,
    },
}

#[derive(Serialize)]
struct VerdictOut {
    player_id: PlayerId,
    /// "flag", "quarantine" or "kick"
    action: &'static str,
    reason: String,
    strikes: u32,
    /// Server time at which a quarantine ends. Only present for "quarantine".
    #[serde(skip_serializing_if = "Option::is_none")]
    until: Option<f64>,
}

#[derive(Serialize)]
struct EventsResponse {
    verdicts: Vec<VerdictOut>,
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

fn push_verdict(out: &mut Vec<VerdictOut>, player_id: PlayerId, verdict: Verdict) {
    match verdict {
        Verdict::Clean => {}
        Verdict::Flagged { violation, strikes } => out.push(VerdictOut {
            player_id,
            action: "flag",
            reason: violation.to_string(),
            strikes,
            until: None,
        }),
        Verdict::Quarantine {
            violation,
            strikes,
            until,
        } => out.push(VerdictOut {
            player_id,
            action: "quarantine",
            reason: violation.to_string(),
            strikes,
            until: Some(until),
        }),
        Verdict::Kick { violation, strikes } => out.push(VerdictOut {
            player_id,
            action: "kick",
            reason: violation.to_string(),
            strikes,
            until: None,
        }),
    }
}

/// Compares keys without bailing out at the first differing byte.
fn keys_match(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.bytes()
        .zip(b.bytes())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
}

async fn post_events(
    State(app): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(batch): Json<Batch>,
) -> Result<Json<EventsResponse>, StatusCode> {
    let provided = headers
        .get("x-api-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !keys_match(provided, &app.api_key) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if batch.events.len() > MAX_EVENTS_PER_BATCH {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }

    let server_id = batch.server_id.clone().unwrap_or_default();
    let mut verdicts = Vec::new();

    {
        let mut engine = app.engine.lock().unwrap_or_else(|e| e.into_inner());
        for event in batch.events {
            match event {
                Event::Movement {
                    player_id,
                    time,
                    position,
                    seated,
                } => {
                    let verdict = engine.record_movement(
                        player_id,
                        MovementSample {
                            time,
                            position: Vec3::new(position[0], position[1], position[2]),
                            seated,
                        },
                    );
                    push_verdict(&mut verdicts, player_id, verdict);
                }
                Event::Shot {
                    player_id,
                    time,
                    weapon,
                    hit,
                } => {
                    let verdict = engine.record_shot(player_id, ShotSample { time, weapon, hit });
                    push_verdict(&mut verdicts, player_id, verdict);
                }
                Event::Respawn { player_id, time } => engine.notify_respawn(player_id, time),
                Event::AuthorizedTeleport { player_id, time } => {
                    engine.notify_authorized_teleport(player_id, time)
                }
                Event::Leave { player_id } => engine.remove_player(player_id),
            }
        }
    }

    for v in &verdicts {
        println!(
            "[{}] player {} -> {} ({}) strikes={}",
            server_id, v.player_id, v.action, v.reason, v.strikes
        );
    }

    Ok(Json(EventsResponse { verdicts }))
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

#[tokio::main]
async fn main() {
    let api_key = std::env::var("ANTICHEAT_API_KEY")
        .expect("set the ANTICHEAT_API_KEY environment variable");
    if api_key.len() < 16 {
        panic!("ANTICHEAT_API_KEY is too short; use a long random string");
    }
    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8080);

    let state = Arc::new(AppState {
        api_key,
        engine: Mutex::new(AntiCheat::new(Config::default())),
    });

    let app = Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/v1/events", post(post_events))
        .with_state(state);

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("failed to bind port");
    println!("ArcHive anti-cheat service listening on {addr}");
    axum::serve(listener, app).await.expect("server error");
}
