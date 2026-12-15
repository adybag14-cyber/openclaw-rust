mod heartbeat;
mod system_info;

use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::gateway::local_chat::{companion, tasks};
use crate::gateway::{board_tabs, questions, session_card, session_pins};
use crate::gateway_catalog::{self, PROTOCOL};
use crate::gateway_wire::Wire;
use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, Mutex, OwnedSemaphorePermit, Semaphore};
use tokio::time::{timeout, MissedTickBehavior};
use tokio_tungstenite::accept_async_with_config;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, info, warn};

use crate::channels::{normalize_channel_id, DriverRegistry};
use crate::config::{
    Config, GatewayAuthMode, GatewayConfig, GroupActivationMode, SessionQueueMode,
};
use crate::gateway::{supported_rpc_methods, RpcDispatchOutcome, RpcDispatcher};
use crate::protocol::{
    decision_event_frame, frame_kind, parse_frame_text, parse_rpc_request, FrameKind,
    RpcRequestFrame,
};
use crate::scheduler::{SessionScheduler, SessionSchedulerConfig, SubmitOutcome};
use crate::security::ActionEvaluator;
use crate::types::{ActionRequest, Decision};

const ADMIN_SCOPE: &str = "operator.admin";
const APPROVALS_SCOPE: &str = "operator.approvals";
const PAIRING_SCOPE: &str = "operator.pairing";
const READ_SCOPE: &str = "operator.read";
const WRITE_SCOPE: &str = "operator.write";

const NODE_ROLE_METHODS: &[&str] = &["node.invoke.result", "node.event", "skills.bins"];
const APPROVAL_METHODS: &[&str] = &[
    "exec.approval.request",
    "exec.approval.waitdecision",
    "exec.approval.resolve",
];
const PAIRING_METHODS: &[&str] = &[
    "node.pair.request",
    "node.pair.list",
    "node.pair.approve",
    "node.pair.reject",
    "node.pair.verify",
    "device.pair.list",
    "device.pair.approve",
    "device.pair.reject",
    "device.pair.remove",
    "device.token.rotate",
    "device.token.revoke",
    "node.rename",
];
const READ_METHODS: &[&str] = &[
    "storage.locations.list",
    "controlui.sessionpreview",
    "tts.personas",
    "audit.list",
    "audit.activity.list",
    "audit.run.inspect",
    "sessions.companion.ask",
    "sessions.companion.state",
    "sessions.catalog.list",
    "sessions.catalog.read",
    "sessions.catalog.route",
    "sessions.catalog.resolve",
    "gateway.identity.get",
    "presence.activity",
    "sessions.viewers.set",
    "presence.query",
    "memory.search",
    "memory.get",
    "memory.status",
    "health",
    "logs.tail",
    "channels.status",
    "status",
    "usage.status",
    "usage.cost",
    "tts.status",
    "tts.providers",
    "edge.router.plan",
    "edge.acceleration.status",
    "edge.wasm.marketplace.list",
    "edge.swarm.plan",
    "edge.multimodal.inspect",
    "edge.enclave.status",
    "edge.enclave.prove",
    "edge.mesh.status",
    "edge.homomorphic.compute",
    "edge.finetune.status",
    "edge.identity.trust.status",
    "edge.personality.profile",
    "edge.handoff.plan",
    "edge.marketplace.revenue.preview",
    "edge.finetune.cluster.plan",
    "edge.alignment.evaluate",
    "edge.quantum.status",
    "edge.collaboration.plan",
    "models.list",
    "tools.catalog",
    "tools.effective",
    "agents.list",
    "agents.workspace.list",
    "agents.workspace.get",
    "agent.identity.get",
    "skills.status",
    "skills.categories",
    "skills.search",
    "skills.detail",
    "skills.files.get",
    "skills.skillcard",
    "skills.curator.status",
    "skills.proposals.list",
    "skills.proposals.inspect",
    "skills.proposals.historystatus",
    "skills.proposals.events.list",
    "skills.library.list",
    "skills.library.read",
    "diagnostics.capabilities",
    "diagnostics.lanes",
    "diagnostics.stability",
    "voicewake.routing.get",
    "voicewake.get",
    "sessions.files.get",
    "sessions.files.preview",
    "sessions.files.list",
    "sessions.files.stat",
    "sessions.get",
    "sessions.branches.list",
    "sessions.describe",
    "sessions.search",
    "sessions.subscribe",
    "sessions.messages.subscribe",
    "sessions.messages.unsubscribe",
    "sessions.setinvolvement",
    "sessions.observer.visibility",
    "session.reactions.list",
    "session.discussion.info",
    "session.suggestions.list",
    "sessions.groups.list",
    "sessions.list",
    "sessions.preview",
    "cron.get",
    "cron.list",
    "cron.status",
    "cron.runs",
    "cron.history",
    "system.info",
    "system-presence",
    "last-heartbeat",
    "node.list",
    "node.describe",
    "commands.list",
    "chat.history",
    "chat.message.get",
    "chat.startup",
    "chat.metadata",
    "users.list",
    "users.self",
    "users.setdisplayname",
    "users.setavatar",
    "users.personalfile.get",
    "users.personalfile.set",
    "board.get",
    "progresscard.get",
    "tasksuggestions.list",
    "themes.list",
    "themes.get",
    "users.background.get",
    "users.prefs.get",
    "users.prefs.set",
    "cron.acknowledgefailure",
    "projects.list",
    "config.get",
    "config.schema",
    "config.schema.lookup",
    "talk.config",
    "auth.oauth.providers",
];
const WRITE_METHODS: &[&str] = &[
    "sessions.catalog.continue",
    "sessions.catalog.archive",
    "chat.tooltitles",
    "skills.library.save",
    "sessions.goal.update",
    "sessions.goal.clear",
    "board.update",
    "progresscard.put",
    "tasksuggestions.create",
    "tasksuggestions.dismiss",
    "themes.set",
    "themes.import",
    "skills.library.mutate",
    "skills.library.upload",
    "session.reactions.set",
    "session.discussion.open",
    "session.suggestions.add",
    "session.typing",
    "session.suggestions.resolve",
    "sessions.fork",
    "sessions.create",
    "sessions.abort",
    "send",
    "agent",
    "agent.wait",
    "wake",
    "talk.mode",
    "tts.enable",
    "tts.disable",
    "tts.convert",
    "tts.setprovider",
    "tts.setpersona",
    "edge.finetune.run",
    "voicewake.set",
    "node.invoke",
    "chat.send",
    "sessions.companion.reset",
    "chat.predict",
    "sessions.title.prepare",
    "chat.abort",
    "browser.request",
    "browser.open",
    "canvas.present",
    "web.login.start",
    "web.login.wait",
    "auth.oauth.start",
    "auth.oauth.wait",
    "auth.oauth.complete",
    "auth.oauth.logout",
    "auth.oauth.import",
    "wizard.start",
    "wizard.next",
    "wizard.cancel",
    "wizard.status",
    "config.set",
    "config.patch",
    "config.apply",
];

const EVENT_SCOPE_APPROVALS: &[&str] = &["exec.approval.requested", "exec.approval.resolved"];
const EVENT_SCOPE_PAIRING: &[&str] = &[
    "device.pair.requested",
    "device.pair.resolved",
    "node.pair.requested",
    "node.pair.resolved",
];
const CRON_DUE_TICK_INTERVAL_MS: u64 = 250;
const CRON_DUE_MAX_BATCH: usize = 32;
const CONTROL_HTTP_MAX_REQUEST_BYTES: usize = 256 * 1024;
const CONTROL_HTTP_READ_CHUNK_BYTES: usize = 4096;
const HELLO_BASE_EVENTS: &[&str] = &[
    "connect.challenge",
    "agent",
    "chat",
    "presence",
    "tick",
    "talk.mode",
    "shutdown",
    "health",
    "heartbeat",
    "cron",
    "node.pair.requested",
    "node.pair.resolved",
    "node.invoke.request",
    "device.pair.requested",
    "device.pair.resolved",
    "voicewake.changed",
    "exec.approval.requested",
    "exec.approval.resolved",
];

#[derive(Clone)]
pub struct GatewayServer {
    gateway: GatewayConfig,
    decision_event: String,
    scheduler_cfg: SessionSchedulerConfig,
    rpc: Arc<RpcDispatcher>,
    drivers: Arc<DriverRegistry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ResolvedGatewayAuth {
    None,
    Token(String),
    Password(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LiveServerSettings {
    auth: ResolvedGatewayAuth,
    handshake_timeout_ms: u64,
    event_queue_capacity: usize,
    tick_interval_ms: u64,
}

#[derive(Debug, Clone)]
struct ConnectedClient {
    role: String,
    scopes: Vec<String>,
    tx: mpsc::Sender<Message>,
}

struct ServerState {
    questions: questions::Hub,
    tasks: tasks::Hub,
    profiles: Option<crate::gateway::local_profiles::Store>,
    local_chat: Option<Arc<crate::gateway::local_chat::LocalChat>>,
    started: std::time::Instant,
    decision_event: String,
    rpc: Arc<RpcDispatcher>,
    drivers: Arc<DriverRegistry>,
    scheduler: Arc<SessionScheduler>,
    inflight: Arc<Semaphore>,
    evaluator: Arc<dyn ActionEvaluator>,
    broadcaster: GatewayBroadcaster,
}

#[derive(Debug, Clone)]
struct GatewayBroadcaster {
    clients: Arc<Mutex<HashMap<String, ConnectedClient>>>,
    seq: Arc<AtomicU64>,
}

fn supported_gateway_events(decision_event: &str) -> Vec<String> {
    let mut events = HELLO_BASE_EVENTS
        .iter()
        .map(|event| (*event).to_owned())
        .collect::<Vec<_>>();
    let decision_event = decision_event.trim();
    if !decision_event.is_empty()
        && !events
            .iter()
            .any(|event| event.eq_ignore_ascii_case(decision_event))
    {
        events.push(decision_event.to_owned());
    }
    events
}

#[derive(Debug, Deserialize, Default)]
struct ConnectAuthPayload {
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    password: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ConnectClientPayload {
    #[serde(default)]
    id: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ConnectParamsPayload {
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    scopes: Option<Vec<String>>,
    #[serde(default)]
    auth: Option<ConnectAuthPayload>,
    #[serde(default)]
    client: Option<ConnectClientPayload>,
}

impl GatewayServer {
    pub fn new(
        gateway: GatewayConfig,
        decision_event: String,
        max_queue: usize,
        queue_mode: SessionQueueMode,
        group_activation_mode: GroupActivationMode,
    ) -> Self {
        Self {
            gateway,
            decision_event,
            scheduler_cfg: SessionSchedulerConfig::new(
                max_queue.max(16),
                queue_mode,
                group_activation_mode,
            ),
            rpc: Arc::new(RpcDispatcher::new()),
            drivers: Arc::new(DriverRegistry::default_registry()),
        }
    }

    // A distinct constructor so that loading an archive never constructs
    // the ordinary dispatcher (whose memory registry reads from disk).
    pub(crate) fn transcript_snapshot(
        gateway: GatewayConfig,
        input: impl std::io::Read,
    ) -> Result<Self> {
        let bind = gateway.server.bind.parse::<std::net::SocketAddr>().ok();
        let auth = resolve_gateway_auth(&gateway);
        anyhow::ensure!(matches!(gateway.runtime_mode,crate::config::GatewayRuntimeMode::StandaloneServer) &&
            bind.is_some_and(|addr|addr.ip().is_loopback()) &&
            gateway.server.http_bind.is_none() && gateway.server.local_chat.is_none() &&
            gateway.server.device_profiles_path.is_none() &&
            matches!(&auth,ResolvedGatewayAuth::Token(t)|ResolvedGatewayAuth::Password(t) if !t.is_empty()),
            "transcript snapshot requires a standalone authenticated loopback address without an HTTP binding");
        let archive = crate::gateway::transcript_archive::Archive::from_reader(input)
            .map_err(anyhow::Error::msg)?;
        Ok(Self {
            gateway,
            decision_event: "archive.unused".to_owned(),
            scheduler_cfg: SessionSchedulerConfig::new(
                16,
                SessionQueueMode::Followup,
                GroupActivationMode::Always,
            ),
            rpc: Arc::new(RpcDispatcher::for_transcript_archive(archive)),
            drivers: Arc::new(DriverRegistry::default_registry()),
        })
    }

    pub(crate) async fn serve_snapshot(
        &self,
        shutdown: impl Future<Output = ()> + Send,
    ) -> Result<()> {
        // There is no action dispatch in the snapshot request allowlist.
        // Refuse any accidental evaluation as a second independent boundary.
        struct NoActions;
        #[async_trait::async_trait]
        impl ActionEvaluator for NoActions {
            async fn evaluate(&self, _request: ActionRequest) -> Decision {
                Decision {
                    action: crate::types::DecisionAction::Block,
                    risk_score: 100,
                    reasons: vec!["read-only transcript snapshot".to_owned()],
                    tags: vec![],
                    source: "offline".to_owned(),
                }
            }
        }
        anyhow::ensure!(
            self.rpc.transcript_installed(),
            "missing read-only snapshot"
        );
        self.run_until(Arc::new(NoActions), None, shutdown).await
    }

    pub async fn run_forever(
        &self,
        evaluator: Arc<dyn ActionEvaluator>,
        config_path: Option<PathBuf>,
    ) -> Result<()> {
        self.run_until(evaluator, config_path, std::future::pending::<()>())
            .await
    }

    pub async fn run_until<F>(
        &self,
        evaluator: Arc<dyn ActionEvaluator>,
        config_path: Option<PathBuf>,
        shutdown: F,
    ) -> Result<()>
    where
        F: Future<Output = ()> + Send,
    {
        anyhow::ensure!(
            !self.rpc.transcript_installed() || config_path.is_none(),
            "archive cannot reload config"
        );
        let listener = TcpListener::bind(&self.gateway.server.bind)
            .await
            .with_context(|| {
                format!(
                    "failed binding standalone gateway listener on {}",
                    self.gateway.server.bind
                )
            })?;
        let bound_addr = listener
            .local_addr()
            .context("failed reading bound address")?;
        info!("standalone gateway listening on ws://{bound_addr}");

        let profiles = if let Some(path) = self.gateway.server.device_profiles_path.as_deref() {
            anyhow::ensure!(
                bound_addr.ip().is_loopback()
                    && !matches!(
                        resolve_gateway_auth(&self.gateway),
                        ResolvedGatewayAuth::None
                    ),
                "local device profiles require an authenticated loopback gateway"
            );
            Some(crate::gateway::local_profiles::Store::open(path)?)
        } else {
            None
        };
        let local_chat = if let Some(config) = &self.gateway.server.local_chat {
            anyhow::ensure!(
                bound_addr.ip().is_loopback()
                    && !matches!(
                        resolve_gateway_auth(&self.gateway),
                        ResolvedGatewayAuth::None
                    ),
                "local chat requires an authenticated loopback gateway"
            );
            Some(crate::gateway::local_chat::LocalChat::new(
                config.clone(),
                self.rpc.clone(),
            )?)
        } else {
            None
        };
        let live_settings = Arc::new(Mutex::new(LiveServerSettings::from_gateway(&self.gateway)));
        let reload_task = self.spawn_live_reload_task(config_path, live_settings.clone());
        let state = Arc::new(ServerState {
            questions: questions::Hub::default(),
            tasks: tasks::Hub::default(),
            profiles,
            local_chat,
            started: std::time::Instant::now(),
            decision_event: self.decision_event.clone(),
            rpc: self.rpc.clone(),
            drivers: self.drivers.clone(),
            scheduler: Arc::new(SessionScheduler::new(self.scheduler_cfg)),
            inflight: Arc::new(Semaphore::new(self.scheduler_cfg.max_pending)),
            evaluator,
            broadcaster: GatewayBroadcaster::new(),
        });
        state
            .rpc
            .attach_lanes(&state.scheduler, state.local_chat.as_ref())
            .await;
        let cron_due_task = (!state.rpc.transcript_installed())
            .then(|| self.spawn_cron_due_task(state.rpc.clone()));
        let tick_task = self.spawn_tick_task(state.broadcaster.clone());
        let http_task = self.spawn_control_http_task(state.clone(), live_settings.clone());

        let maintain_questions = state.questions.maintain(&state.rpc);
        tokio::pin!(shutdown, maintain_questions);
        loop {
            tokio::select! {
                _ = &mut maintain_questions=>break,
                _ = &mut shutdown => {
                    if let Some(chat)=state.local_chat.as_ref(){chat.shutdown().await;}
                    state
                        .broadcaster
                        .broadcast_event(
                            "shutdown",
                            json!({
                                "reason": "server_shutdown",
                                "at": now_ms()
                            }),
                            false,
                        )
                        .await;
                    break;
                }
                accepted = listener.accept() => {
                    match accepted {
                        Ok((stream, remote_addr)) => {
                            let state = state.clone();
                            let live_settings = live_settings.clone();
                            tokio::spawn(async move {
                                if let Err(err) = handle_connection(stream, remote_addr, state, live_settings).await {
                                    warn!("standalone gateway connection failed: {err:#}");
                                }
                            });
                        }
                        Err(err) => {
                            warn!("standalone gateway accept failed: {err}");
                        }
                    }
                }
            }
        }

        if let Some(task) = reload_task {
            task.abort();
            let _ = task.await;
        }
        tick_task.abort();
        let _ = tick_task.await;
        if let Some(task) = http_task {
            task.abort();
            let _ = task.await;
        }
        if let Some(task) = cron_due_task {
            task.abort();
            let _ = task.await;
        }
        Ok(())
    }

    fn spawn_live_reload_task(
        &self,
        config_path: Option<PathBuf>,
        live_settings: Arc<Mutex<LiveServerSettings>>,
    ) -> Option<tokio::task::JoinHandle<()>> {
        let interval_secs = self.gateway.server.reload_interval_secs;
        let path = config_path?;
        if interval_secs == 0 {
            return None;
        }
        Some(tokio::spawn(async move {
            let interval = Duration::from_secs(interval_secs.max(1));
            let mut previous_settings: Option<LiveServerSettings> = None;
            loop {
                tokio::time::sleep(interval).await;
                match Config::load(&path) {
                    Ok(cfg) => {
                        let next = LiveServerSettings::from_gateway(&cfg.gateway);
                        if previous_settings.as_ref() == Some(&next) {
                            continue;
                        }
                        previous_settings = Some(next.clone());
                        let mut guard = live_settings.lock().await;
                        *guard = next;
                        info!("gateway live-reload applied from {}", path.display());
                    }
                    Err(err) => {
                        warn!("gateway live-reload skipped (invalid config): {err:#}");
                    }
                }
            }
        }))
    }

    fn spawn_cron_due_task(&self, rpc: Arc<RpcDispatcher>) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let mut interval =
                tokio::time::interval(Duration::from_millis(CRON_DUE_TICK_INTERVAL_MS));
            interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
            loop {
                interval.tick().await;
                let executed = rpc.run_due_cron_jobs(CRON_DUE_MAX_BATCH).await;
                if executed > 0 {
                    debug!("standalone gateway auto-ran {executed} due cron jobs");
                }
            }
        })
    }

    fn spawn_tick_task(&self, broadcaster: GatewayBroadcaster) -> tokio::task::JoinHandle<()> {
        let tick_interval_ms = self.gateway.server.tick_interval_ms.max(250);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_millis(tick_interval_ms));
            interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
            loop {
                interval.tick().await;
                broadcaster
                    .broadcast_event("tick", json!({ "at": now_ms() }), true)
                    .await;
            }
        })
    }

    fn spawn_control_http_task(
        &self,
        state: Arc<ServerState>,
        live_settings: Arc<Mutex<LiveServerSettings>>,
    ) -> Option<tokio::task::JoinHandle<()>> {
        let bind = self.gateway.server.http_bind.clone()?;
        if bind.trim().is_empty() {
            return None;
        }
        Some(tokio::spawn(async move {
            let listener = match TcpListener::bind(&bind).await {
                Ok(listener) => listener,
                Err(err) => {
                    warn!("standalone gateway control-http bind failed on {bind}: {err}");
                    return;
                }
            };
            let bound = listener
                .local_addr()
                .map(|addr| addr.to_string())
                .unwrap_or(bind.clone());
            info!("standalone gateway control-http listening on http://{bound}");
            loop {
                match listener.accept().await {
                    Ok((stream, remote_addr)) => {
                        let state = state.clone();
                        let settings = live_settings.clone();
                        tokio::spawn(async move {
                            if let Err(err) =
                                handle_control_http_connection(stream, state, settings).await
                            {
                                warn!(
                                    "standalone gateway control-http connection {} failed: {err}",
                                    remote_addr
                                );
                            }
                        });
                    }
                    Err(err) => {
                        warn!("standalone gateway control-http accept failed: {err}");
                    }
                }
            }
        }))
    }
}

impl LiveServerSettings {
    fn from_gateway(gateway: &GatewayConfig) -> Self {
        Self {
            auth: resolve_gateway_auth(gateway),
            handshake_timeout_ms: gateway.server.handshake_timeout_ms.max(500),
            event_queue_capacity: gateway.server.event_queue_capacity.max(8),
            tick_interval_ms: gateway.server.tick_interval_ms.max(250),
        }
    }
}

impl GatewayBroadcaster {
    fn new() -> Self {
        Self {
            clients: Arc::new(Mutex::new(HashMap::new())),
            seq: Arc::new(AtomicU64::new(0)),
        }
    }

    async fn register(
        &self,
        conn_id: String,
        role: String,
        scopes: Vec<String>,
        tx: mpsc::Sender<Message>,
    ) {
        let mut guard = self.clients.lock().await;
        guard.insert(conn_id, ConnectedClient { role, scopes, tx });
    }

    async fn unregister(&self, conn_id: &str) {
        let mut guard = self.clients.lock().await;
        guard.remove(conn_id);
    }

    #[cfg(test)]
    async fn client_count(&self) -> usize {
        let guard = self.clients.lock().await;
        guard.len()
    }

    async fn broadcast_event(&self, event: &str, payload: Value, drop_if_slow: bool) {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let frame = json!({
            "type": "event",
            "event": event,
            "payload": payload,
            "seq": seq,
        });
        let frame_text = frame.to_string();
        let mut stale = Vec::new();
        let mut guard = self.clients.lock().await;
        for (conn_id, client) in guard.iter() {
            if !has_event_scope(event, &client.role, &client.scopes) {
                continue;
            }
            match client.tx.try_send(Message::Text(frame_text.clone())) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    stale.push(conn_id.clone());
                }
                Err(mpsc::error::TrySendError::Full(_)) => {
                    if drop_if_slow {
                        continue;
                    }
                    stale.push(conn_id.clone());
                }
            }
        }
        for conn_id in stale {
            guard.remove(&conn_id);
        }
    }
}

async fn handle_control_http_connection(
    mut stream: tokio::net::TcpStream,
    state: Arc<ServerState>,
    settings: Arc<Mutex<LiveServerSettings>>,
) -> Result<()> {
    let Some(request) = timeout(
        Duration::from_secs(15),
        read_control_http_request(&mut stream),
    )
    .await
    .context("control HTTP read timeout")??
    else {
        return Ok(());
    };
    let is_ui =
        request.method == "GET" && matches!(request.path.as_str(), "/" | "/ui" | "/control");
    // All data routes share the configured gateway credential, including
    // webhooks. A public shell never embeds secrets or account data.
    let auth = settings.lock().await.auth.clone();
    if !is_ui && !control_authorized(&auth, &request, stream.peer_addr()?.ip().is_loopback()) {
        return write_http_json_response(
            &mut stream,
            401,
            &json!({
                "ok":false,"error":{"code":401,"message":"gateway authorization required"}
            }),
        )
        .await;
    }

    if request.method == "POST" {
        if let Some(route) = parse_channel_webhook_route(&request.path) {
            return handle_channel_webhook_http(&mut stream, state.clone(), route, &request.body)
                .await;
        }
    }

    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/" | "/ui" | "/control") => {
            write_http_html_response(&mut stream, 200, control_ui_html().as_bytes()).await
        }
        ("GET", "/health") => {
            let req = RpcRequestFrame {
                id: "http-health".to_owned(),
                method: "health".to_owned(),
                params: json!({}),
            };
            let payload = dispatch_http_rpc(&state, req).await;
            write_http_json_response(&mut stream, 200, &payload).await
        }
        ("GET", "/status") => {
            let req = RpcRequestFrame {
                id: "http-status".to_owned(),
                method: "status".to_owned(),
                params: json!({}),
            };
            let payload = dispatch_http_rpc(&state, req).await;
            write_http_json_response(&mut stream, 200, &payload).await
        }
        ("GET", "/rpc/methods") => {
            let methods = legacy_methods()
                .into_iter()
                .map(|method| Value::String(method.to_owned()))
                .collect::<Vec<_>>();
            let payload = json!({
                "ok": true,
                "count": methods.len(),
                "methods": methods
            });
            write_http_json_response(&mut stream, 200, &payload).await
        }
        ("POST", "/rpc") => match parse_control_http_rpc_request(&request.body) {
            Ok(req) if private_data_denied(&auth,&req.method) =>
                write_http_json_response(&mut stream,401,&json!({"ok":false,"error":{"code":401,"message":"gateway authorization required"}})).await,
            Ok(req) => {
                let payload = dispatch_http_rpc(&state, req).await;
                write_http_json_response(&mut stream, 200, &payload).await
            }
            Err(err) => {
                let payload = json!({
                    "ok": false,
                    "error": {
                        "code": 400,
                        "message": err.to_string()
                    }
                });
                write_http_json_response(&mut stream, 400, &payload).await
            }
        },
        ("GET", _) | ("POST", _) => {
            let payload = json!({
                "ok": false,
                "error": "not_found",
                "path": request.path
            });
            write_http_json_response(&mut stream, 404, &payload).await
        }
        _ => {
            let body = json!({
                "ok": false,
                "error": "method_not_allowed"
            });
            write_http_json_response(&mut stream, 405, &body).await
        }
    }
}

struct ControlHttpRequest {
    method: String,
    path: String,
    body: Vec<u8>,
    bearer: Option<String>,
    browser_origin: bool,
}

// These routes require an authenticated v4 connection, not just a
// valid static method name. Never offer them on HTTP or legacy sockets.
fn legacy_methods() -> Vec<&'static str> {
    supported_rpc_methods()
        .iter()
        .copied()
        .filter(|method| {
            let name = normalize_method(method);
            !matches!(
                name.as_str(),
                "system.info"
                    | "cron.history"
                    | "sessions.files.preview"
                    | "commands.list"
                    | "users.background.get"
            ) && !crate::gateway::local_profiles::is_discovery(&name)
                && name != "users.setavatar"
                && !crate::gateway::local_chat::audit::handles(&name)
                && !crate::gateway::session_hover::handles(&name)
                && !crate::gateway::speech_choice::handles(&name)
                && !crate::gateway::session_streams::observes(&name)
                && !crate::gateway::involvement::handles(&name)
                && !crate::gateway::catalog_reads::handles(&name)
                && !crate::gateway::update_state::handles(&name)
                && !crate::gateway::transcript_archive::handles(&name)
                && !crate::gateway::session_storage::handles(&name)
                && !crate::gateway::tool_usage::handles(&name)
                && !crate::gateway::local_chat::goals::handles(&name)
                && !questions::handles(&name)
                && !tasks::handles(&name)
                && !board_tabs::handles(&name)
                && !session_card::handles(&name)
                && !name.starts_with("themes.")
        })
        .collect()
}

// A local connection is not a credential. Never expose retained text
// through an anonymous operator or HTTP control request.
fn private_data_denied(auth: &ResolvedGatewayAuth, name: &str) -> bool {
    if matches!(auth, ResolvedGatewayAuth::None) && crate::gateway::local_chat::audit::handles(name)
    {
        return true;
    }
    if matches!(auth, ResolvedGatewayAuth::None)
        && (gateway_catalog::retirement(name).is_some()
            || crate::gateway::session_hover::handles(name)
            || crate::gateway::speech_choice::handles(name)
            || crate::gateway::session_streams::observes(name)
            || crate::gateway::involvement::handles(name)
            || crate::gateway::catalog_reads::handles(name)
            || crate::gateway::update_state::handles(name)
            || crate::gateway::transcript_archive::handles(name)
            || crate::gateway::session_storage::handles(name)
            || crate::gateway::tool_usage::handles(name))
    {
        return true;
    }
    matches!(auth, ResolvedGatewayAuth::None)
        && matches!(
            normalize_method(name).as_str(),
            "memory.search"
                | "commands.list"
                | "cron.history"
                | "system.info"
                | "question.request"
                | "question.waitanswer"
                | "question.resolve"
                | "question.get"
                | "question.list"
                | "sessions.companion.ask"
                | "sessions.companion.state"
                | "sessions.companion.reset"
                | "sessions.title.prepare"
                | "chat.predict"
                | "sessions.catalog.list"
                | "sessions.catalog.read"
                | "sessions.catalog.route"
                | "sessions.catalog.resolve"
                | "sessions.catalog.continue"
                | "sessions.catalog.archive"
                | "sessions.patchmany"
                | "sessions.patch"
                | "users.list"
                | "users.self"
                | "users.setdisplayname"
                | "users.setavatar"
                | "gateway.identity.get"
                | "presence.activity"
                | "sessions.viewers.set"
                | "presence.query"
                | "skills.categories"
                | "skills.search"
                | "skills.detail"
                | "skills.files.get"
                | "skills.skillcard"
                | "skills.library.list"
                | "skills.library.read"
                | "skills.library.save"
                | "skills.library.mutate"
                | "skills.library.upload"
                | "users.personalfile.get"
                | "users.personalfile.set"
                | "board.get"
                | "board.update"
                | "progresscard.get"
                | "progresscard.put"
                | "tasksuggestions.list"
                | "sessions.goal.update"
                | "sessions.goal.clear"
                | "tasksuggestions.create"
                | "tasksuggestions.dismiss"
                | "tasksuggestions.accept"
                | "themes.list"
                | "themes.get"
                | "themes.set"
                | "themes.import"
                | "users.background.get"
                | "users.prefs.get"
                | "users.prefs.set"
                | "cron.acknowledgefailure"
                | "projects.list"
                | "projects.register"
                | "projects.rename"
                | "projects.remove"
                | "config.get"
                | "config.set"
                | "config.patch"
                | "config.apply"
                | "secrets.reload"
                | "memory.get"
                | "sessions.files.list"
                | "sessions.files.get"
                | "sessions.files.preview"
                | "sessions.files.stat"
                | "sessions.files.set"
                | "agents.files.list"
                | "agents.files.get"
                | "agents.files.set"
                | "agents.workspace.list"
                | "agents.workspace.get"
                | "agent"
                | "edge.voice.transcribe"
                | "voicewake.routing.get"
                | "diagnostics.capabilities"
                | "diagnostics.lanes"
                | "diagnostics.stability"
                | "usage.cost"
                | "sessions.usage"
                | "sessions.usage.logs"
                | "sessions.usage.timeseries"
        )
}

fn control_authorized(
    auth: &ResolvedGatewayAuth,
    request: &ControlHttpRequest,
    local: bool,
) -> bool {
    match auth {
        ResolvedGatewayAuth::None => local && !request.browser_origin,
        ResolvedGatewayAuth::Token(expected) | ResolvedGatewayAuth::Password(expected) => request
            .bearer
            .as_deref()
            .is_some_and(|actual| secret_matches(actual, expected)),
    }
}

fn secret_matches(actual: &str, expected: &str) -> bool {
    !expected.is_empty() && bool::from(expected.as_bytes().ct_eq(actual.as_bytes()))
}

#[derive(Debug, Clone)]
struct ChannelWebhookRoute {
    channel: String,
    account_id: Option<String>,
}

fn parse_channel_webhook_route(path: &str) -> Option<ChannelWebhookRoute> {
    let segments = path
        .trim_matches('/')
        .split('/')
        .filter(|segment| !segment.trim().is_empty())
        .collect::<Vec<_>>();
    let (channel_raw, account_id_raw) = match segments.as_slice() {
        ["webhook", channel] => (*channel, None),
        ["webhook", channel, account_id] => (*channel, Some(*account_id)),
        ["webhooks", channel] => (*channel, None),
        ["webhooks", channel, account_id] => (*channel, Some(*account_id)),
        ["channel", channel, "webhook"] => (*channel, None),
        ["channels", channel, "webhook"] => (*channel, None),
        ["channels", channel, "account", account_id, "webhook"] => (*channel, Some(*account_id)),
        ["channels", channel, "accounts", account_id, "webhook"] => (*channel, Some(*account_id)),
        _ => return None,
    };
    let channel = normalize_channel_id(Some(channel_raw))?;
    let account_id = account_id_raw.and_then(|value| {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        }
    });
    Some(ChannelWebhookRoute {
        channel,
        account_id,
    })
}

fn normalize_webhook_event_name(channel: &str, raw_event: Option<&str>) -> String {
    let normalized = raw_event
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(normalize_method);
    match normalized {
        Some(value) if value.contains('.') => value,
        Some(value) => format!("{channel}.{value}"),
        None => format!("{channel}.message"),
    }
}

fn enrich_webhook_payload(payload: Value, channel: &str, account_id: Option<&str>) -> Value {
    let mut payload = match payload {
        Value::Object(map) => Value::Object(map),
        other => json!({ "body": other }),
    };
    let Some(map) = payload.as_object_mut() else {
        return payload;
    };
    if !map.contains_key("channel") {
        map.insert("channel".to_owned(), Value::String(channel.to_owned()));
    }
    if let Some(account_id) = account_id {
        if !map.contains_key("accountId") && !map.contains_key("account_id") {
            map.insert("accountId".to_owned(), Value::String(account_id.to_owned()));
        }
    }
    payload
}

fn parse_channel_webhook_frame_payload(route: &ChannelWebhookRoute, payload: Value) -> Value {
    let event = payload
        .as_object()
        .and_then(|map| map.get("event"))
        .or_else(|| payload.as_object().and_then(|map| map.get("type")))
        .and_then(Value::as_str);
    let event_name = normalize_webhook_event_name(&route.channel, event);
    let event_payload = payload
        .as_object()
        .and_then(|map| map.get("payload"))
        .or_else(|| payload.as_object().and_then(|map| map.get("data")))
        .cloned()
        .unwrap_or(payload);
    let event_payload =
        enrich_webhook_payload(event_payload, &route.channel, route.account_id.as_deref());
    json!({
        "type": "event",
        "event": event_name,
        "payload": event_payload
    })
}

fn parse_channel_webhook_frames(route: &ChannelWebhookRoute, body: &[u8]) -> Result<Vec<Value>> {
    let payload: Value = if body.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(body).context("invalid webhook JSON payload")?
    };
    let mut frames = match payload {
        Value::Array(items) => items
            .into_iter()
            .map(|entry| parse_channel_webhook_frame_payload(route, entry))
            .collect::<Vec<_>>(),
        Value::Object(mut object) => {
            if let Some(Value::Array(items)) = object.remove("events") {
                items
                    .into_iter()
                    .map(|entry| parse_channel_webhook_frame_payload(route, entry))
                    .collect::<Vec<_>>()
            } else {
                vec![parse_channel_webhook_frame_payload(
                    route,
                    Value::Object(object),
                )]
            }
        }
        other => vec![parse_channel_webhook_frame_payload(route, other)],
    };
    if frames.is_empty() {
        frames.push(parse_channel_webhook_frame_payload(route, json!({})));
    }
    Ok(frames)
}

async fn handle_channel_webhook_http(
    stream: &mut tokio::net::TcpStream,
    state: Arc<ServerState>,
    route: ChannelWebhookRoute,
    body: &[u8],
) -> Result<()> {
    let frames = match parse_channel_webhook_frames(&route, body) {
        Ok(frames) => frames,
        Err(err) => {
            let payload = json!({
                "ok": false,
                "error": {
                    "code": 400,
                    "message": err.to_string()
                }
            });
            return write_http_json_response(stream, 400, &payload).await;
        }
    };
    let mut events = Vec::with_capacity(frames.len());
    let mut ingresses = Vec::with_capacity(frames.len());
    for frame in frames {
        events.push(
            frame
                .get("event")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        );
        ingresses.push(process_event_frame(state.clone(), frame).await);
    }
    let ingress = ingresses
        .first()
        .cloned()
        .unwrap_or_else(EventIngressStatus::ignored);
    let accepted_count = ingresses.iter().filter(|entry| entry.accepted).count();
    let extracted_count = ingresses.iter().filter(|entry| entry.extracted).count();
    let dispatched_count = ingresses
        .iter()
        .filter(|entry| entry.dispatch == "dispatched")
        .count();
    let payload = json!({
        "ok": true,
        "accepted": accepted_count > 0,
        "acceptedCount": accepted_count,
        "extractedCount": extracted_count,
        "dispatchedCount": dispatched_count,
        "eventCount": events.len(),
        "channel": route.channel,
        "event": events.first().cloned().unwrap_or_default(),
        "events": events,
        "accountId": route.account_id,
        "ingress": ingress,
        "ingresses": ingresses
    });
    write_http_json_response(stream, 200, &payload).await
}

fn parse_control_http_rpc_request(body: &[u8]) -> Result<RpcRequestFrame> {
    let payload: Value = serde_json::from_slice(body).context("invalid /rpc JSON payload")?;
    let method = payload
        .get("method")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow::anyhow!("invalid /rpc payload: method is required"))?
        .to_owned();
    let id = payload
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("http-rpc")
        .to_owned();
    let params = payload.get("params").cloned().unwrap_or_else(|| json!({}));
    Ok(RpcRequestFrame { id, method, params })
}

fn find_http_header_terminator(buf: &[u8]) -> Option<(usize, usize)> {
    for idx in 0..buf.len().saturating_sub(3) {
        if &buf[idx..idx + 4] == b"\r\n\r\n" {
            return Some((idx, 4));
        }
    }
    for idx in 0..buf.len().saturating_sub(1) {
        if &buf[idx..idx + 2] == b"\n\n" {
            return Some((idx, 2));
        }
    }
    None
}

fn parse_http_content_length(headers: &str) -> Result<usize> {
    let mut size = None;
    for line in headers.lines().skip(1) {
        let Some((name, value)) = line.split_once(':') else {
            anyhow::bail!("invalid control HTTP header");
        };
        if name.trim().eq_ignore_ascii_case("transfer-encoding") {
            anyhow::bail!("control HTTP only accepts fixed-length request bodies");
        }
        if name.trim().eq_ignore_ascii_case("content-length") {
            if size.is_some() || !value.trim().bytes().all(|b| b.is_ascii_digit()) {
                anyhow::bail!("invalid control HTTP length");
            }
            let parsed = value
                .trim()
                .parse::<usize>()
                .context("invalid control HTTP length")?;
            if parsed > CONTROL_HTTP_MAX_REQUEST_BYTES {
                anyhow::bail!("control HTTP request exceeds max size");
            }
            size = Some(parsed);
        }
    }
    Ok(size.unwrap_or(0))
}

fn control_headers(headers: &str) -> Result<(Option<String>, bool)> {
    let mut bearer = None;
    let mut browser_origin = false;
    for line in headers.lines().skip(1) {
        let Some((name, value)) = line.split_once(':') else {
            anyhow::bail!("invalid control HTTP header");
        };
        if name.trim().eq_ignore_ascii_case("origin") {
            browser_origin = true;
        }
        if name.trim().eq_ignore_ascii_case("authorization") {
            let Some((scheme, value)) = value.trim().split_once(' ') else {
                anyhow::bail!("invalid control HTTP authorization");
            };
            if bearer.is_some() || !scheme.eq_ignore_ascii_case("bearer") {
                anyhow::bail!("invalid control HTTP authorization");
            }
            bearer = Some(value.trim().to_owned());
        }
    }
    Ok((bearer, browser_origin))
}

async fn read_control_http_request(
    stream: &mut tokio::net::TcpStream,
) -> Result<Option<ControlHttpRequest>> {
    let mut buffer = Vec::with_capacity(8 * 1024);
    let mut chunk = vec![0_u8; CONTROL_HTTP_READ_CHUNK_BYTES];
    let mut header_info: Option<(usize, usize, usize)> = None;

    loop {
        let read = stream
            .read(&mut chunk)
            .await
            .context("failed reading control-http request bytes")?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.len() > CONTROL_HTTP_MAX_REQUEST_BYTES {
            anyhow::bail!("control-http request exceeds max size");
        }

        if header_info.is_none() {
            if let Some((header_end, separator_len)) = find_http_header_terminator(&buffer) {
                let headers = String::from_utf8_lossy(&buffer[..header_end]);
                let content_length = parse_http_content_length(&headers)?;
                header_info = Some((header_end, separator_len, content_length));
            }
        }

        if let Some((header_end, separator_len, content_length)) = header_info {
            let body_start = header_end + separator_len;
            if buffer.len() >= body_start + content_length {
                break;
            }
        }
    }

    if buffer.is_empty() {
        return Ok(None);
    }

    let (header_end, separator_len) = find_http_header_terminator(&buffer).ok_or_else(|| {
        anyhow::anyhow!("invalid control-http request: missing header terminator")
    })?;
    let headers = String::from_utf8_lossy(&buffer[..header_end]);
    let request_line = headers.lines().next().unwrap_or_default();
    let mut segments = request_line.split_whitespace();
    let method = segments
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_uppercase();
    let path_raw = segments.next().unwrap_or("/").trim();
    if method.is_empty() {
        anyhow::bail!("invalid control-http request line");
    }
    let path = path_raw
        .split('?')
        .next()
        .unwrap_or(path_raw)
        .trim()
        .to_owned();
    let content_length = parse_http_content_length(&headers)?;
    let body_start = header_end + separator_len;
    if buffer.len() < body_start + content_length {
        anyhow::bail!("truncated control-http request body");
    }
    let body = if content_length == 0 {
        Vec::new()
    } else {
        buffer[body_start..body_start + content_length].to_vec()
    };
    let (bearer, browser_origin) = control_headers(&headers)?;
    Ok(Some(ControlHttpRequest {
        method,
        path,
        body,
        bearer,
        browser_origin,
    }))
}

// Both HTTP and WebSocket share the same admitted local turns. Resolving
// an archive by digest does not provide a session key until the mutation
// takes its lock, so let LocalChat conservatively check the live ledger.
fn needs_session_fence(method: &str, params: &Value) -> bool {
    match method {
        "sessions.patch" => params.get("archived").is_some(),
        "sessions.patchmany" => params["patch"].get("archived").is_some(),
        "sessions.catalog.archive"
        | "sessions.branches.switch"
        | "sessions.rewind"
        | "sessions.fork"
        | "sessions.reset"
        | "sessions.delete"
        | "sessions.compact" => true,
        _ => false,
    }
}

async fn dispatch_http_rpc(state: &ServerState, request: RpcRequestFrame) -> Value {
    let method = normalize_method(&request.method);
    let result = if let Some(chat) = state
        .local_chat
        .as_ref()
        .filter(|_| needs_session_fence(&method, &request.params))
    {
        chat.session_mutation(&request).await
    } else {
        state.rpc.handle_request(&request).await
    };
    match result {
        RpcDispatchOutcome::Handled(payload) => json!({
            "ok": true,
            "result": payload
        }),
        RpcDispatchOutcome::Error {
            code,
            message,
            details,
        } => json!({
            "ok": false,
            "error": {
                "code": code,
                "message": message,
                "details": details
            }
        }),
        RpcDispatchOutcome::NotHandled => json!({
            "ok": true,
            "notHandled": true
        }),
    }
}

async fn write_http_json_response(
    stream: &mut tokio::net::TcpStream,
    status_code: u16,
    payload: &Value,
) -> Result<()> {
    let body = serde_json::to_vec(payload).context("failed serializing control-http JSON body")?;
    write_http_response(
        stream,
        status_code,
        "application/json; charset=utf-8",
        &body,
    )
    .await
}

async fn write_http_html_response(
    stream: &mut tokio::net::TcpStream,
    status_code: u16,
    body: &[u8],
) -> Result<()> {
    write_http_response(stream, status_code, "text/html; charset=utf-8", body).await
}

async fn write_http_response(
    stream: &mut tokio::net::TcpStream,
    status_code: u16,
    content_type: &str,
    body: &[u8],
) -> Result<()> {
    let status_text = match status_code {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "OK",
    };
    let head = format!(
        "HTTP/1.1 {status_code} {status_text}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
        body.len()
    );
    stream
        .write_all(head.as_bytes())
        .await
        .context("failed writing control-http headers")?;
    stream
        .write_all(body)
        .await
        .context("failed writing control-http body")?;
    let _ = stream.shutdown().await;
    Ok(())
}

fn control_ui_html() -> String {
    let html = r#"<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <title>OpenClaw Rust Control</title>
    <style>
      :root { --bg:#0f172a; --fg:#e2e8f0; --muted:#94a3b8; --acc:#22d3ee; --panel:#111827; }
      body { margin:0; font-family: ui-sans-serif,system-ui,-apple-system; background: radial-gradient(circle at top,#1e293b 0%,#0f172a 45%,#020617 100%); color:var(--fg); }
      main { max-width: 980px; margin: 2rem auto; padding: 1.25rem; }
      .panel { background: rgba(17,24,39,0.88); border: 1px solid rgba(148,163,184,0.2); border-radius: 14px; padding: 1rem; margin-bottom: 1rem; }
      h1 { margin: 0 0 1rem 0; font-size: 1.4rem; letter-spacing: 0.01em; }
      h2 { margin: 0 0 .6rem 0; font-size: 1rem; color: var(--acc); }
      pre { margin: 0; white-space: pre-wrap; color: var(--muted); font-size: .85rem; }
      .hint { color: var(--muted); font-size: .85rem; margin-top: .5rem; }
    </style>
  </head>
  <body>
    <main>
      <h1>OpenClaw Rust Control Surface</h1>
      <div class="panel">
        <label>Gateway token or password <input id="credential" type="password" autocomplete="off"></label>
        <button type="button" id="refresh">Refresh</button>
        <div class="hint">Use only over loopback or HTTPS. Credentials are not saved.</div>
      </div>
      <div class="panel">
        <h2>Health</h2>
        <pre id="health">loading...</pre>
      </div>
      <div class="panel">
        <h2>Status</h2>
        <pre id="status">loading...</pre>
      </div>
      <div class="panel">
        <h2>RPC Methods</h2>
        <pre id="methods">loading...</pre>
      </div>
      <div class="hint">This UI is served by the Rust standalone gateway HTTP control surface.</div>
    </main>
    <script>
      async function load(id, url, headers) {
        const el = document.getElementById(id);
        try {
          const res = await fetch(url, { headers, cache: "no-store", redirect: "error" });
          const data = await res.json();
          el.textContent = JSON.stringify(data, null, 2);
        } catch (err) {
          el.textContent = String(err);
        }
      }
      function refresh() {
        const input = document.getElementById("credential");
        const value = input.value.trim();
        input.value = "";
        if (value && !window.isSecureContext) {
          document.getElementById("status").textContent = "Please use loopback or HTTPS.";
          return;
        }
        const headers = value ? { Authorization: "Bearer " + value } : {};
        load("health", "/health", headers);
        load("status", "/status", headers);
        load("methods", "/rpc/methods", headers);
      }
      document.getElementById("refresh").addEventListener("click", refresh);
      refresh();
    </script>
  </body>
</html>"#;
    html.to_owned()
}

async fn handle_connection(
    stream: tokio::net::TcpStream,
    remote_addr: std::net::SocketAddr,
    state: Arc<ServerState>,
    live_settings: Arc<Mutex<LiveServerSettings>>,
) -> Result<()> {
    const MAX_PAYLOAD: usize = 25 * 1024 * 1024;
    let settings = { live_settings.lock().await.clone() };
    let timeout_ms = Duration::from_millis(settings.handshake_timeout_ms);
    let ws_config = WebSocketConfig {
        max_message_size: Some(MAX_PAYLOAD),
        max_write_buffer_size: MAX_PAYLOAD * 2,
        ..WebSocketConfig::default()
    };
    let ws = timeout(
        timeout_ms,
        accept_async_with_config(stream, Some(ws_config)),
    )
    .await
    .context("websocket upgrade timed out")?
    .with_context(|| format!("websocket upgrade failed for {remote_addr}"))?;
    let mut random = [0u8; 32];
    getrandom::getrandom(&mut random)
        .map_err(|e| anyhow::anyhow!("gateway entropy unavailable: {e}"))?;
    let conn_id = format!(
        "conn-{:032x}",
        u128::from_le_bytes(random[..16].try_into()?)
    );
    let nonce = format!("{:032x}", u128::from_le_bytes(random[16..].try_into()?));
    let (mut write, mut read) = ws.split();

    let challenge = json!({
        "type": "event",
        "event": "connect.challenge",
        "payload": {
            "nonce": nonce,
            "ts": now_ms()
        }
    });
    write
        .send(Message::Text(challenge.to_string()))
        .await
        .context("failed sending connect challenge")?;

    let inbound = timeout(timeout_ms, read.next())
        .await
        .context("connect handshake timed out")?
        .ok_or_else(|| anyhow::anyhow!("connection closed before connect handshake"))?
        .context("failed receiving connect handshake frame")?;
    let handshake_text = inbound
        .to_text()
        .context("connect handshake frame must be text")?;
    let handshake_frame = parse_frame_text(handshake_text).context("invalid connect JSON frame")?;
    let connect_req = parse_rpc_request(&handshake_frame)
        .ok_or_else(|| anyhow::anyhow!("connect handshake must be rpc request frame"))?;
    let wire = Wire::requested(&connect_req.params);
    let checked = wire.check_request(&handshake_frame).and_then(|_| {
        if normalize_method(&connect_req.method) != "connect" {
            return Err("invalid handshake: first request must be connect");
        }
        wire.check_connect(&connect_req.params)?;
        if state.rpc.transcript_installed() && wire != Wire::V4 {
            return Err("offline archive requires protocol v4");
        }
        if matches!(settings.auth, ResolvedGatewayAuth::None) && !remote_addr.ip().is_loopback() {
            return Err("authentication required for remote peers");
        }
        let verified_key_id = if connect_req.params.get("device").is_some() {
            if wire != Wire::V4 || matches!(settings.auth, ResolvedGatewayAuth::None) {
                return Err("device proof requires an authenticated v4 connection");
            }
            crate::gateway_identity::verify(&connect_req.params, &nonce, now_ms())?;
            connect_req.params["device"]["id"]
                .as_str()
                .map(str::to_owned)
        } else {
            None
        };
        let (pins, search_lines) = if wire == Wire::V4 {
            match connect_req.params.get("caps") {
                None => (false, false),
                Some(Value::Array(values)) if values.iter().all(Value::is_string) => (
                    values.iter().any(|cap| cap == session_pins::CAPABILITY),
                    values.iter().any(|cap| cap == "session-search-match-lines"),
                ),
                _ => return Err("invalid client capabilities"),
            }
        } else {
            (false, false)
        };
        let params: ConnectParamsPayload =
            serde_json::from_value(connect_req.params).map_err(|_| "invalid connect params")?;
        let role = normalize_role(params.role.as_deref()).ok_or("invalid role")?;
        authorize_connect(&settings.auth, params.auth.as_ref())?;
        if state.rpc.transcript_installed() && role != "operator" {
            return Err("offline archive requires operator");
        }
        Ok((
            role,
            normalize_scopes(params.scopes),
            params.client,
            verified_key_id,
            pins,
            search_lines,
        ))
    });
    let (role, scopes, client, verified_key_id, pins, search_lines) = match checked {
        Ok(value) => value,
        Err(reason) => {
            let details = if reason.starts_with("protocol mismatch") {
                Some(json!({"expectedProtocol":PROTOCOL}))
            } else {
                None
            };
            let response = wire.error(&connect_req.id, 400, reason, details);
            write.send(Message::Text(response.to_string())).await?;
            write
                .send(Message::Close(Some(close_frame(1008, reason))))
                .await?;
            return Ok(());
        }
    };

    let personal_pins = pins && role == "operator";
    let search_lines = search_lines && verified_key_id.is_some() && role == "operator";
    let control_read_only = personal_pins
        && client.as_ref().and_then(|c| c.id.as_deref()) == Some("openclaw-control-ui")
        && !operator_scope_satisfied(&scopes, WRITE_SCOPE);
    let (out_tx, out_rx) = mpsc::channel::<Message>(settings.event_queue_capacity.max(8));
    let live =
        heartbeat::Heartbeat::new(wire, &role, client.as_ref().and_then(|c| c.id.as_deref()));
    let (input_tx, mut input_rx) = mpsc::channel(1);
    let mut direct = Some(read);
    let source = if wire == Wire::V4 {
        direct.take()
    } else {
        None
    };
    let (stop_writer, stop) = tokio::sync::oneshot::channel::<()>();
    let writer = tokio::spawn(async move {
        tokio::select! {
            _ = stop => {},
            _ = live.run(write, out_rx) => {},
            _ = live.pump(source, input_tx) => {},
        }
    });

    let mut hello = json!({
        "type": "hello-ok",
        "protocol": 1,
        "server": {
            "version": env!("CARGO_PKG_VERSION"),
            "runtime": "openclaw-agent-rs",
            "connId": conn_id,
            "host": remote_addr.ip().to_string(),
            "clientId": client
                .as_ref()
                .and_then(|client| client.id.as_deref())
                .unwrap_or("unknown"),
        },
        "features": {
            "methods": legacy_methods(),
            "events": supported_gateway_events(&state.decision_event)
        },
        "policy": {
            "maxPayload": MAX_PAYLOAD,
            "maxBufferedBytes": MAX_PAYLOAD * 2,
            "tickIntervalMs": settings.tick_interval_ms.max(1)
        }
    });
    let local_chat = state
        .local_chat
        .as_ref()
        .filter(|_| !matches!(settings.auth, ResolvedGatewayAuth::None));
    let principal = verified_key_id
        .filter(|_| role == "operator")
        .map(
            |verified_key_id| crate::gateway::session_feedback::Principal {
                verified_key_id,
                admin: has_scope(&scopes, ADMIN_SCOPE),
                writer: has_scope(&scopes, WRITE_SCOPE),
            },
        );
    let online = match (state.profiles.as_ref(), principal.as_ref()) {
        (Some(store), Some(actor))
            if wire == Wire::V4 && !matches!(settings.auth, ResolvedGatewayAuth::None) =>
        {
            store.online(actor, &conn_id).await
        }
        _ => None,
    };
    let mut profile_notices = online
        .as_ref()
        .filter(|_| operator_scope_satisfied(&scopes, READ_SCOPE))
        .and_then(|peer| peer.watch_notices());
    let mut questions = match principal.as_ref() {
        Some(actor)
            if !state.rpc.transcript_installed()
                && wire == Wire::V4
                && !matches!(settings.auth, ResolvedGatewayAuth::None)
                && operator_scope_satisfied(&scopes, "operator.questions") =>
        {
            Some(
                state
                    .questions
                    .connect(
                        &actor.verified_key_id,
                        operator_scope_satisfied(&scopes, READ_SCOPE),
                    )
                    .await,
            )
        }
        _ => None,
    };
    let live_updates = !state.rpc.transcript_installed()
        && wire == Wire::V4
        && !matches!(settings.auth, ResolvedGatewayAuth::None)
        && role == "operator"
        && check_method(wire, "sessions.subscribe", &role, &scopes).is_none();
    if wire == Wire::V4 {
        let method = match settings.auth {
            ResolvedGatewayAuth::None => "none",
            ResolvedGatewayAuth::Token(_) => "token",
            ResolvedGatewayAuth::Password(_) => "password",
        };
        let methods: Vec<_> = supported_rpc_methods()
            .iter()
            .chain(gateway_catalog::RETIRED)
            .copied()
            .filter(|name| {
                !state.rpc.transcript_installed()
                    || crate::gateway::transcript_archive::handles(name)
            })
            .filter(|name| {
                (!matches!(
                    *name,
                    "chat.send"
                        | "chat.abort"
                        | "sessions.send"
                        | "sessions.abort"
                        | "commands.list"
                ) || local_chat.is_some())
                    && (!companion::handles(name)
                        || (role == "operator"
                            && local_chat.is_some_and(|chat| chat.has_companion())))
                    && (!matches!(*name, "chat.predict" | "sessions.title.prepare")
                        || local_chat.is_some_and(|chat| chat.offers_suggestions()))
                    && (!matches!(*name, "sessions.groups.defaults" | "sessions.groups.update")
                        || !matches!(settings.auth, ResolvedGatewayAuth::None))
                    && (live_updates
                        || !matches!(
                            *name,
                            "sessions.subscribe"
                                | "sessions.messages.subscribe"
                                | "sessions.messages.unsubscribe"
                        ))
                    && (!matches!(
                        *name,
                        "presence.activity" | "presence.query" | "sessions.viewers.set"
                    ) || online.is_some())
                    && (!crate::gateway::local_chat::goals::handles(name)
                        || (local_chat.is_some()
                            && principal.as_ref().is_some_and(|p| p.writer || p.admin)))
                    && (!board_tabs::handles(&normalize_method(name))
                        || (online.is_some() && principal.is_some()))
                    && (!session_card::handles(&normalize_method(name)) || online.is_some())
                    && (!tasks::handles(&normalize_method(name))
                        || (online.is_some()
                            && (*name != "taskSuggestions.accept" || local_chat.is_some())))
                    && (!questions::handles(&normalize_method(name)) || questions.is_some())
                    && (!crate::gateway::local_chat::audit::handles(name)
                        || (principal.is_some() && local_chat.is_some()))
                    && (!crate::gateway::transcript_archive::handles(name)
                        || (state.rpc.transcript_installed()
                            && principal.as_ref().is_some_and(|p| p.admin)))
                    && (!(crate::gateway::update_state::handles(name)
                        || crate::gateway::session_storage::handles(name)
                        || crate::gateway::tool_usage::handles(name))
                        || principal.as_ref().is_some_and(|p| p.admin))
                    && (!crate::gateway::local_profiles::handles(name)
                        || (principal.is_some() && state.profiles.is_some()))
                    && (!crate::gateway::session_feedback::is_feedback(name) || principal.is_some())
                    && (!crate::gateway::session_hover::handles(name) || principal.is_some())
                    && (!crate::gateway::speech_choice::handles(name)
                        || principal.as_ref().is_some_and(|p| p.writer || p.admin))
                    && (!crate::gateway::session_streams::observes(name)
                        || (live_updates && principal.is_some() && local_chat.is_some()))
                    && (!crate::gateway::involvement::handles(name) || online.is_some())
                    && (!crate::gateway::catalog_reads::handles(name) || principal.is_some())
                    && !private_data_denied(&settings.auth, name)
                    && gateway_catalog::policy(name).is_some_and(|(_, public)| public)
                    && check_method(wire, &normalize_method(name), &role, &scopes).is_none()
            })
            .collect();
        let mut events: Vec<_> = supported_gateway_events(&state.decision_event)
            .into_iter()
            .filter(|event| has_event_scope(event, &role, &scopes))
            .collect();
        if profile_notices.is_some() {
            events.push("users.prefs.changed".to_owned());
            events.push("task.suggestion".to_owned());
            events.push("board.changed".to_owned());
            events.push("progressCard.changed".to_owned());
        }
        if questions.is_some() {
            events.extend([
                "question.requested".to_owned(),
                "question.resolved".to_owned(),
            ]);
        }
        if live_updates && principal.is_some() && local_chat.is_some() {
            events.push("session.observer".to_string());
        }
        if live_updates && principal.is_some() {
            events.extend([
                "session.reaction".to_string(),
                "session.suggestion".to_string(),
                "session.typing".to_string(),
            ]);
        }
        if live_updates {
            events.extend([
                "sessions.changed".to_string(),
                "session.message".to_string(),
            ]);
        }
        if state.rpc.transcript_installed() {
            events.retain(|event| event == "tick" || event == "shutdown");
        }
        hello["protocol"] = json!(PROTOCOL);
        hello["server"] = json!({"version":env!("CARGO_PKG_VERSION"), "connId":conn_id});
        hello["auth"] = json!({"method":method,"role":role,"scopes":scopes});
        hello["features"] = json!({"methods":methods,"events":events});
        hello["snapshot"] = json!({
            "presence":[], "health":{},
            "stateVersion":{"presence":0,"health":0},
            "uptimeMs":state.started.elapsed().as_millis() as u64
        });
    }
    let hello_resp = wire.success(&connect_req.id, hello);
    out_tx.send(Message::Text(hello_resp.to_string())).await?;
    state
        .broadcaster
        .register(
            conn_id.clone(),
            role.clone(),
            scopes.clone(),
            out_tx.clone(),
        )
        .await;

    info!(
        "standalone gateway connected conn_id={} role={} scopes={}",
        conn_id,
        role,
        scopes.join(",")
    );

    let mut subscriptions = crate::gateway::session_streams::Streams::for_device(principal);
    subscriptions.viewer = online
        .as_ref()
        .map(crate::gateway::involvement::Viewer::new);
    let mut sidecar = companion::Sidecar::default();
    // The private watch channel is never sent through the global broadcaster.
    let mut viewer_updates = online
        .as_ref()
        .filter(|_| live_updates)
        .and_then(|p| p.watch());
    'connection: loop {
        let inbound = tokio::select! {
            _ = out_tx.closed() => break,
            next = async {
                if let Some(reader) = direct.as_mut() {
                    reader.next().await
                } else {
                    input_rx.recv().await
                }
            } => match next {
                Some(frame) => frame,
                None => break,
            },
            notice=crate::gateway::presence::next_notice(&mut profile_notices)=>{
                let Some(frame)=notice else{break};
                if live_settings.lock().await.auth!=settings.auth{break;}
                if out_tx.try_send(Message::Text(frame.to_string())).is_err(){break;}
                continue;
            }
            update=questions::next(&mut questions)=>{
                let Some(frame)=update else{break};
                if live_settings.lock().await.auth!=settings.auth{break;}
                if out_tx.try_send(Message::Text(frame.to_string())).is_err(){break;}
                continue;
            }
            answer=sidecar.next()=>{
                if live_settings.lock().await.auth!=settings.auth{break;}
                let Some(frame)=sidecar.finish(answer,local_chat).await else{break};
                if live_settings.lock().await.auth!=settings.auth{break;}
                if out_tx.try_send(Message::Text(frame.to_string())).is_err(){break;}
                continue;
            }
            seq=crate::gateway::presence::next_watch(&mut viewer_updates)=>{
                let (Some(seq),Some(peer))=(seq,online.as_ref()) else{break};
                if live_settings.lock().await.auth!=settings.auth{break;}
                let Some(frame)=peer.viewer_event(seq) else {break};
                if out_tx.try_send(Message::Text(frame.to_string())).is_err(){break;}
                continue;
            }
            updates=subscriptions.next()=>{
                let Ok(frames)=updates else{break};
                if live_settings.lock().await.auth!=settings.auth{break;}
                for frame in frames{
                    if out_tx.try_send(Message::Text(frame.to_string())).is_err(){break 'connection;}
                }
                continue;
            }
        };
        let inbound = match inbound {
            Ok(message) => message,
            Err(err) => {
                debug!("gateway connection {conn_id} closed: {err}");
                break;
            }
        };
        match inbound {
            Message::Text(text) => {
                let frame = match parse_frame_text(&text) {
                    Ok(v) => v,
                    Err(err) => {
                        warn!("invalid JSON frame on {conn_id}: {err}");
                        continue;
                    }
                };

                match frame_kind(&frame) {
                    FrameKind::Req => {
                        if live_settings.lock().await.auth != settings.auth {
                            break;
                        }
                        let Some(req) = parse_rpc_request(&frame) else {
                            continue;
                        };
                        let method = normalize_method(&req.method);
                        if let Some(message) = wire
                            .check_request(&frame)
                            .err()
                            .map(String::from)
                            .or_else(|| {
                                private_data_denied(&settings.auth, &method)
                                    .then(|| "gateway authorization required".to_owned())
                            })
                            .or_else(|| check_method(wire, &method, &role, &scopes))
                            .or_else(|| {
                                (state.rpc.transcript_installed()
                                    && !crate::gateway::transcript_archive::handles(&method))
                                .then(|| "offline archive accepts only transcript reads".to_owned())
                            })
                            // Only a fully admitted v4 request can reach this reply.
                            // No parsing or dispatch of the retired operation.
                            .or_else(|| gateway_catalog::retirement(&method).map(str::to_owned))
                        {
                            let response = wire.error(&req.id, 400, &message, None);
                            let _ = out_tx.send(Message::Text(response.to_string())).await;
                            continue;
                        }

                        let goal_request = crate::gateway::local_chat::goals::handles(&method)
                            || (method == "chat.send" && req.params.get("intent").is_some());
                        if goal_request {
                            if let Some(chat) =
                                local_chat.filter(|_| wire == Wire::V4 && role == "operator")
                            {
                                if !chat
                                    .dispatch_goal(
                                        &req,
                                        &conn_id,
                                        subscriptions.principal.as_ref(),
                                        &out_tx,
                                        || {
                                            live_settings
                                                .try_lock()
                                                .ok()
                                                .filter(|guard| guard.auth == settings.auth)
                                        },
                                    )
                                    .await
                                {
                                    break;
                                }
                            } else {
                                let response = wire.error(
                                    &req.id,
                                    400,
                                    "Goals require signed v4 local chat",
                                    None,
                                );
                                let _ = out_tx.send(Message::Text(response.to_string())).await;
                            }
                            continue;
                        }

                        if wire == Wire::V4
                            && matches!(
                                method.as_str(),
                                "chat.send" | "chat.abort" | "sessions.send" | "sessions.abort"
                            )
                        {
                            if let Some(chat) = local_chat {
                                chat.dispatch(&req, &conn_id, &out_tx).await;
                            } else {
                                let response =
                                    wire.error(&req.id, 503, "local chat is not configured", None);
                                let _ = out_tx.send(Message::Text(response.to_string())).await;
                            }
                            continue;
                        }
                        let editing_pins =
                            personal_pins && session_pins::edits(&method, &req.params);
                        let viewing_pins = personal_pins
                            && !editing_pins
                            && matches!(
                                method.as_str(),
                                "sessions.list"
                                    | "sessions.search"
                                    | "sessions.subscribe"
                                    | "sessions.describe"
                                    | "sessions.patch"
                                    | "sessions.create"
                            );
                        let pins = if viewing_pins {
                            session_pins::View::for_client(
                                state.profiles.as_ref(),
                                subscriptions.principal.as_ref(),
                                control_read_only,
                                &req.params,
                            )
                            .await
                        } else {
                            session_pins::View::Legacy
                        };
                        let mut outcome = if editing_pins {
                            if let Some((store, actor)) = state
                                .profiles
                                .as_ref()
                                .zip(subscriptions.principal.as_ref())
                            {
                                let guard = live_settings.clone();
                                let expected = settings.auth.clone();
                                let socket = out_tx.clone();
                                store
                                    .patch_pins(state.rpc.clone(), &req, actor, move || {
                                        guard.try_lock_owned().ok().filter(|current| {
                                            current.auth == expected && !socket.is_closed()
                                        })
                                    })
                                    .await
                            } else {
                                RpcDispatchOutcome::Error {
                                    code: 403,
                                    message: "personal pins require a signed profile".into(),
                                    details: None,
                                }
                            }
                        } else if wire == Wire::V4
                            && role == "operator"
                            && companion::handles(&method)
                        {
                            let Some(outcome) = sidecar.dispatch(&req, local_chat).await else {
                                continue;
                            };
                            outcome
                        } else if wire == Wire::V4
                            && role == "operator"
                            && matches!(method.as_str(), "chat.predict" | "sessions.title.prepare")
                        {
                            state
                                .rpc
                                .handle_composer(&req, local_chat.map(Arc::as_ref), &conn_id)
                                .await
                        } else if matches!(
                            method.as_str(),
                            "sessions.subscribe"
                                | "sessions.messages.subscribe"
                                | "sessions.messages.unsubscribe"
                        ) {
                            state
                                .rpc
                                .subscribe_with_pins(
                                    &req,
                                    live_updates.then_some(&mut subscriptions),
                                    &pins,
                                )
                                .await
                        } else if method == "system.info" && wire == Wire::V4 && role == "operator"
                        {
                            system_info::collect(&req.params, state.started)
                        } else if method == "system-presence" && wire == Wire::V4 {
                            state.rpc.viewer_presence(online.as_ref()).await
                        } else if matches!(
                            method.as_str(),
                            "presence.activity" | "presence.query" | "sessions.viewers.set"
                        ) {
                            state
                                .rpc
                                .handle_client_info(
                                    &req,
                                    online.as_ref().zip(state.profiles.as_ref()),
                                )
                                .await
                        } else if board_tabs::handles(&method) {
                            let caller = online.as_ref().zip(subscriptions.principal.as_ref());
                            state
                                .rpc
                                .board(&req, caller, || {
                                    live_settings.try_lock().ok().filter(|guard| {
                                        guard.auth == settings.auth && !out_tx.is_closed()
                                    })
                                })
                                .await
                        } else if session_card::handles(&method) {
                            let caller = online.as_ref().zip(subscriptions.principal.as_ref());
                            state
                                .rpc
                                .progress_card(&req, caller, || {
                                    live_settings.try_lock().ok().filter(|guard| {
                                        guard.auth == settings.auth && !out_tx.is_closed()
                                    })
                                })
                                .await
                        } else if tasks::handles(&method) {
                            let caller = online.as_ref().zip(subscriptions.principal.as_ref()).map(
                                |(peer, principal)| tasks::Caller {
                                    peer,
                                    principal,
                                    chat: local_chat,
                                    connection: &conn_id,
                                    out: &out_tx,
                                },
                            );
                            let Some(reply) = state.tasks.dispatch(&state.rpc, &req, caller).await
                            else {
                                continue;
                            };
                            reply
                        } else if questions::handles(&method) {
                            let Some(reply) = state
                                .questions
                                .dispatch(&state.rpc, questions.as_mut(), &req)
                                .await
                            else {
                                continue;
                            };
                            reply
                        } else if crate::gateway::local_chat::audit::handles(&method) {
                            match local_chat {
                                Some(chat) => {
                                    chat.audit(
                                        &req,
                                        &conn_id,
                                        subscriptions.principal.is_some(),
                                        || {
                                            live_settings
                                                .try_lock()
                                                .ok()
                                                .filter(|guard| guard.auth == settings.auth)
                                        },
                                    )
                                    .await
                                }
                                None => RpcDispatchOutcome::Error {
                                    code: 503,
                                    message: "local audit not available".into(),
                                    details: None,
                                },
                            }
                        } else if crate::gateway::involvement::handles(&method) {
                            state
                                .rpc
                                .set_involvement(&req, subscriptions.viewer.as_ref(), || {
                                    live_settings
                                        .try_lock()
                                        .ok()
                                        .filter(|s| !out_tx.is_closed() && s.auth == settings.auth)
                                })
                                .await
                        } else if crate::gateway::catalog_reads::handles(&method) {
                            state
                                .rpc
                                .catalog_read(&req, subscriptions.principal.as_ref(), || {
                                    live_settings
                                        .try_lock()
                                        .ok()
                                        .filter(|guard| guard.auth == settings.auth)
                                })
                                .await
                        } else if crate::gateway::session_streams::observes(&method) {
                            state.rpc.observer_visibility(&req, &mut subscriptions, || {
                                live_settings.try_lock().ok().filter(|s| {
                                    live_updates
                                        && local_chat.is_some()
                                        && !out_tx.is_closed()
                                        && s.auth == settings.auth
                                })
                            })
                        } else if crate::gateway::speech_choice::handles(&method) {
                            state
                                .rpc
                                .speech_choice(&req, subscriptions.principal.as_ref(), || {
                                    live_settings
                                        .try_lock()
                                        .ok()
                                        .filter(|guard| guard.auth == settings.auth)
                                })
                                .await
                        } else if crate::gateway::session_hover::handles(&method) {
                            state
                                .rpc
                                .session_hover(&req, subscriptions.principal.as_ref(), || {
                                    live_settings
                                        .try_lock()
                                        .ok()
                                        .filter(|guard| guard.auth == settings.auth)
                                })
                                .await
                        } else if crate::gateway::update_state::handles(&method) {
                            state
                                .rpc
                                .update_status(&req, subscriptions.principal.as_ref(), || {
                                    live_settings
                                        .try_lock()
                                        .ok()
                                        .filter(|guard| guard.auth == settings.auth)
                                })
                                .await
                        } else if crate::gateway::transcript_archive::handles(&method) {
                            state.rpc.transcript_read(
                                &req,
                                subscriptions.principal.as_ref(),
                                || {
                                    live_settings.try_lock().ok().filter(|guard| {
                                        guard.auth == settings.auth && !out_tx.is_closed()
                                    })
                                },
                            )
                        } else if crate::gateway::session_storage::handles(&method) {
                            state
                                .rpc
                                .session_storage_status(
                                    &req,
                                    subscriptions.principal.as_ref(),
                                    || {
                                        live_settings
                                            .try_lock()
                                            .ok()
                                            .filter(|guard| guard.auth == settings.auth)
                                    },
                                )
                                .await
                        } else if crate::gateway::tool_usage::handles(&method) {
                            state
                                .rpc
                                .tool_usage(&req, subscriptions.principal.as_ref(), || {
                                    live_settings
                                        .try_lock()
                                        .ok()
                                        .filter(|guard| guard.auth == settings.auth)
                                })
                                .await
                        } else if method == "users.setavatar" {
                            if let Some((store, actor)) = state
                                .profiles
                                .as_ref()
                                .zip(subscriptions.principal.as_ref())
                            {
                                let guard = live_settings.clone();
                                let expected = settings.auth.clone();
                                let socket = out_tx.clone();
                                store
                                    .update_avatar(&req.params, actor, move || {
                                        guard.try_lock_owned().ok().filter(|current| {
                                            current.auth == expected && !socket.is_closed()
                                        })
                                    })
                                    .await
                            } else {
                                RpcDispatchOutcome::Error {
                                    code: 403,
                                    message: "profile image requires a signed local profile".into(),
                                    details: None,
                                }
                            }
                        } else if crate::gateway::local_profiles::handles(&method) {
                            state
                                .rpc
                                .local_profile(
                                    &req,
                                    state.profiles.as_ref(),
                                    subscriptions.principal.as_ref(),
                                )
                                .await
                        } else if let Some(chat) = state
                            .local_chat
                            .as_ref()
                            .filter(|_| needs_session_fence(&method, &req.params))
                        {
                            chat.session_mutation(&req).await
                        } else if method.starts_with("sessions.catalog.") {
                            state
                                .rpc
                                .handle_local_catalog(
                                    &req,
                                    operator_scope_satisfied(&scopes, WRITE_SCOPE),
                                )
                                .await
                        } else if method == "config.get" {
                            state
                                .rpc
                                .config_view(&req, has_scope(&scopes, ADMIN_SCOPE))
                                .await
                        } else if crate::gateway::session_feedback::is_feedback(&method) {
                            state
                                .rpc
                                .handle_feedback(&req, subscriptions.principal.as_ref())
                                .await
                        } else if method.starts_with("sessions.groups.") {
                            let admin = has_scope(&scopes, ADMIN_SCOPE)
                                && !matches!(settings.auth, ResolvedGatewayAuth::None);
                            state.rpc.handle_session_groups(&req, admin).await
                        } else if wire == Wire::V4 && method == "commands.list" {
                            match local_chat {
                                Some(chat) => chat.commands(&req).await,
                                None => RpcDispatchOutcome::Error {
                                    code: 503,
                                    message: "local chat is not configured".into(),
                                    details: None,
                                },
                            }
                        } else if wire == Wire::V4 && method == "sessions.files.preview" {
                            state.rpc.session_files(&req).await
                        } else if wire == Wire::V4 && method == "cron.history" {
                            state.rpc.cron_history_v4(&req).await
                        } else if wire == Wire::V4 && method == "cron.runs" {
                            state.rpc.runs_v4(&req).await
                        } else if wire == Wire::V4 && method == "sessions.usage.logs" {
                            state.rpc.usage_logs_v4(&req).await
                        } else if wire == Wire::V4
                            && method == "sessions.describe"
                            && local_chat.is_some()
                        {
                            state
                                .rpc
                                .describe_for_viewer(
                                    &req,
                                    subscriptions.principal.as_ref(),
                                    subscriptions.viewer.as_ref(),
                                )
                                .await
                        } else if wire == Wire::V4 && method == "sessions.list" {
                            state
                                .rpc
                                .list_for_viewer(&req, &pins, subscriptions.viewer.as_ref())
                                .await
                        } else if wire == Wire::V4 && method == "sessions.search" {
                            let page = state
                                .rpc
                                .search_for_viewer(
                                    &req,
                                    &pins,
                                    search_lines,
                                    subscriptions.viewer.as_ref(),
                                )
                                .await;
                            // Membership can change while acquiring the transcript lock.
                            // Never send a stale list, count or snippet after personal pin edits.
                            if viewing_pins
                                && req.params.get("scope").is_some()
                                && matches!(page, RpcDispatchOutcome::Handled(_))
                            {
                                let current = session_pins::View::for_client(
                                    state.profiles.as_ref(),
                                    subscriptions.principal.as_ref(),
                                    control_read_only,
                                    &req.params,
                                )
                                .await;
                                pins.validate_search_page(current, page)
                            } else {
                                page
                            }
                        } else {
                            state.rpc.handle_request(&req).await
                        };
                        if viewing_pins {
                            if let RpcDispatchOutcome::Handled(result) = &mut outcome {
                                pins.project_result(&state.rpc, &method, result).await;
                            }
                        }
                        if (editing_pins
                            || viewing_pins
                            || crate::gateway::local_profiles::handles(&method)
                            || crate::gateway::local_chat::audit::handles(&method)
                            || crate::gateway::session_hover::handles(&method)
                            || crate::gateway::speech_choice::handles(&method)
                            || crate::gateway::session_streams::observes(&method)
                            || crate::gateway::involvement::handles(&method)
                            || (subscriptions.viewer.is_some()
                                && matches!(
                                    method.as_str(),
                                    "sessions.subscribe" | "sessions.list"
                                ))
                            || crate::gateway::catalog_reads::handles(&method)
                            || crate::gateway::update_state::handles(&method)
                            || crate::gateway::transcript_archive::handles(&method)
                            || crate::gateway::session_storage::handles(&method)
                            || crate::gateway::tool_usage::handles(&method)
                            || tasks::handles(&method)
                            || board_tabs::handles(&method)
                            || session_card::handles(&method)
                            || questions::handles(&method)
                            || companion::handles(&method)
                            || matches!(
                                method.as_str(),
                                "chat.predict"
                                    | "sessions.title.prepare"
                                    | "sessions.describe"
                                    | "sessions.search"
                                    | "system.info"
                            ))
                            && live_settings.lock().await.auth != settings.auth
                        {
                            break;
                        }
                        let response = match outcome {
                            RpcDispatchOutcome::Handled(result) => {
                                if !editing_pins {
                                    state.rpc.invalidate_subscription_rows(&req, &result);
                                }
                                let result = if wire == Wire::V4 && method == "models.list" {
                                    RpcDispatcher::public_model_catalog(result)
                                } else {
                                    result
                                };
                                wire.success(&req.id, result)
                            }
                            RpcDispatchOutcome::Error {
                                code,
                                message,
                                details,
                            } => wire.error(&req.id, code, &message, details),
                            RpcDispatchOutcome::NotHandled => wire.error(
                                &req.id,
                                400,
                                &format!("unknown method: {}", req.method),
                                None,
                            ),
                        };
                        let _ = out_tx.send(Message::Text(response.to_string())).await;
                    }
                    FrameKind::Event
                        if wire == Wire::Legacy && !state.rpc.transcript_installed() =>
                    {
                        let _ = process_event_frame(state.clone(), frame).await;
                    }
                    FrameKind::Event | FrameKind::Resp | FrameKind::Error | FrameKind::Unknown => {}
                }
            }
            Message::Ping(payload) => {
                let _ = out_tx.try_send(Message::Pong(payload));
            }
            Message::Close(_) => break,
            Message::Binary(_) | Message::Pong(_) | Message::Frame(_) => {}
        }
    }

    drop(sidecar);
    if let Some(chat) = local_chat {
        chat.disconnected(&conn_id).await;
    }
    state.broadcaster.unregister(&conn_id).await;
    let _ = stop_writer.send(());
    drop(out_tx);
    let _ = writer.await;
    Ok(())
}

#[derive(Debug, Clone, serde::Serialize)]
struct EventIngressStatus {
    accepted: bool,
    extracted: bool,
    dispatch: &'static str,
    #[serde(rename = "requestId", skip_serializing_if = "Option::is_none")]
    request_id: Option<String>,
    #[serde(rename = "sessionId", skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
}

impl EventIngressStatus {
    fn ignored() -> Self {
        Self {
            accepted: true,
            extracted: false,
            dispatch: "ignored",
            request_id: None,
            session_id: None,
        }
    }
}

async fn process_event_frame(state: Arc<ServerState>, frame: Value) -> EventIngressStatus {
    state.rpc.ingest_event_frame(&frame).await;
    if let Some(event) = frame.get("event").and_then(Value::as_str) {
        let payload = frame.get("payload").cloned().unwrap_or(Value::Null);
        let drop_if_slow = matches!(
            normalize_method(event).as_str(),
            "heartbeat" | "presence" | "tick"
        );
        state
            .broadcaster
            .broadcast_event(event, payload, drop_if_slow)
            .await;
    }

    let Some(mut request) = state.drivers.extract(&frame) else {
        return EventIngressStatus::ignored();
    };
    if request
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .is_none()
    {
        if let Some(resolved) = state
            .rpc
            .resolve_session_for_delivery_hints(&request.raw)
            .await
        {
            request.session_id = Some(resolved);
        }
    }

    let request_id = Some(request.id.clone());
    let session_id = request.session_id.clone();
    match state.scheduler.submit(request).await {
        SubmitOutcome::Dispatch(dispatch_request) => {
            let Ok(slot) = state.inflight.clone().try_acquire_owned() else {
                warn!(
                    "standalone gateway decision queue saturated, dropping request {}",
                    dispatch_request.id
                );
                let _ = state.scheduler.complete(&dispatch_request).await;
                return EventIngressStatus {
                    accepted: true,
                    extracted: true,
                    dispatch: "dropped_capacity",
                    request_id,
                    session_id,
                };
            };
            spawn_session_worker(dispatch_request, slot, state.clone());
            EventIngressStatus {
                accepted: true,
                extracted: true,
                dispatch: "dispatched",
                request_id,
                session_id,
            }
        }
        SubmitOutcome::Queued => EventIngressStatus {
            accepted: true,
            extracted: true,
            dispatch: "queued",
            request_id,
            session_id,
        },
        SubmitOutcome::Dropped {
            request_id,
            session_id,
        } => {
            debug!(
                "standalone gateway session queue dropped request {} (session={})",
                request_id, session_id
            );
            EventIngressStatus {
                accepted: true,
                extracted: true,
                dispatch: "dropped",
                request_id: Some(request_id),
                session_id: Some(session_id),
            }
        }
        SubmitOutcome::IgnoredActivation {
            request_id,
            session_id,
        } => {
            debug!(
                "standalone gateway ignored request {} due to activation (session={})",
                request_id, session_id
            );
            EventIngressStatus {
                accepted: true,
                extracted: true,
                dispatch: "ignored_activation",
                request_id: Some(request_id),
                session_id: Some(session_id),
            }
        }
    }
}

fn spawn_session_worker(
    request: ActionRequest,
    slot: OwnedSemaphorePermit,
    state: Arc<ServerState>,
) {
    tokio::spawn(async move {
        let _permit = slot;
        let mut current = request;
        loop {
            let decision = state.evaluator.evaluate(current.clone()).await;
            state.rpc.record_decision(&current, &decision).await;
            broadcast_decision(&state, &current, &decision).await;
            match state.scheduler.complete(&current).await {
                Some(next) => {
                    current = next;
                }
                None => break,
            }
        }
    });
}

async fn broadcast_decision(state: &ServerState, request: &ActionRequest, decision: &Decision) {
    let frame = decision_event_frame(&state.decision_event, request, decision);
    let event = frame
        .get("event")
        .and_then(Value::as_str)
        .unwrap_or(&state.decision_event);
    let payload = frame.get("payload").cloned().unwrap_or(Value::Null);
    state
        .broadcaster
        .broadcast_event(event, payload, true)
        .await;
}

fn resolve_gateway_auth(gateway: &GatewayConfig) -> ResolvedGatewayAuth {
    let mode = gateway.server.auth_mode;
    let token = gateway
        .token
        .as_deref()
        .map(str::trim)
        .unwrap_or_default()
        .to_owned();
    let password = gateway
        .password
        .as_deref()
        .map(str::trim)
        .unwrap_or_default()
        .to_owned();
    match mode {
        GatewayAuthMode::None => ResolvedGatewayAuth::None,
        // Missing explicit credentials must fail closed during live reload.
        GatewayAuthMode::Token => ResolvedGatewayAuth::Token(token),
        GatewayAuthMode::Password => ResolvedGatewayAuth::Password(password),
        GatewayAuthMode::Auto => {
            if !password.is_empty() {
                ResolvedGatewayAuth::Password(password)
            } else if !token.is_empty() {
                ResolvedGatewayAuth::Token(token)
            } else {
                ResolvedGatewayAuth::None
            }
        }
    }
}

fn authorize_connect(
    auth: &ResolvedGatewayAuth,
    provided: Option<&ConnectAuthPayload>,
) -> std::result::Result<(), &'static str> {
    match auth {
        ResolvedGatewayAuth::None => Ok(()),
        ResolvedGatewayAuth::Token(expected) => {
            let provided = provided
                .and_then(|p| p.token.as_deref())
                .map(str::trim)
                .unwrap_or_default();
            if provided.is_empty() {
                return Err("missing gateway token");
            }
            if !secret_matches(provided, expected) {
                return Err("gateway token mismatch");
            }
            Ok(())
        }
        ResolvedGatewayAuth::Password(expected) => {
            let provided = provided
                .and_then(|p| p.password.as_deref())
                .map(str::trim)
                .unwrap_or_default();
            if provided.is_empty() {
                return Err("missing gateway password");
            }
            if !secret_matches(provided, expected) {
                return Err("gateway password mismatch");
            }
            Ok(())
        }
    }
}

// Port of shared/operator-scope-compat. This is an additional restriction;
// the Rust role and method checks still run even for a compatible grant.
fn operator_scope_satisfied(scopes: &[String], required: &str) -> bool {
    has_scope(scopes, ADMIN_SCOPE)
        || (required.starts_with("operator.")
            && (has_scope(scopes, required)
                || (matches!(
                    required,
                    READ_SCOPE
                        | "operator.talk"
                        | "operator.cron"
                        | "operator.sessions.read"
                        | "operator.sessions.write"
                ) && has_scope(scopes, WRITE_SCOPE))
                || (required == "operator.sessions.read"
                    && (has_scope(scopes, READ_SCOPE)
                        || has_scope(scopes, "operator.sessions.write")))))
}

fn check_method(wire: Wire, method: &str, role: &str, scopes: &[String]) -> Option<String> {
    if (crate::gateway::local_chat::audit::handles(method)
        || crate::gateway::involvement::handles(method)
        || crate::gateway::session_hover::handles(method)
        || crate::gateway::speech_choice::handles(method)
        || board_tabs::handles(method)
        || crate::gateway::session_streams::observes(method)
        || crate::gateway::catalog_reads::handles(method))
        && (wire != Wire::V4 || role != "operator")
    {
        return Some("requires signed local operator".into());
    }
    if (crate::gateway::update_state::handles(method)
        || crate::gateway::transcript_archive::handles(method)
        || crate::gateway::session_storage::handles(method)
        || crate::gateway::tool_usage::handles(method))
        && (wire != Wire::V4 || role != "operator" || !has_scope(scopes, ADMIN_SCOPE))
    {
        return Some("requires signed v4 operator.admin scope".into());
    }
    if wire != Wire::V4 && gateway_catalog::retirement(method).is_some() {
        return Some("retirement guidance requires an authenticated v4 gateway".into());
    }
    if (crate::gateway::local_profiles::is_discovery(method)
        || matches!(method, "users.background.get" | "users.setavatar"))
        && wire != Wire::V4
    {
        return Some("personal discovery requires a signed v4 operator".to_owned());
    }
    if method == "commands.list" && wire != Wire::V4 {
        return Some("command discovery requires an authenticated v4 operator".to_owned());
    }
    if method == "sessions.files.preview" && wire != Wire::V4 {
        return Some("file preview requires an authenticated v4 gateway".to_owned());
    }
    if method == "cron.history" && wire != Wire::V4 {
        return Some("cron.history requires an authenticated v4 gateway".to_owned());
    }
    if method == "system.info" && (wire != Wire::V4 || !system_info::SUPPORTED) {
        return Some("system.info requires a supported authenticated v4 gateway".to_owned());
    }
    // Config writes can select a local store or change provider settings.
    // Legacy clients must not bypass the v4 administrator boundary.
    if matches!(
        method,
        "config.patch" | "config.apply" | "config.set" | "secrets.reload"
    ) && !has_scope(scopes, ADMIN_SCOPE)
    {
        return Some(format!("missing scope: {ADMIN_SCOPE}"));
    }
    if wire == Wire::V4 {
        if method == "connect" {
            return Some("connection already established".to_owned());
        }
        if let Some((required, _)) = gateway_catalog::policy(method) {
            if required == "node" && role != "node" {
                return Some("unauthorized role".to_owned());
            }
            // The local create DTO accepts ordinary operator sessions only.
            // In particular, no cwd, node, worktree, launch or policy fields.
            let required = match (method, required) {
                ("sessions.create", "dynamic") => WRITE_SCOPE,
                _ => required,
            };
            if !operator_scope_satisfied(scopes, required) {
                return Some(format!("missing scope: {required}"));
            }
            if questions::handles(method) && required == "operator.questions" && role == "operator"
            {
                return None;
            }
            // v4 has dedicated local chat and group handlers. Presets
            // require an authenticated administrator even for reads.
            if matches!(
                method,
                "sessions.send"
                    | "sessions.groups.create"
                    | "sessions.groups.rename"
                    | "sessions.groups.delete"
                    | "sessions.groups.put"
            ) && required == WRITE_SCOPE
                && role == "operator"
            {
                return None;
            }
        }
    }
    authorize_gateway_method(method, role, scopes)
}

fn authorize_gateway_method(method: &str, role: &str, scopes: &[String]) -> Option<String> {
    if method == "connect" {
        return None;
    }
    if NODE_ROLE_METHODS.contains(&method) {
        if role == "node" {
            return None;
        }
        return Some(format!("unauthorized role: {}", role));
    }
    if role == "node" {
        return Some(format!("unauthorized role: {}", role));
    }
    if role != "operator" {
        return Some(format!("unauthorized role: {}", role));
    }
    if has_scope(scopes, ADMIN_SCOPE) {
        return None;
    }
    if APPROVAL_METHODS.contains(&method) && !has_scope(scopes, APPROVALS_SCOPE) {
        return Some(format!("missing scope: {}", APPROVALS_SCOPE));
    }
    if PAIRING_METHODS.contains(&method) && !has_scope(scopes, PAIRING_SCOPE) {
        return Some(format!("missing scope: {}", PAIRING_SCOPE));
    }
    if READ_METHODS.contains(&method)
        && !(has_scope(scopes, READ_SCOPE) || has_scope(scopes, WRITE_SCOPE))
    {
        return Some(format!("missing scope: {}", READ_SCOPE));
    }
    if WRITE_METHODS.contains(&method) && !has_scope(scopes, WRITE_SCOPE) {
        return Some(format!("missing scope: {}", WRITE_SCOPE));
    }
    if APPROVAL_METHODS.contains(&method)
        || PAIRING_METHODS.contains(&method)
        || READ_METHODS.contains(&method)
        || WRITE_METHODS.contains(&method)
    {
        return None;
    }
    if method.starts_with("exec.approvals.") {
        return Some(format!("missing scope: {}", ADMIN_SCOPE));
    }
    if method.starts_with("config.")
        || method.starts_with("wizard.")
        || method.starts_with("update.")
        || method == "channels.logout"
        || method == "agents.create"
        || method == "agents.update"
        || method == "agents.delete"
        || method == "skills.install"
        || method == "skills.update"
        || method == "cron.add"
        || method == "cron.update"
        || method == "cron.remove"
        || method == "cron.run"
        || method == "sessions.patch"
        || method == "sessions.reset"
        || method == "sessions.delete"
        || method == "sessions.compact"
    {
        return Some(format!("missing scope: {}", ADMIN_SCOPE));
    }
    Some(format!("missing scope: {}", ADMIN_SCOPE))
}

fn has_event_scope(event: &str, role: &str, scopes: &[String]) -> bool {
    if role != "operator" {
        return false;
    }
    if has_scope(scopes, ADMIN_SCOPE) {
        return true;
    }
    let event = normalize_method(event);
    if EVENT_SCOPE_APPROVALS.contains(&event.as_str()) {
        return has_scope(scopes, APPROVALS_SCOPE);
    }
    if EVENT_SCOPE_PAIRING.contains(&event.as_str()) {
        return has_scope(scopes, PAIRING_SCOPE);
    }
    true
}

fn has_scope(scopes: &[String], expected: &str) -> bool {
    scopes
        .iter()
        .any(|scope| scope.eq_ignore_ascii_case(expected))
}

fn normalize_role(role: Option<&str>) -> Option<String> {
    let normalized = role.unwrap_or("operator").trim().to_ascii_lowercase();
    match normalized.as_str() {
        "operator" | "node" => Some(normalized),
        _ => None,
    }
}

fn normalize_method(value: &str) -> String {
    value.trim().to_ascii_lowercase()
}

fn normalize_scopes(scopes: Option<Vec<String>>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(values) = scopes {
        for scope in values {
            let trimmed = scope.trim();
            if trimmed.is_empty() {
                continue;
            }
            if out
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(trimmed))
            {
                continue;
            }
            out.push(trimmed.to_owned());
        }
    }
    out
}

fn close_frame(code: u16, reason: &'static str) -> CloseFrame<'static> {
    CloseFrame {
        code: CloseCode::from(code),
        reason: reason.into(),
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::from_secs(0))
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::Arc;
    use std::time::Duration;

    use anyhow::Result;
    use async_trait::async_trait;
    use futures_util::{SinkExt, StreamExt};
    use serde_json::{json, Value};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;
    use tokio::sync::{mpsc, oneshot};
    use tokio_tungstenite::connect_async;
    use tokio_tungstenite::tungstenite::Message;

    use crate::config::{
        GatewayAuthMode, GatewayConfig, GatewayRuntimeMode, GatewayServerConfig,
        GroupActivationMode, SessionQueueMode,
    };
    use crate::security::ActionEvaluator;
    use crate::types::{ActionRequest, Decision, DecisionAction};

    use super::{
        authorize_gateway_method, parse_channel_webhook_route, GatewayBroadcaster, GatewayServer,
    };

    struct AllowEvaluator;

    #[async_trait]
    impl ActionEvaluator for AllowEvaluator {
        async fn evaluate(&self, _request: ActionRequest) -> Decision {
            Decision {
                action: DecisionAction::Allow,
                risk_score: 0,
                reasons: vec!["ok".to_owned()],
                tags: vec![],
                source: "stub".to_owned(),
            }
        }
    }

    fn reserve_bind() -> Result<String> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        drop(listener);
        Ok(addr.to_string())
    }

    fn test_gateway(bind: String) -> GatewayConfig {
        GatewayConfig {
            url: "ws://127.0.0.1:18789/ws".to_owned(),
            token: Some("cp1-token".to_owned()),
            password: None,
            runtime_mode: GatewayRuntimeMode::StandaloneServer,
            server: GatewayServerConfig {
                local_chat: None,
                device_profiles_path: None,
                bind,
                http_bind: None,
                auth_mode: GatewayAuthMode::Token,
                handshake_timeout_ms: 3_000,
                event_queue_capacity: 8,
                reload_interval_secs: 0,
                tick_interval_ms: 30_000,
            },
        }
    }

    async fn ws_connect(
        url: &str,
        role: &str,
        scopes: &[&str],
        token: &str,
    ) -> Result<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    > {
        let mut ws = connect_ws_with_retry(url).await?;
        let challenge = ws
            .next()
            .await
            .ok_or_else(|| anyhow::anyhow!("missing challenge"))??;
        let challenge_frame: Value = serde_json::from_str(challenge.to_text()?)?;
        assert_eq!(
            challenge_frame.get("event").and_then(Value::as_str),
            Some("connect.challenge")
        );

        let connect_req = json!({
            "type": "req",
            "id": "connect-1",
            "method": "connect",
            "params": {
                "client": { "id": "control-ui", "version": "1.0.0", "platform": "test", "mode": "desktop" },
                "role": role,
                "scopes": scopes,
                "auth": { "token": token }
            }
        });
        ws.send(Message::Text(connect_req.to_string())).await?;
        let connect_resp = ws
            .next()
            .await
            .ok_or_else(|| anyhow::anyhow!("missing connect resp"))??;
        let connect_json: Value = serde_json::from_str(connect_resp.to_text()?)?;
        assert_eq!(
            connect_json.pointer("/ok").and_then(Value::as_bool),
            Some(true)
        );
        assert_eq!(
            connect_json.pointer("/result/type").and_then(Value::as_str),
            Some("hello-ok")
        );
        Ok(ws)
    }

    async fn ws_connect_with_hello(
        url: &str,
        role: &str,
        scopes: &[&str],
        token: &str,
    ) -> Result<(
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        Value,
    )> {
        let mut ws = connect_ws_with_retry(url).await?;
        let challenge = ws
            .next()
            .await
            .ok_or_else(|| anyhow::anyhow!("missing challenge"))??;
        let challenge_frame: Value = serde_json::from_str(challenge.to_text()?)?;
        assert_eq!(
            challenge_frame.get("event").and_then(Value::as_str),
            Some("connect.challenge")
        );
        let connect_req = json!({
            "type": "req",
            "id": "connect-hello-1",
            "method": "connect",
            "params": {
                "client": { "id": "control-ui", "version": "1.0.0", "platform": "test", "mode": "desktop" },
                "role": role,
                "scopes": scopes,
                "auth": { "token": token }
            }
        });
        ws.send(Message::Text(connect_req.to_string())).await?;
        let connect_resp = ws
            .next()
            .await
            .ok_or_else(|| anyhow::anyhow!("missing connect resp"))??;
        let connect_json: Value = serde_json::from_str(connect_resp.to_text()?)?;
        assert_eq!(
            connect_json.pointer("/ok").and_then(Value::as_bool),
            Some(true)
        );
        let hello = connect_json
            .get("result")
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("missing hello result"))?;
        Ok((ws, hello))
    }

    async fn connect_ws_with_retry(
        url: &str,
    ) -> Result<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    > {
        let mut last_err: Option<anyhow::Error> = None;
        for attempt in 0..5 {
            match connect_async(url).await {
                Ok((ws, _)) => return Ok(ws),
                Err(err) => {
                    last_err = Some(err.into());
                    if attempt < 4 {
                        tokio::time::sleep(Duration::from_millis(30 * (attempt + 1) as u64)).await;
                    }
                }
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow::anyhow!("websocket connect failed")))
    }

    fn response_body_slice(raw: &[u8]) -> Result<&[u8]> {
        if let Some(idx) = raw.windows(4).position(|chunk| chunk == b"\r\n\r\n") {
            return Ok(&raw[idx + 4..]);
        }
        if let Some(idx) = raw.windows(2).position(|chunk| chunk == b"\n\n") {
            return Ok(&raw[idx + 2..]);
        }
        anyhow::bail!("missing HTTP body");
    }

    async fn http_get_json_once(bind: &str, path: &str) -> Result<Value> {
        let mut stream = TcpStream::connect(bind).await?;
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {bind}\r\nAuthorization: Bearer cp1-token\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).await?;
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await?;
        let body = response_body_slice(&raw)?;
        Ok(serde_json::from_slice(body)?)
    }

    async fn http_get_json(bind: &str, path: &str) -> Result<Value> {
        let mut last_err: Option<anyhow::Error> = None;
        for attempt in 0..3 {
            match http_get_json_once(bind, path).await {
                Ok(value) => return Ok(value),
                Err(err) => {
                    last_err = Some(err);
                    if attempt < 2 {
                        tokio::time::sleep(Duration::from_millis(30)).await;
                    }
                }
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow::anyhow!("control-http GET failed")))
    }

    async fn http_post_json_once(bind: &str, path: &str, payload: &Value) -> Result<Value> {
        let mut stream = TcpStream::connect(bind).await?;
        let body = serde_json::to_vec(payload)?;
        let request = format!(
            "POST {path} HTTP/1.1\r\nHost: {bind}\r\nAuthorization: Bearer cp1-token\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(request.as_bytes()).await?;
        stream.write_all(&body).await?;
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await?;
        let response_body = response_body_slice(&raw)?;
        Ok(serde_json::from_slice(response_body)?)
    }

    async fn http_post_json(bind: &str, path: &str, payload: &Value) -> Result<Value> {
        let mut last_err: Option<anyhow::Error> = None;
        for attempt in 0..3 {
            match http_post_json_once(bind, path, payload).await {
                Ok(value) => return Ok(value),
                Err(err) => {
                    last_err = Some(err);
                    if attempt < 2 {
                        tokio::time::sleep(Duration::from_millis(30)).await;
                    }
                }
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow::anyhow!("control-http POST failed")))
    }

    #[test]
    fn authorize_gateway_method_allows_write_scope_for_control_ui_orchestration_methods() {
        let scopes = vec!["operator.write".to_owned()];
        for method in [
            "browser.open",
            "canvas.present",
            "web.login.start",
            "auth.oauth.start",
            "auth.oauth.import",
            "wizard.start",
            "config.patch",
            "config.apply",
        ] {
            assert_eq!(
                authorize_gateway_method(method, "operator", &scopes),
                None,
                "method {method} should be writable by operator.write scope"
            );
        }
    }

    #[test]
    fn config_mutations_require_admin_on_both_protocols() {
        for wire in [super::Wire::Legacy, super::Wire::V4] {
            for method in [
                "config.set",
                "config.patch",
                "config.apply",
                "secrets.reload",
            ] {
                assert!(super::check_method(
                    wire,
                    method,
                    "operator",
                    &[super::WRITE_SCOPE.into()]
                )
                .is_some());
                assert!(super::check_method(
                    wire,
                    method,
                    "operator",
                    &[super::ADMIN_SCOPE.into()]
                )
                .is_none());
            }
        }
    }

    #[tokio::test]
    async fn archive_endpoint_rejects_legacy_even_with_an_admin_token() -> Result<()> {
        let bind = reserve_bind()?;
        let url = format!("ws://{bind}");
        let server = GatewayServer::transcript_snapshot(
            test_gateway(bind),
            br#"{"version":1,"sessions":[]}"#.as_slice(),
        )?;
        let (end, stop) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            server
                .serve_snapshot(async {
                    let _ = stop.await;
                })
                .await
        });
        let mut ws = connect_ws_with_retry(&url).await?;
        let challenge = ws.next().await.unwrap()?;
        assert!(challenge.to_text()?.contains("connect.challenge"));
        let request = json!({"type":"req","id":"closed","method":"connect","params":{
            "client":{"id":"control-ui","version":"1.0","platform":"test","mode":"desktop"},
            "role":"operator","scopes":["operator.admin"],"auth":{"token":"cp1-token"}
        }});
        ws.send(Message::Text(request.to_string())).await?;
        let answer = tokio::time::timeout(Duration::from_secs(3), ws.next())
            .await?
            .unwrap()?;
        let reply: Value = serde_json::from_str(answer.to_text()?)?;
        assert_eq!(reply.get("ok"), Some(&json!(false)));
        assert!(answer
            .to_text()?
            .contains("offline archive requires protocol v4"));
        end.send(()).ok();
        task.await??;
        Ok(())
    }

    #[test]
    fn archive_constructor_and_private_scope_are_stricter_than_the_portable_schema() {
        use super::{
            check_method, gateway_catalog, legacy_methods, private_data_denied,
            ResolvedGatewayAuth, Wire,
        };
        for name in [
            "transcripts.list",
            "transcripts.get",
            "transcripts.export",
            "transcripts.status",
        ] {
            assert_eq!(gateway_catalog::policy(name), Some(("operator.read", true)));
            assert!(!legacy_methods().contains(&name));
            assert!(private_data_denied(
                &ResolvedGatewayAuth::None,
                &format!(" {} ", name.to_ascii_uppercase())
            ));
            for scope in [
                "operator.read",
                "operator.write",
                "operator.questions",
                "operator.sessions.read",
            ] {
                assert!(check_method(Wire::V4, name, "operator", &[scope.to_owned()]).is_some());
            }
            let admin = ["operator.admin".to_owned()];
            assert!(check_method(Wire::V4, name, "operator", &admin).is_none());
            assert!(check_method(Wire::V4, name, "node", &admin).is_some());
            assert!(check_method(Wire::Legacy, name, "operator", &admin).is_some());
            assert!(check_method(Wire::V4, name, "operator", &[]).is_some());
        }
        let body = br#"{"version":1,"sessions":[]}"#;
        let checked = test_gateway("127.0.0.1:0".into());
        let ready = GatewayServer::transcript_snapshot(checked.clone(), body.as_slice()).unwrap();
        assert!(ready.rpc.transcript_installed());
        assert!(GatewayServer::transcript_snapshot(checked.clone(), b"bad".as_slice()).is_err());
        struct NeverRead;
        impl std::io::Read for NeverRead {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                panic!("denied settings must reject before reading the pipe")
            }
        }
        for change in 0..8 {
            let mut gateway = checked.clone();
            match change {
                0 => gateway.server.bind = "0.0.0.0:0".into(),
                1 => gateway.server.auth_mode = GatewayAuthMode::None,
                2 => gateway.token = Some(" ".into()),
                3 => gateway.server.http_bind = Some("127.0.0.1:0".into()),
                4 => gateway.runtime_mode = GatewayRuntimeMode::BridgeClient,
                5 => gateway.server.device_profiles_path = Some("never-read".into()),
                6 => {
                    gateway.server.local_chat = Some(crate::config::LocalChatConfig {
                        enable_suggestions: false,
                        enable_companion: false,
                        address: "127.0.0.1:9".parse().unwrap(),
                        model: "none".into(),
                    })
                }
                _ => gateway.server.bind = "invalid".into(),
            }
            assert!(GatewayServer::transcript_snapshot(gateway, NeverRead).is_err());
        }
    }

    #[test]
    fn local_activity_requires_v4_and_the_assigned_policy() {
        use super::{
            check_method, gateway_catalog, legacy_methods, normalize_method, private_data_denied,
            ResolvedGatewayAuth, Wire,
        };
        let legacy = legacy_methods();
        for (spelling, required) in [
            ("storage.locations.list", "operator.read"),
            ("sessions.setInvolvement", "operator.read"),
            ("sessions.observer.visibility", "operator.read"),
            ("controlUi.sessionPreview", "operator.read"),
            ("tts.personas", "operator.read"),
            ("users.setAvatar", "operator.read"),
            ("audit.list", "operator.read"),
            ("audit.activity.list", "operator.read"),
            ("audit.run.inspect", "operator.read"),
            ("update.status", "operator.admin"),
            ("sessions.storage.status", "operator.admin"),
            ("toolUsage.status", "operator.admin"),
            ("toolUsage.import", "operator.admin"),
            ("toolUsage.reset", "operator.admin"),
        ] {
            let name = normalize_method(spelling);
            let allowed = |wire, role, scope: &str| {
                check_method(wire, &name, role, &[scope.to_owned()]).is_none()
            };
            assert_eq!(gateway_catalog::policy(spelling), Some((required, true)));
            assert!(!legacy.contains(&spelling));
            assert!(private_data_denied(&ResolvedGatewayAuth::None, spelling));
            assert!(private_data_denied(
                &ResolvedGatewayAuth::None,
                &format!(" {} ", spelling.to_ascii_uppercase())
            ));
            assert_eq!(
                allowed(Wire::V4, "operator", "operator.read"),
                required == "operator.read"
            );
            assert_eq!(
                allowed(Wire::V4, "operator", "operator.write"),
                required == "operator.read"
            );
            assert!(allowed(Wire::V4, "operator", "operator.admin"));
            assert!(!allowed(Wire::V4, "operator", "operator.questions"));
            assert!(!allowed(Wire::V4, "operator", "operator.sessions.read"));
            assert!(!allowed(Wire::V4, "node", "operator.admin"));
            assert!(!allowed(Wire::Legacy, "operator", "operator.admin"));
            assert!(check_method(Wire::V4, &name, "operator", &[]).is_some());
        }
    }

    #[test]
    fn local_speech_choice_requires_a_signed_v4_writer() {
        use super::{
            check_method, gateway_catalog, legacy_methods, normalize_method, private_data_denied,
            ResolvedGatewayAuth, Wire,
        };
        let spelling = "tts.setPersona";
        let method = normalize_method(spelling);
        assert_eq!(
            gateway_catalog::policy(spelling),
            Some(("operator.write", true))
        );
        assert!(!legacy_methods().contains(&spelling));
        assert!(private_data_denied(
            &ResolvedGatewayAuth::None,
            " TTS.SETPERSONA "
        ));
        for scope in [
            "operator.read",
            "operator.admin",
            "operator.write",
            "operator.questions",
        ] {
            let scopes = [scope.to_owned()];
            assert_eq!(
                check_method(Wire::V4, &method, "operator", &scopes).is_none(),
                matches!(scope, "operator.admin" | "operator.write")
            );
            assert!(check_method(Wire::V4, &method, "node", &scopes).is_some());
            assert!(check_method(Wire::Legacy, &method, "operator", &scopes).is_some());
        }
    }

    #[test]
    fn board_layout_requires_a_local_signed_profile_and_method_scope() {
        use super::{
            check_method, gateway_catalog, legacy_methods, normalize_method, private_data_denied,
            ResolvedGatewayAuth, Wire,
        };
        for (spelling, scope) in [
            ("board.get", "operator.read"),
            ("board.update", "operator.write"),
        ] {
            let method = normalize_method(spelling);
            assert_eq!(gateway_catalog::policy(spelling), Some((scope, true)));
            assert!(!legacy_methods().contains(&spelling));
            assert!(private_data_denied(
                &ResolvedGatewayAuth::None,
                &spelling.to_uppercase()
            ));
            for claim in [
                "operator.read",
                "operator.write",
                "operator.admin",
                "operator.questions",
            ] {
                let scopes = [claim.to_owned()];
                let expect = matches!(claim, "operator.admin" | "operator.write") || claim == scope;
                assert_eq!(
                    check_method(Wire::V4, &method, "operator", &scopes).is_none(),
                    expect
                );
                assert!(check_method(Wire::Legacy, &method, "operator", &scopes).is_some());
                assert!(check_method(Wire::V4, &method, "node", &scopes).is_some());
            }
        }
    }

    #[test]
    fn command_catalog_requires_authenticated_v4_operators() {
        use super::{check_method, legacy_methods, private_data_denied, ResolvedGatewayAuth, Wire};
        let name = "commands.list";
        assert!(!legacy_methods().contains(&name));
        assert!(private_data_denied(&ResolvedGatewayAuth::None, name));
        for scope in ["operator.read", "operator.write", "operator.admin"] {
            let grants = [scope.to_owned()];
            assert!(check_method(Wire::V4, name, "operator", &grants).is_none());
            assert!(check_method(Wire::V4, name, "node", &grants).is_some());
            assert!(check_method(Wire::Legacy, name, "operator", &grants).is_some());
        }
        assert!(check_method(Wire::V4, name, "operator", &[]).is_some());
    }

    #[test]
    fn old_skills_guidance_checks_roles_before_reporting_retirement() {
        use super::{
            check_method, gateway_catalog, legacy_methods, normalize_method, private_data_denied,
            ResolvedGatewayAuth, Wire,
        };
        let legacy = legacy_methods();
        for spelling in gateway_catalog::RETIRED {
            let name = normalize_method(spelling);
            let allowed = |wire, role, scope: &str| {
                check_method(wire, &name, role, &[scope.to_owned()]).is_none()
            };
            let read = gateway_catalog::policy(spelling) == Some(("operator.read", true));
            assert_eq!(
                allowed(Wire::V4, "operator", "operator.read"),
                read,
                "{name}"
            );
            assert_eq!(
                allowed(Wire::V4, "operator", "operator.write"),
                read,
                "{name}"
            );
            assert!(allowed(Wire::V4, "operator", "operator.admin"));
            assert!(!allowed(Wire::V4, "node", "operator.admin"));
            assert!(!allowed(Wire::V4, "operator", "operator.questions"));
            assert!(!allowed(Wire::Legacy, "operator", "operator.admin"));
            assert!(private_data_denied(&ResolvedGatewayAuth::None, spelling));
            assert!(!legacy.contains(spelling));
        }
    }

    #[test]
    fn questions_require_a_v4_operator_with_explicit_scope() {
        for name in [
            "question.request",
            "question.get",
            "question.waitanswer",
            "question.list",
            "question.resolve",
        ] {
            for scope in ["operator.questions", "operator.admin"] {
                assert!(
                    super::check_method(super::Wire::V4, name, "operator", &[scope.into()])
                        .is_none()
                );
            }
            for scope in [
                "operator.read",
                "operator.write",
                "operator.approvals",
                "operator.pairing",
            ] {
                assert!(
                    super::check_method(super::Wire::V4, name, "operator", &[scope.into()])
                        .is_some()
                );
            }
            assert!(super::check_method(
                super::Wire::V4,
                name,
                "node",
                &["operator.questions".into()]
            )
            .is_some());
            assert!(super::check_method(
                super::Wire::Legacy,
                name,
                "operator",
                &["operator.questions".into()]
            )
            .is_some());
        }
    }

    #[test]
    fn only_v4_operator_readers_can_request_file_previews() {
        use super::{check_method, legacy_methods, Wire};
        let name = "sessions.files.preview";
        assert!(!legacy_methods().contains(&name));
        for scope in ["operator.read", "operator.write", "operator.admin"] {
            let scopes = [scope.to_owned()];
            assert!(check_method(Wire::V4, name, "operator", &scopes).is_none());
            assert!(check_method(Wire::V4, name, "node", &scopes).is_some());
            assert!(check_method(Wire::Legacy, name, "operator", &scopes).is_some());
        }
        assert!(check_method(
            Wire::V4,
            name,
            "operator",
            &["operator.sessions.read".to_owned()]
        )
        .is_some());
    }

    #[test]
    fn cron_transcript_is_an_authenticated_v4_operator_read() {
        use super::{check_method, legacy_methods, private_data_denied, ResolvedGatewayAuth, Wire};
        let name = "cron.history";
        assert!(!legacy_methods().contains(&name));
        assert!(private_data_denied(&ResolvedGatewayAuth::None, name));
        for role in ["node", "other"] {
            assert!(check_method(Wire::V4, name, role, &["operator.admin".into()]).is_some());
        }
        assert!(check_method(Wire::V4, name, "operator", &[]).is_some());
        assert!(check_method(Wire::V4, name, "operator", &["operator.pairing".into()]).is_some());
        for scope in ["operator.read", "operator.write", "operator.admin"] {
            let scopes = [scope.to_owned()];
            assert!(check_method(Wire::V4, name, "operator", &scopes).is_none());
            assert!(check_method(Wire::Legacy, name, "operator", &scopes).is_some());
        }
    }

    #[tokio::test]
    async fn v4_cron_history_wire_never_accepts_a_caller_selected_session() -> Result<()> {
        let bind = reserve_bind()?;
        let url = format!("ws://{bind}");
        let server = GatewayServer::new(
            test_gateway(bind),
            "security.decision".to_owned(),
            64,
            SessionQueueMode::Followup,
            GroupActivationMode::Always,
        );
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            server
                .run_until(Arc::new(AllowEvaluator), None, async {
                    let _ = shutdown_rx.await;
                })
                .await
        });
        let mut ws = connect_ws_with_retry(&url).await?;
        let challenge = next_wire(&mut ws).await?;
        assert_eq!(challenge["event"], "connect.challenge");
        let mut connect = crate::gateway_wire::cli_connect("v4", Some("cp1-token"), None);
        connect["params"]["scopes"] = json!(["operator.read"]);
        ws.send(Message::Text(connect.to_string())).await?;
        let hello = next_wire(&mut ws).await?;
        assert!(hello["payload"]["features"]["methods"]
            .as_array()
            .unwrap()
            .contains(&json!("cron.history")));
        for (params, expected) in [
            (json!({"id":"hidden","runId":"secret"}), "UNAVAILABLE"),
            (
                json!({"id":"hidden","runId":"secret","sessionKey":"forbidden"}),
                "INVALID_REQUEST",
            ),
        ] {
            let frame = json!({"type":"req","id":"read","method":"cron.history","params":params});
            ws.send(Message::Text(frame.to_string())).await?;
            let reply = next_wire(&mut ws).await?;
            assert_eq!(reply["ok"], false);
            assert_eq!(reply["error"]["code"], expected);
            for marker in ["hidden", "secret", "forbidden"] {
                assert!(!reply.to_string().contains(marker));
            }
        }
        ws.close(None).await?;
        let _ = shutdown_tx.send(());
        task.await??;
        Ok(())
    }

    #[test]
    fn anonymous_readers_are_not_private_data_operators() {
        use super::{private_data_denied, ResolvedGatewayAuth};
        for name in [
            "agents.workspace.get",
            " Agents.Workspace.List ",
            "question.request",
            "question.get",
            " question.WaitAnswer ",
            "question.list",
            "question.resolve",
            "sessions.files.list",
            "sessions.files.get",
            "sessions.files.preview",
            "sessions.files.set",
            "sessions.files.stat",
            "agents.files.list",
            "agents.files.get",
            "agents.files.set",
            "memory.get",
            " MEMORY.SEARCH ",
            "sessions.catalog.list",
            "sessions.catalog.read",
            "sessions.catalog.route",
            "sessions.catalog.resolve",
            "sessions.catalog.continue",
            "sessions.catalog.archive",
            " Sessions.PatchMany ",
            "sessions.patch",
            "users.list",
            "users.self",
            "users.setDisplayName",
            "users.setAvatar",
            "presence.activity",
            "sessions.viewers.set",
            "presence.query",
            "gateway.identity.get",
            "skills.categories",
            "skills.search",
            "skills.detail",
            "skills.files.get",
            "skills.skillCard",
            "skills.library.list",
            "skills.library.read",
            "skills.library.save",
            "skills.library.mutate",
            "skills.library.upload",
            "users.personalFile.get",
            "users.personalFile.set",
            "progresscard.get",
            "progressCard.put",
            "tasksuggestions.list",
            "sessions.goal.update",
            "sessions.goal.clear",
            "tasksuggestions.create",
            "tasksuggestions.dismiss",
            "tasksuggestions.accept",
            "themes.list",
            "themes.get",
            "themes.set",
            "themes.import",
            "users.prefs.get",
            "users.prefs.set",
            "cron.acknowledgeFailure",
            " Sessions.Companion.Ask ",
            "sessions.companion.reset",
            "sessions.companion.state",
            " Chat.Predict ",
            "Sessions.Title.Prepare",
            " Projects.List ",
            "projects.register",
            "projects.rename",
            "projects.remove",
            " Config.Get ",
            "config.set",
            "config.patch",
            "config.apply",
            "secrets.reload",
            "agent",
            " Edge.Voice.Transcribe ",
            " Voicewake.Routing.Get ",
            "diagnostics.capabilities",
            "diagnostics.lanes",
            "diagnostics.stability",
            "usage.cost",
            "sessions.usage",
            "sessions.usage.logs",
            "sessions.usage.timeseries",
        ] {
            assert!(private_data_denied(&ResolvedGatewayAuth::None, name));
            assert!(!private_data_denied(
                &ResolvedGatewayAuth::Token("local-test".into()),
                name
            ));
        }
        assert!(!private_data_denied(
            &ResolvedGatewayAuth::None,
            "memory.status"
        ));
    }
    #[test]
    fn control_rpc_and_websocket_share_mutation_fences() {
        for (name, params, expected) in [
            ("sessions.catalog.archive", json!({}), true),
            (
                "sessions.patchMany",
                json!({"patch":{"archived":true}}),
                true,
            ),
            ("sessions.patch", json!({"archived":false}), true),
            ("sessions.patch", json!({"category":"foo"}), false),
            ("sessions.reset", json!({}), true),
            ("sessions.list", json!({}), false),
        ] {
            let body = json!({"method":name,"params":params}).to_string();
            let request = super::parse_control_http_rpc_request(body.as_bytes()).unwrap();
            assert_eq!(
                super::needs_session_fence(
                    &super::normalize_method(&request.method),
                    &request.params
                ),
                expected
            );
        }
    }

    #[test]
    fn audio_upload_requires_an_authenticated_admin() {
        use super::{authorize_gateway_method, ADMIN_SCOPE, READ_SCOPE, WRITE_SCOPE};
        for scope in [READ_SCOPE, WRITE_SCOPE] {
            assert!(authorize_gateway_method(
                "edge.voice.transcribe",
                "operator",
                &[scope.to_string()]
            )
            .is_some());
        }
        assert!(authorize_gateway_method(
            "edge.voice.transcribe",
            "operator",
            &[ADMIN_SCOPE.to_string()]
        )
        .is_none());
    }

    #[test]
    fn control_auth_and_bounded_fixed_length_requests() {
        use super::{
            control_authorized, control_headers, parse_http_content_length, ControlHttpRequest,
            ResolvedGatewayAuth,
        };
        let basic = "POST /rpc HTTP/1.1";
        let mut req = ControlHttpRequest {
            method: "POST".into(),
            path: "/rpc".into(),
            body: vec![],
            bearer: None,
            browser_origin: false,
        };
        assert!(control_authorized(&ResolvedGatewayAuth::None, &req, true));
        assert!(!control_authorized(&ResolvedGatewayAuth::None, &req, false));
        req.browser_origin = true;
        assert!(!control_authorized(&ResolvedGatewayAuth::None, &req, true));
        for auth in [
            ResolvedGatewayAuth::Token("fixture".into()),
            ResolvedGatewayAuth::Password("fixture".into()),
        ] {
            req.bearer = Some("wrong".into());
            assert!(!control_authorized(&auth, &req, true));
            req.bearer = Some("fixture".into());
            assert!(control_authorized(&auth, &req, true));
        }
        let bearer = format!("{basic}\r\nAuthorization: Bearer test");
        assert_eq!(
            control_headers(&bearer).unwrap(),
            (Some("test".into()), false)
        );
        assert!(control_headers(&format!("{bearer}\r\nauthorization: Bearer other")).is_err());
        for h in [
            "Content-Length: -1",
            "Transfer-Encoding: chunked",
            "Content-Length: 18446744073709551615",
            "Content-Length: 4\r\ncontent-length: 2",
        ] {
            assert!(parse_http_content_length(&format!("{basic}\r\n{h}")).is_err());
        }
    }

    #[test]
    fn missing_configured_secret_does_not_enable_anonymous_access() {
        let mut cfg = test_gateway("127.0.0.1:0".into());
        cfg.token = None;
        for mode in [GatewayAuthMode::Token, GatewayAuthMode::Password] {
            cfg.server.auth_mode = mode;
            assert!(super::authorize_connect(&super::resolve_gateway_auth(&cfg), None).is_err());
        }
    }

    async fn next_wire(ws: &mut crate::CliGatewayWsStream) -> Result<Value> {
        let frame = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await?
            .ok_or_else(|| anyhow::anyhow!("missing response"))??;
        Ok(serde_json::from_str(frame.to_text()?)?)
    }

    async fn chat_connect(url: &str, scope: &str) -> Result<crate::CliGatewayWsStream> {
        chat_connect_features(url, scope, false).await
    }

    async fn chat_connect_features(
        url: &str,
        scope: &str,
        companion: bool,
    ) -> Result<crate::CliGatewayWsStream> {
        let mut ws = connect_ws_with_retry(url).await?;
        let challenge = next_wire(&mut ws).await?;
        assert_eq!(challenge["event"], "connect.challenge");
        let mut connect = crate::gateway_wire::cli_connect("local-chat", Some("cp1-token"), None);
        connect["params"]["scopes"] = json!([scope]);
        ws.send(Message::Text(connect.to_string())).await?;
        let hello = next_wire(&mut ws).await?;
        assert_eq!(hello["ok"], true);
        assert_eq!(
            hello["payload"]["features"]["methods"]
                .as_array()
                .unwrap()
                .contains(&json!("chat.send")),
            scope == "operator.write"
        );
        let features = hello["payload"]["features"]["methods"].as_array().unwrap();
        assert!(!features.contains(&json!("sessions.title.prepare")));
        assert!(!features.contains(&json!("chat.predict")));
        assert_eq!(
            features.contains(&json!("sessions.companion.ask")),
            companion
        );
        assert_eq!(
            features.contains(&json!("sessions.companion.reset")),
            companion && scope == "operator.write"
        );
        Ok(ws)
    }

    #[tokio::test]
    async fn v4_local_chat_round_trip_cancels_companion_without_blocking_socket() -> Result<()> {
        use crate::gateway::local_chat::tests::fixture;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let bind = reserve_bind()?;
        let url = format!("ws://{bind}");
        let mut config = test_gateway(bind);
        config.server.local_chat = Some(crate::config::LocalChatConfig {
            address: listener.local_addr()?,
            model: "test-local".into(),
            enable_companion: true,
            enable_suggestions: false,
        });
        let server = GatewayServer::new(
            config,
            "security.decision".into(),
            64,
            SessionQueueMode::Followup,
            GroupActivationMode::Always,
        );
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            server
                .run_until(Arc::new(AllowEvaluator), None, async {
                    let _ = shutdown_rx.await;
                })
                .await
        });
        let mut reader = chat_connect_features(&url, "operator.read", true).await?;
        let mut writer = chat_connect_features(&url, "operator.write", true).await?;
        let send = |id: &str, method: &str, params: Value| {
            Message::Text(json!({"type":"req","id":id,"method":method,"params":params}).to_string())
        };
        writer
            .send(send(
                "m",
                "chat.send",
                json!({"sessionKey":"main","idempotencyKey":"root","message":"Normal turn"}),
            ))
            .await?;
        assert_eq!(next_wire(&mut writer).await?["ok"], true);
        let http =
            |text: &str| json!({"choices":[{"message":{"role":"assistant","content":text}}]});
        tokio::time::timeout(
            Duration::from_secs(4),
            fixture(&listener, http("Main answer")),
        )
        .await??;
        assert_eq!(next_wire(&mut writer).await?["payload"]["state"], "final");
        let ask = || {
            send(
                "s",
                "sessions.companion.ask",
                json!({"sessionKey":"main","question":"Detail?","askId":"q"}),
            )
        };
        reader.send(ask()).await?;
        tokio::time::timeout(
            Duration::from_secs(4),
            fixture(&listener, http("Reader answer")),
        )
        .await??;
        assert_eq!(
            next_wire(&mut reader).await?["payload"]["answer"],
            "Reader answer"
        );
        let reset = || {
            send(
                "reset",
                "sessions.companion.reset",
                json!({"sessionKey":"main","cancelAskId":"q"}),
            )
        };
        reader.send(reset()).await?;
        assert_eq!(next_wire(&mut reader).await?["ok"], false);
        writer.send(ask()).await?;
        // Withhold the model response. The same socket must still be live.
        let (_pending, _) =
            tokio::time::timeout(Duration::from_secs(4), listener.accept()).await??;
        let state = || {
            send(
                "state",
                "sessions.companion.state",
                json!({"sessionKey":"main"}),
            )
        };
        writer.send(state()).await?;
        assert_eq!(
            next_wire(&mut writer).await?["payload"]["exchanges"],
            json!([])
        );
        writer.send(reset()).await?;
        let ack = next_wire(&mut writer).await?;
        assert_eq!(ack["id"], "reset");
        assert_eq!(ack["payload"]["ok"], true);
        let stopped = next_wire(&mut writer).await?;
        assert_eq!(stopped["id"], "s");
        assert_eq!(stopped["ok"], false);
        reader.send(state()).await?;
        assert_eq!(
            next_wire(&mut reader).await?["payload"]["exchanges"][0]["answer"],
            "Reader answer"
        );
        drop(reader);
        drop(writer);
        shutdown_tx.send(()).ok();
        task.await??;
        Ok(())
    }

    #[tokio::test]
    async fn v4_local_chat_round_trip_is_private_and_cancellable() -> Result<()> {
        use crate::gateway::local_chat::tests::fixture;
        use clap::Parser;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let bind = reserve_bind()?;
        let url = format!("ws://{bind}");
        let mut config = test_gateway(bind);
        config.server.local_chat = Some(crate::config::LocalChatConfig {
            address: listener.local_addr()?,
            enable_suggestions: false,
            enable_companion: false,
            model: "test-local".into(),
        });
        let mock = tokio::spawn(async move {
            let first = fixture(
                &listener,
                json!({"choices":[{"message":{
                    "role":"assistant","content":"Response from the fixture"
                }}]}),
            )
            .await?;
            let second = fixture(
                &listener,
                json!({"choices":[{"message":{
                    "role":"assistant","content":"CLI got my reply"
                }}]}),
            )
            .await?;
            Ok::<_, anyhow::Error>((first, second))
        });
        let server = GatewayServer::new(
            config,
            "security.decision".into(),
            64,
            SessionQueueMode::Followup,
            GroupActivationMode::Always,
        );
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            server
                .run_until(Arc::new(AllowEvaluator), None, async {
                    let _ = shutdown_rx.await;
                })
                .await
        });
        let mut reader = chat_connect(&url, "operator.read").await?;
        let mut writer = chat_connect(&url, "operator.write").await?;
        let frame = json!({"type":"req","id":"test-id","method":"chat.send","params":{
            "sessionKey":"main","idempotencyKey":"local-1","message":"Question for local"
        }});
        reader.send(Message::Text(frame.to_string())).await?;
        assert_eq!(next_wire(&mut reader).await?["ok"], false);
        writer.send(Message::Text(frame.to_string())).await?;
        let accepted = next_wire(&mut writer).await?;
        assert_eq!(accepted["payload"]["status"], "started");
        let event = next_wire(&mut writer).await?;
        assert_eq!(event["event"], "chat");
        assert_eq!(event["payload"]["state"], "final");
        assert_eq!(
            event["payload"]["message"]["content"],
            "Response from the fixture"
        );
        let cli = crate::Cli::try_parse_from([
            "openclaw-agent-rs",
            "--gateway-url",
            &url,
            "--gateway-token",
            "cp1-token",
            "--config",
            "tests/nonexistent-v4-test.toml",
            "gateway",
            "call",
            "--live-service",
            "--method",
            "chat.send",
        ])?;
        let turn = crate::dispatch_gateway_rpc_live(&cli, "chat.send", json!({
            "sessionKey":"agent:main:session:cli", "idempotencyKey":"cli-turn", "message":"From CLI"
        })).await?;
        assert_eq!(turn["receipt"]["runId"], "cli-turn");
        assert_eq!(turn["event"]["message"]["content"], "CLI got my reply");
        let (received, other) = tokio::time::timeout(Duration::from_secs(4), mock).await???;
        assert_eq!(
            other["messages"],
            json!([{"role":"user","content":"From CLI"}])
        );
        assert_eq!(received["model"], "test-local");
        assert!(received.get("tools").is_none());
        assert_eq!(
            received["messages"],
            json!([{"role":"user","content":"Question for local"}])
        );
        // No other connection receives a private unsolicited transcript.
        assert!(
            tokio::time::timeout(Duration::from_millis(80), reader.next())
                .await
                .is_err()
        );
        writer.send(Message::Text(frame.to_string())).await?;
        assert_eq!(next_wire(&mut writer).await?["payload"]["status"], "ok");
        reader.send(Message::Text(json!({"type":"req","id":"history","method":"chat.history","params":{"sessionKey":"main"}}).to_string())).await?;
        let history = next_wire(&mut reader).await?;
        assert_eq!(history["payload"]["messages"].as_array().unwrap().len(), 2);
        println!("local-final-fixture:{}", json!([event["payload"]]));
        drop(reader);
        drop(writer);
        shutdown_tx.send(()).ok();
        task.await??;
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires a locally built, trusted OpenClaw gateway-client module and Node 22+"]
    async fn upstream_gateway_client_v4_interop() -> Result<()> {
        let input = std::env::var("OPENCLAW_TEST_GATEWAY_CLIENT")?;
        let module = std::path::Path::new(&input);
        anyhow::ensure!(
            module.is_absolute() && module.is_file(),
            "use a trusted absolute module path"
        );
        let bind = reserve_bind()?;
        let url = format!("ws://{bind}");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let mut gateway = test_gateway(bind);
        let mut random = [0; 16];
        getrandom::getrandom(&mut random).map_err(|_| anyhow::anyhow!("test entropy"))?;
        let store = std::env::temp_dir().join(format!(
            "sdk-device-{:032x}.json",
            u128::from_le_bytes(random)
        ));
        gateway.server.device_profiles_path = Some(store.clone());
        gateway.server.local_chat = Some(crate::config::LocalChatConfig {
            address: listener.local_addr()?,
            enable_suggestions: true,
            enable_companion: true,
            model: "sdk-test".into(),
        });
        let mock = tokio::spawn(async move {
            let mut inputs = Vec::new();
            for output in [
                "SDK loopback response",
                "SDK integration test",
                "What's next?",
                "A separate view",
                "Accepted task outcome",
                "Initial goal answer",
                "Resumed once",
            ] {
                inputs.push(
                    crate::gateway::local_chat::tests::fixture(
                        &listener,
                        json!({"choices":[{"message":{
                            "role":"assistant","content":output
                        }}]}),
                    )
                    .await?,
                );
            }
            anyhow::Ok(inputs)
        });
        let server = GatewayServer::new(
            gateway,
            "security.decision".to_owned(),
            64,
            SessionQueueMode::Followup,
            GroupActivationMode::Always,
        );

        let separate = reserve_bind()?;
        let archive_url = format!("ws://{separate}");
        anyhow::ensure!(archive_url != url, "test ports collided");
        let snapshot = br#"{"version":1,"sessions":[{
            "sessionId":"preview","title":"Colors","providerId":"fictional",
            "startedAt":"2026-03-20T10:00:00.000Z","stoppedAt":"2026-03-20T10:30:00.000Z",
            "utterances":[{"sequence":1,"text":"Context:"},{"sequence":2,"text":"Violet is ready."}]
        }]}"#;
        let archive =
            GatewayServer::transcript_snapshot(test_gateway(separate), snapshot.as_slice())?;
        let (archive_tx, archive_rx) = oneshot::channel::<()>();
        let archive_task = tokio::spawn(async move {
            archive
                .serve_snapshot(async {
                    let _ = archive_rx.await;
                })
                .await
        });
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            server
                .run_until(Arc::new(AllowEvaluator), None, async {
                    let _ = shutdown_rx.await;
                })
                .await
        });
        let mut command = tokio::process::Command::new("node");
        command
            .arg("scripts/parity/check-gateway-client.mjs")
            .arg(module)
            .arg(url)
            .arg(archive_url)
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        let result = tokio::time::timeout(Duration::from_secs(40), command.status()).await;
        shutdown_tx.send(()).ok();
        archive_tx.send(()).ok();
        task.await??;
        archive_task.await??;
        anyhow::ensure!(result??.success(), "upstream gateway client failed");
        let input = tokio::time::timeout(Duration::from_secs(4), mock).await???;
        std::fs::remove_file(store)?;
        assert!(input.iter().all(|x| x["model"] == "sdk-test"));
        assert_eq!(input[0]["messages"][0]["content"], "SDK loopback question");
        assert_eq!(input[1]["messages"][1]["content"], "Name the session");
        assert_eq!(input[2]["messages"][2]["content"], "SDK loopback response");
        assert_eq!(input[3]["messages"][2]["content"], "Summarize");
        assert_eq!(input.len(), 7);
        assert_eq!(input[4]["messages"][2]["content"], "Follow up once");
        assert!(input[4].get("tools").is_none());
        assert_eq!(
            input[5]["messages"][4]["content"],
            "Check a specific condition"
        );
        assert_eq!(input[6]["messages"][6]["content"],"Continue pursuing the current goal.\nObjective: Inspect one case\nOperator note: Only this case");
        assert!(input[5..]
            .iter()
            .all(|payload| payload.get("tools").is_none()));
        assert!(input[3]["messages"][1]["content"]
            .as_str()
            .unwrap()
            .contains("SDK loopback response"));
        Ok(())
    }

    #[tokio::test]
    async fn v4_negotiate_authorize_dispatch_and_call_cli() -> Result<()> {
        use crate::gateway_wire::cli_connect;
        use clap::Parser;
        let bind = reserve_bind()?;
        let url = format!("ws://{bind}");
        let server = GatewayServer::new(
            test_gateway(bind),
            "security.decision".to_owned(),
            64,
            SessionQueueMode::Followup,
            GroupActivationMode::Always,
        );
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            server
                .run_until(Arc::new(AllowEvaluator), None, async {
                    let _ = shutdown_rx.await;
                })
                .await
        });

        let mut trace = Vec::new();
        let mut connect = cli_connect("v4", Some("cp1-token"), None);
        connect["params"]["scopes"] = json!(["operator.read"]);
        let mut previous_nonce = Value::Null;
        for (field, bad) in [
            ("maxProtocol", json!(3)),
            ("role", json!("node")),
            ("auth", json!({"token":"invalid"})),
            ("client", json!({"id":"test"})),
        ] {
            let mut ws = connect_ws_with_retry(&url).await?;
            let nonce = next_wire(&mut ws).await?["payload"]["nonce"].clone();
            assert_ne!(nonce, previous_nonce);
            previous_nonce = nonce;
            let mut rejected = connect.clone();
            rejected["params"][field] = bad;
            ws.send(Message::Text(rejected.to_string())).await?;
            let error = next_wire(&mut ws).await?;
            assert_eq!(error["ok"], false);
            assert_eq!(error["type"], "res");
            assert_eq!(error["error"]["code"], "INVALID_REQUEST");
            assert!(!error.to_string().contains("cp1-token"));
            trace.push(error);
            assert!(ws
                .next()
                .await
                .is_some_and(|frame| matches!(frame, Ok(Message::Close(_)))));
        }

        let mut ws = connect_ws_with_retry(&url).await?;
        let challenge = next_wire(&mut ws).await?;
        assert_eq!(challenge["event"], "connect.challenge");
        trace.push(challenge);
        ws.send(Message::Text(connect.to_string())).await?;
        trace.push(connect);
        let hello = next_wire(&mut ws).await?;
        crate::gateway_wire::check_hello(&hello).map_err(anyhow::Error::msg)?;
        assert_eq!(hello["payload"]["auth"]["method"], "token");
        assert!(hello.get("result").is_none());
        let names = hello["payload"]["features"]["methods"].as_array().unwrap();
        assert!(names.contains(&json!("health")));
        for private in ["config.patch", "sessions.get", "chat.send"] {
            assert!(!names.contains(&json!(private)));
        }
        trace.push(hello);

        for (method, allowed) in [
            ("config.patch", false),
            ("connect", false),
            ("health", true),
        ] {
            let frame = json!({"type":"req","id":method,"method":method,"params":{}});
            ws.send(Message::Text(frame.to_string())).await?;
            trace.push(frame);
            let response = next_wire(&mut ws).await?;
            assert_eq!(response["id"], method);
            assert_eq!(response["type"], "res");
            assert_eq!(response["ok"], allowed);
            assert_eq!(response.get("payload").is_some(), allowed);
            assert_eq!(response.get("error").is_some(), !allowed);
            let mut sample = response;
            if allowed {
                sample["payload"] = json!({"ok":sample["payload"]["ok"]});
            }
            trace.push(sample);
        }
        ws.close(None).await?;
        // Emit only synthetic frames, never real settings or credentials.
        println!("wire-fixture:{}", serde_json::to_string(&trace)?);

        let cli = crate::Cli::try_parse_from([
            "openclaw-agent-rs",
            "--gateway-url",
            &url,
            "--gateway-token",
            "cp1-token",
            "--config",
            "tests/nonexistent-v4-test.toml",
            "gateway",
            "call",
            "--live-service",
            "--method",
            "health",
        ])?;
        let actual = crate::dispatch_gateway_rpc_live(&cli, "health", json!({})).await?;
        assert!(
            actual.is_object(),
            "CLI must consume payload, not legacy result"
        );
        shutdown_tx.send(()).ok();
        task.await??;
        Ok(())
    }

    #[tokio::test]
    async fn standalone_gateway_serves_control_plane_rpcs_without_upstream_runtime() -> Result<()> {
        let bind = reserve_bind()?;
        let gateway = test_gateway(bind.clone());
        let server = GatewayServer::new(
            gateway,
            "security.decision".to_owned(),
            64,
            SessionQueueMode::Followup,
            GroupActivationMode::Always,
        );
        let evaluator: Arc<dyn ActionEvaluator> = Arc::new(AllowEvaluator);
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            server
                .run_until(evaluator, None, async {
                    let _ = shutdown_rx.await;
                })
                .await
        });

        tokio::time::sleep(Duration::from_millis(50)).await;
        let url = format!("ws://{bind}");
        let mut ws = ws_connect(&url, "operator", &["operator.admin"], "cp1-token").await?;

        let req = json!({
            "type": "req",
            "id": "health-1",
            "method": "health",
            "params": {}
        });
        ws.send(Message::Text(req.to_string())).await?;
        let resp = ws
            .next()
            .await
            .ok_or_else(|| anyhow::anyhow!("missing health response"))??;
        let resp_json: Value = serde_json::from_str(resp.to_text()?)?;
        assert_eq!(
            resp_json.pointer("/ok").and_then(Value::as_bool),
            Some(true)
        );
        assert_eq!(
            resp_json.pointer("/id").and_then(Value::as_str),
            Some("health-1")
        );

        let _ = shutdown_tx.send(());
        task.await??;
        Ok(())
    }

    #[tokio::test]
    async fn standalone_gateway_control_http_serves_health_status_and_methods() -> Result<()> {
        let ws_bind = reserve_bind()?;
        let http_bind = reserve_bind()?;
        let mut gateway = test_gateway(ws_bind);
        gateway.server.http_bind = Some(http_bind.clone());
        let server = GatewayServer::new(
            gateway,
            "security.decision".to_owned(),
            64,
            SessionQueueMode::Followup,
            GroupActivationMode::Always,
        );
        let evaluator: Arc<dyn ActionEvaluator> = Arc::new(AllowEvaluator);
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            server
                .run_until(evaluator, None, async {
                    let _ = shutdown_rx.await;
                })
                .await
        });

        tokio::time::sleep(Duration::from_millis(60)).await;
        let health = http_get_json(&http_bind, "/health").await?;
        assert_eq!(health.pointer("/ok").and_then(Value::as_bool), Some(true));
        assert!(health.pointer("/result").is_some());

        for endpoint in ["/health", "/rpc", "/webhooks/telegram"] {
            let mut stream = TcpStream::connect(&http_bind).await?;
            let method = if endpoint == "/health" { "GET" } else { "POST" };
            let request = format!(
                "{method} {endpoint} HTTP/1.1\r\nHost: {http_bind}\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(request.as_bytes()).await?;
            let mut bytes = Vec::new();
            stream.read_to_end(&mut bytes).await?;
            assert!(bytes.starts_with(b"HTTP/1.1 401 Unauthorized"));
            assert!(!String::from_utf8_lossy(&bytes).contains("cp1-token"));
        }

        let status = http_get_json(&http_bind, "/status").await?;
        assert_eq!(status.pointer("/ok").and_then(Value::as_bool), Some(true));
        assert!(status.pointer("/result/runtime/version").is_some());

        let methods = http_get_json(&http_bind, "/rpc/methods").await?;
        let names = methods["methods"].as_array().unwrap();
        assert_eq!(methods["count"], names.len());
        for method in [
            "sessions.goal.update",
            "sessions.goal.clear",
            "system.info",
            "themes.set",
            "question.get",
            "taskSuggestions.accept",
            "progressCard.get",
            "progressCard.put",
        ] {
            assert!(!names.contains(&json!(method)));
        }
        assert_eq!(methods.pointer("/ok").and_then(Value::as_bool), Some(true));
        assert!(methods
            .pointer("/count")
            .and_then(Value::as_u64)
            .is_some_and(|count| count > 0));

        let rpc = http_post_json(
            &http_bind,
            "/rpc",
            &json!({
                "id": "http-rpc-1",
                "method": "sessions.list",
                "params": {
                    "limit": 3
                }
            }),
        )
        .await?;
        assert_eq!(rpc.pointer("/ok").and_then(Value::as_bool), Some(true));
        assert!(rpc
            .pointer("/result/sessions")
            .and_then(Value::as_array)
            .is_some());

        let _ = shutdown_tx.send(());
        task.await??;
        Ok(())
    }

    #[tokio::test]
    async fn standalone_gateway_control_http_webhook_ingest_dispatches_decisions() -> Result<()> {
        let ws_bind = reserve_bind()?;
        let http_bind = reserve_bind()?;
        let mut gateway = test_gateway(ws_bind.clone());
        gateway.server.http_bind = Some(http_bind.clone());
        let server = GatewayServer::new(
            gateway,
            "security.decision".to_owned(),
            64,
            SessionQueueMode::Followup,
            GroupActivationMode::Always,
        );
        let evaluator: Arc<dyn ActionEvaluator> = Arc::new(AllowEvaluator);
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            server
                .run_until(evaluator, None, async {
                    let _ = shutdown_rx.await;
                })
                .await
        });

        tokio::time::sleep(Duration::from_millis(80)).await;
        let url = format!("ws://{ws_bind}");
        let (mut ws, _hello) =
            ws_connect_with_hello(&url, "operator", &["operator.admin"], "cp1-token").await?;

        let webhook = http_post_json(
            &http_bind,
            "/webhook/tg/account-main",
            &json!({
                "id": "req-http-webhook-1",
                "sessionKey": "agent:main:telegram:dm:+15551234567",
                "message": "hello from webhook"
            }),
        )
        .await?;
        assert_eq!(webhook.pointer("/ok").and_then(Value::as_bool), Some(true));
        assert_eq!(
            webhook.pointer("/channel").and_then(Value::as_str),
            Some("telegram")
        );
        assert_eq!(
            webhook.pointer("/event").and_then(Value::as_str),
            Some("telegram.message")
        );
        assert_eq!(
            webhook
                .pointer("/ingress/extracted")
                .and_then(Value::as_bool),
            Some(true)
        );

        let decision_frame = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let frame = ws
                    .next()
                    .await
                    .ok_or_else(|| anyhow::anyhow!("missing websocket frame"))??;
                if let Message::Text(text) = frame {
                    let parsed: Value = serde_json::from_str(text.as_str())?;
                    if parsed.get("type").and_then(Value::as_str) == Some("event")
                        && parsed.get("event").and_then(Value::as_str) == Some("security.decision")
                        && parsed.pointer("/payload/requestId").and_then(Value::as_str)
                            == Some("req-http-webhook-1")
                    {
                        return Ok::<Value, anyhow::Error>(parsed);
                    }
                }
            }
        })
        .await??;
        assert_eq!(
            decision_frame
                .pointer("/payload/deliveryContext/channel")
                .and_then(Value::as_str),
            Some("telegram")
        );
        assert_eq!(
            decision_frame
                .pointer("/payload/deliveryContext/accountId")
                .and_then(Value::as_str),
            Some("account-main")
        );

        let status = http_post_json(
            &http_bind,
            "/rpc",
            &json!({
                "id": "http-status-after-webhook",
                "method": "channels.status",
                "params": {
                    "probe": false
                }
            }),
        )
        .await?;
        assert!(status
            .pointer("/result/channelAccounts/telegram/0/lastInboundAt")
            .and_then(Value::as_u64)
            .is_some());

        let _ = shutdown_tx.send(());
        task.await??;
        Ok(())
    }

    #[test]
    fn channel_webhook_route_aliases_are_supported() {
        let route =
            parse_channel_webhook_route("/webhooks/tg/account-main").expect("webhooks alias route");
        assert_eq!(route.channel, "telegram");
        assert_eq!(route.account_id.as_deref(), Some("account-main"));

        let route = parse_channel_webhook_route("/channels/discord/account/bot-1/webhook")
            .expect("singular account route");
        assert_eq!(route.channel, "discord");
        assert_eq!(route.account_id.as_deref(), Some("bot-1"));

        let route = parse_channel_webhook_route("/channel/slack/webhook")
            .expect("channel singular alias route");
        assert_eq!(route.channel, "slack");
        assert_eq!(route.account_id, None);
    }

    #[tokio::test]
    async fn standalone_gateway_control_http_webhook_batch_ingest_dispatches_all_decisions(
    ) -> Result<()> {
        let ws_bind = reserve_bind()?;
        let http_bind = reserve_bind()?;
        let mut gateway = test_gateway(ws_bind.clone());
        gateway.server.http_bind = Some(http_bind.clone());
        let server = GatewayServer::new(
            gateway,
            "security.decision".to_owned(),
            64,
            SessionQueueMode::Followup,
            GroupActivationMode::Always,
        );
        let evaluator: Arc<dyn ActionEvaluator> = Arc::new(AllowEvaluator);
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            server
                .run_until(evaluator, None, async {
                    let _ = shutdown_rx.await;
                })
                .await
        });

        tokio::time::sleep(Duration::from_millis(80)).await;
        let url = format!("ws://{ws_bind}");
        let (mut ws, _hello) =
            ws_connect_with_hello(&url, "operator", &["operator.admin"], "cp1-token").await?;

        let webhook = http_post_json(
            &http_bind,
            "/channels/discord/account/bot-main/webhook",
            &json!({
                "events": [
                    {
                        "event": "message",
                        "payload": {
                            "id": "req-http-webhook-batch-1",
                            "sessionKey": "agent:main:discord:dm:user-1",
                            "message": "hello one"
                        }
                    },
                    {
                        "type": "message",
                        "data": {
                            "id": "req-http-webhook-batch-2",
                            "sessionKey": "agent:main:discord:dm:user-2",
                            "message": "hello two"
                        }
                    }
                ]
            }),
        )
        .await?;
        assert_eq!(webhook.pointer("/ok").and_then(Value::as_bool), Some(true));
        assert_eq!(
            webhook.pointer("/channel").and_then(Value::as_str),
            Some("discord")
        );
        assert_eq!(
            webhook.pointer("/accountId").and_then(Value::as_str),
            Some("bot-main")
        );
        assert_eq!(
            webhook.pointer("/eventCount").and_then(Value::as_u64),
            Some(2)
        );
        assert_eq!(
            webhook.pointer("/extractedCount").and_then(Value::as_u64),
            Some(2)
        );
        assert_eq!(
            webhook.pointer("/events/0").and_then(Value::as_str),
            Some("discord.message")
        );
        assert_eq!(
            webhook.pointer("/events/1").and_then(Value::as_str),
            Some("discord.message")
        );

        let expected = ["req-http-webhook-batch-1", "req-http-webhook-batch-2"];
        let seen = tokio::time::timeout(Duration::from_secs(3), async {
            let mut seen = HashSet::new();
            while seen.len() < expected.len() {
                let frame = ws
                    .next()
                    .await
                    .ok_or_else(|| anyhow::anyhow!("missing websocket frame"))??;
                if let Message::Text(text) = frame {
                    let parsed: Value = serde_json::from_str(text.as_str())?;
                    if parsed.get("type").and_then(Value::as_str) == Some("event")
                        && parsed.get("event").and_then(Value::as_str) == Some("security.decision")
                    {
                        if let Some(request_id) =
                            parsed.pointer("/payload/requestId").and_then(Value::as_str)
                        {
                            if expected
                                .iter()
                                .any(|candidate| candidate.eq_ignore_ascii_case(request_id))
                            {
                                seen.insert(request_id.to_owned());
                            }
                        }
                    }
                }
            }
            Ok::<HashSet<String>, anyhow::Error>(seen)
        })
        .await??;
        assert_eq!(seen.len(), expected.len());

        let _ = shutdown_tx.send(());
        task.await??;
        Ok(())
    }

    #[tokio::test]
    async fn standalone_gateway_hello_features_advertise_events_and_emit_tick() -> Result<()> {
        let bind = reserve_bind()?;
        let mut gateway = test_gateway(bind.clone());
        gateway.server.tick_interval_ms = 250;
        let server = GatewayServer::new(
            gateway,
            "security.decision".to_owned(),
            64,
            SessionQueueMode::Followup,
            GroupActivationMode::Always,
        );
        let evaluator: Arc<dyn ActionEvaluator> = Arc::new(AllowEvaluator);
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            server
                .run_until(evaluator, None, async {
                    let _ = shutdown_rx.await;
                })
                .await
        });

        tokio::time::sleep(Duration::from_millis(50)).await;
        let url = format!("ws://{bind}");
        let (mut ws, hello) =
            ws_connect_with_hello(&url, "operator", &["operator.admin"], "cp1-token").await?;

        let events = hello
            .pointer("/features/events")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|value| value.as_str().map(ToOwned::to_owned))
            .collect::<Vec<_>>();
        for expected in [
            "connect.challenge",
            "heartbeat",
            "presence",
            "tick",
            "shutdown",
            "exec.approval.requested",
            "exec.approval.resolved",
            "node.pair.requested",
            "node.pair.resolved",
            "device.pair.requested",
            "device.pair.resolved",
            "security.decision",
        ] {
            assert!(
                events.iter().any(|event| event == expected),
                "missing hello event {}",
                expected
            );
        }
        assert_eq!(
            hello
                .pointer("/policy/tickIntervalMs")
                .and_then(Value::as_u64),
            Some(250)
        );

        let tick_frame = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let frame = ws
                    .next()
                    .await
                    .ok_or_else(|| anyhow::anyhow!("missing frame"))??;
                if let Message::Text(text) = frame {
                    let parsed: Value = serde_json::from_str(text.as_str())?;
                    if parsed.get("type").and_then(Value::as_str) == Some("event")
                        && parsed.get("event").and_then(Value::as_str) == Some("tick")
                    {
                        return Ok::<Value, anyhow::Error>(parsed);
                    }
                }
            }
        })
        .await??;
        assert!(tick_frame
            .pointer("/payload/at")
            .and_then(Value::as_u64)
            .is_some());

        let _ = shutdown_tx.send(());
        task.await??;
        Ok(())
    }

    #[tokio::test]
    async fn standalone_gateway_authz_matrix_enforces_roles_and_scopes() -> Result<()> {
        let bind = reserve_bind()?;
        let gateway = test_gateway(bind.clone());
        let server = GatewayServer::new(
            gateway,
            "security.decision".to_owned(),
            64,
            SessionQueueMode::Followup,
            GroupActivationMode::Always,
        );
        let evaluator: Arc<dyn ActionEvaluator> = Arc::new(AllowEvaluator);
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            server
                .run_until(evaluator, None, async {
                    let _ = shutdown_rx.await;
                })
                .await
        });

        tokio::time::sleep(Duration::from_millis(50)).await;
        let url = format!("ws://{bind}");
        let mut operator_ws = ws_connect(&url, "operator", &["operator.read"], "cp1-token").await?;

        let health_req = json!({"type":"req","id":"read-ok","method":"health","params":{}});
        operator_ws
            .send(Message::Text(health_req.to_string()))
            .await?;
        let health_resp = operator_ws
            .next()
            .await
            .ok_or_else(|| anyhow::anyhow!("missing health"))??;
        let health_json: Value = serde_json::from_str(health_resp.to_text()?)?;
        assert_eq!(
            health_json.pointer("/ok").and_then(Value::as_bool),
            Some(true)
        );

        let write_req =
            json!({"type":"req","id":"write-deny","method":"chat.send","params":{"text":"hello"}});
        operator_ws
            .send(Message::Text(write_req.to_string()))
            .await?;
        let write_resp = operator_ws
            .next()
            .await
            .ok_or_else(|| anyhow::anyhow!("missing write deny"))??;
        let write_json: Value = serde_json::from_str(write_resp.to_text()?)?;
        assert_eq!(
            write_json.pointer("/ok").and_then(Value::as_bool),
            Some(false)
        );
        assert_eq!(
            write_json
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            "missing scope: operator.write"
        );

        let pairing_req =
            json!({"type":"req","id":"pair-deny","method":"device.pair.list","params":{}});
        operator_ws
            .send(Message::Text(pairing_req.to_string()))
            .await?;
        let pairing_resp = operator_ws
            .next()
            .await
            .ok_or_else(|| anyhow::anyhow!("missing pairing deny"))??;
        let pairing_json: Value = serde_json::from_str(pairing_resp.to_text()?)?;
        assert_eq!(
            pairing_json.pointer("/ok").and_then(Value::as_bool),
            Some(false)
        );
        assert_eq!(
            pairing_json
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            "missing scope: operator.pairing"
        );

        let mut node_ws = ws_connect(&url, "node", &[], "cp1-token").await?;
        let node_health = json!({"type":"req","id":"node-health","method":"health","params":{}});
        node_ws.send(Message::Text(node_health.to_string())).await?;
        let node_health_resp = node_ws
            .next()
            .await
            .ok_or_else(|| anyhow::anyhow!("missing node health response"))??;
        let node_health_json: Value = serde_json::from_str(node_health_resp.to_text()?)?;
        assert_eq!(
            node_health_json.pointer("/ok").and_then(Value::as_bool),
            Some(false)
        );
        assert_eq!(
            node_health_json
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            "unauthorized role: node"
        );

        let node_allowed =
            json!({"type":"req","id":"node-bins","method":"skills.bins","params":{}});
        node_ws
            .send(Message::Text(node_allowed.to_string()))
            .await?;
        let node_allowed_resp = node_ws
            .next()
            .await
            .ok_or_else(|| anyhow::anyhow!("missing node allowed response"))??;
        let node_allowed_json: Value = serde_json::from_str(node_allowed_resp.to_text()?)?;
        assert_eq!(
            node_allowed_json.pointer("/id").and_then(Value::as_str),
            Some("node-bins")
        );

        let _ = shutdown_tx.send(());
        task.await??;
        Ok(())
    }

    #[tokio::test]
    async fn standalone_gateway_runs_due_cron_jobs_automatically() -> Result<()> {
        let bind = reserve_bind()?;
        let gateway = test_gateway(bind.clone());
        let server = GatewayServer::new(
            gateway,
            "security.decision".to_owned(),
            64,
            SessionQueueMode::Followup,
            GroupActivationMode::Always,
        );
        let evaluator: Arc<dyn ActionEvaluator> = Arc::new(AllowEvaluator);
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            server
                .run_until(evaluator, None, async {
                    let _ = shutdown_rx.await;
                })
                .await
        });

        tokio::time::sleep(Duration::from_millis(50)).await;
        let url = format!("ws://{bind}");
        let mut ws = ws_connect(&url, "operator", &["operator.admin"], "cp1-token").await?;

        let add_req = json!({
            "type": "req",
            "id": "cron-add-auto-1",
            "method": "cron.add",
            "params": {
                "name": "Auto due cron",
                "schedule": {
                    "kind": "every",
                    "everyMs": 60_000
                },
                "sessionTarget": "main",
                "wakeMode": "next-heartbeat",
                "payload": {
                    "kind": "systemEvent",
                    "text": "cron auto due"
                }
            }
        });
        ws.send(Message::Text(add_req.to_string())).await?;
        let add_resp = ws
            .next()
            .await
            .ok_or_else(|| anyhow::anyhow!("missing cron.add response"))??;
        let add_json: Value = serde_json::from_str(add_resp.to_text()?)?;
        let job_id = add_json
            .pointer("/result/id")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .ok_or_else(|| anyhow::anyhow!("missing cron job id"))?;

        let mut observed = false;
        for _ in 0..20 {
            let runs_req = json!({
                "type": "req",
                "id": "cron-runs-auto-1",
                "method": "cron.runs",
                "params": {
                    "id": job_id.clone(),
                    "limit": 5
                }
            });
            ws.send(Message::Text(runs_req.to_string())).await?;
            let runs_resp = ws
                .next()
                .await
                .ok_or_else(|| anyhow::anyhow!("missing cron.runs response"))??;
            let runs_json: Value = serde_json::from_str(runs_resp.to_text()?)?;
            let entries = runs_json
                .pointer("/result/entries")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if !entries.is_empty() {
                observed = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(
            observed,
            "expected due cron job to run automatically in standalone mode"
        );

        let _ = shutdown_tx.send(());
        task.await??;
        Ok(())
    }

    #[tokio::test]
    async fn broadcaster_backpressure_drop_if_slow_semantics() -> Result<()> {
        let broadcaster = GatewayBroadcaster::new();
        let (fast_tx, mut fast_rx) = mpsc::channel::<Message>(1);
        let (slow_tx, mut slow_rx) = mpsc::channel::<Message>(1);

        broadcaster
            .register(
                "fast".to_owned(),
                "operator".to_owned(),
                vec!["operator.admin".to_owned()],
                fast_tx,
            )
            .await;
        broadcaster
            .register(
                "slow".to_owned(),
                "operator".to_owned(),
                vec!["operator.admin".to_owned()],
                slow_tx,
            )
            .await;

        broadcaster
            .broadcast_event("heartbeat", json!({"seq": 1}), false)
            .await;
        let first_fast = fast_rx
            .recv()
            .await
            .ok_or_else(|| anyhow::anyhow!("missing first fast frame"))?;
        let first_fast_json: Value = serde_json::from_str(first_fast.to_text()?)?;
        assert_eq!(
            first_fast_json
                .pointer("/payload/seq")
                .and_then(Value::as_i64),
            Some(1)
        );

        broadcaster
            .broadcast_event("heartbeat", json!({"seq": 2}), true)
            .await;
        let second_fast = fast_rx
            .recv()
            .await
            .ok_or_else(|| anyhow::anyhow!("missing second fast frame"))?;
        let second_fast_json: Value = serde_json::from_str(second_fast.to_text()?)?;
        assert_eq!(
            second_fast_json
                .pointer("/payload/seq")
                .and_then(Value::as_i64),
            Some(2)
        );

        broadcaster
            .broadcast_event("heartbeat", json!({"seq": 3}), false)
            .await;
        let third_fast = fast_rx
            .recv()
            .await
            .ok_or_else(|| anyhow::anyhow!("missing third fast frame"))?;
        let third_fast_json: Value = serde_json::from_str(third_fast.to_text()?)?;
        assert_eq!(
            third_fast_json
                .pointer("/payload/seq")
                .and_then(Value::as_i64),
            Some(3)
        );

        let slow_first = slow_rx
            .recv()
            .await
            .ok_or_else(|| anyhow::anyhow!("missing slow frame"))?;
        let slow_first_json: Value = serde_json::from_str(slow_first.to_text()?)?;
        assert_eq!(
            slow_first_json
                .pointer("/payload/seq")
                .and_then(Value::as_i64),
            Some(1)
        );
        let slow_next = tokio::time::timeout(Duration::from_millis(80), slow_rx.recv()).await;
        match slow_next {
            Err(_) => {}
            Ok(None) => {}
            Ok(Some(message)) => {
                let frame: Value = serde_json::from_str(message.to_text()?)?;
                panic!("slow consumer unexpectedly received frame: {}", frame);
            }
        }
        assert_eq!(broadcaster.client_count().await, 1);
        Ok(())
    }
}
