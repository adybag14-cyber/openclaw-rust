//! Volatile, same-device presence. Only a verified, loopback operator may
//! opt in via the profile store. Disconnect removes this connection's record.
use super::*;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use ring::signature::{Ed25519KeyPair, KeyPair};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex as StdMutex, OnceLock};
use tokio::sync::{broadcast, watch};

struct Seen {
    connected: u64,
    activity: Option<u64>,
    watched: Vec<String>,
    updates: watch::Sender<u64>,
    notices: broadcast::Sender<Arc<Value>>,
}
type Devices = BTreeMap<String, BTreeMap<String, Seen>>;
#[derive(Clone, Default)]
pub(super) struct Registry(Arc<StdMutex<Devices>>);

pub(crate) struct Peer {
    registry: Registry,
    owner: String,
    connection: String,
}

impl Registry {
    pub(super) fn join(&self, owner: String, id: &str) -> Option<Peer> {
        let mut record = self.0.lock().ok()?;
        let devices = record.entry(owner.clone()).or_default();
        if devices.contains_key(id) || devices.len() >= 64 {
            return None;
        }
        devices.insert(
            id.into(),
            Seen {
                connected: now_ms(),
                activity: None,
                watched: vec![],
                updates: watch::channel(0).0,
                notices: broadcast::channel(32).0,
            },
        );
        Some(Peer {
            registry: self.clone(),
            owner,
            connection: id.into(),
        })
    }
}
// Same signed device only. No preference values go over this channel;
// a receiver that cannot keep up reconnects to fetch a current snapshot.
impl Registry {
    pub(super) fn preferences_changed(&self, owner: &str, keys: Vec<&str>) {
        if !keys.is_empty() {
            self.notify(
                owner,
                "users.prefs.changed",
                json!({"profileId":owner,"keys":keys}),
            );
        }
    }
    fn notify(&self, owner: &str, name: &str, payload: Value) {
        let Ok(record) = self.0.lock() else {
            return;
        };
        let Some(peers) = record.get(owner) else {
            return;
        };
        let frame = Arc::new(json!({"type":"event","event":name,"payload":payload}));
        for seen in peers.values() {
            let _ = seen.notices.send(frame.clone());
        }
    }
}
impl Peer {
    pub(super) fn profile(&self) -> &str {
        &self.owner
    }
    pub(super) fn board_notice(&self, payload: Value) {
        self.registry.notify(&self.owner, "board.changed", payload);
    }
    pub(super) fn card_notice(&self, payload: Value) {
        self.registry
            .notify(&self.owner, "progressCard.changed", payload);
    }
    pub(super) fn task_notice(&self, payload: Value) {
        self.registry
            .notify(&self.owner, "task.suggestion", payload);
    }
    pub(crate) fn watch_notices(&self) -> Option<broadcast::Receiver<Arc<Value>>> {
        let record = self.registry.0.lock().ok()?;
        Some(
            record
                .get(&self.owner)?
                .get(&self.connection)?
                .notices
                .subscribe(),
        )
    }
}
pub(crate) async fn next_notice(
    rx: &mut Option<broadcast::Receiver<Arc<Value>>>,
) -> Option<Arc<Value>> {
    match rx {
        Some(queue) => queue.recv().await.ok(),
        None => std::future::pending().await,
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        let Ok(mut record) = self.registry.0.lock() else {
            return;
        };
        if let Some(devices) = record.get_mut(&self.owner) {
            if devices
                .remove(&self.connection)
                .is_some_and(|entry| !entry.watched.is_empty())
            {
                changed(devices);
            }
            if devices.is_empty() {
                record.remove(&self.owner);
            }
        }
    }
}

fn invalid() -> RpcDispatchOutcome {
    RpcDispatchOutcome::bad_request("invalid local presence request")
}
fn unavailable() -> RpcDispatchOutcome {
    RpcDispatchOutcome::internal_error("local presence unavailable")
}
type Checked<T> = Result<T, RpcDispatchOutcome>;

fn only(p: &Value, keys: &[&str]) -> bool {
    p.as_object()
        .is_some_and(|map| map.keys().all(|k| keys.contains(&k.as_str())))
}
fn text(v: &Value, limit: usize) -> Option<&str> {
    v.as_str()
        .filter(|s| !s.is_empty() && s.chars().count() <= limit)
}

enum Selector<'a> {
    List,
    Person(&'a str),
    Device(&'a str),
}
struct Query<'a> {
    selector: Selector<'a>,
    devices: bool,
    network: bool,
    location: bool,
}
impl<'a> Query<'a> {
    fn new(p: &'a Value) -> Checked<Self> {
        if !only(p, &["action", "person", "deviceId", "include", "limit"])
            || p.get("limit")
                .is_some_and(|v| !matches!(v.as_u64(), Some(1..=100)))
        {
            return Err(invalid());
        }
        let mut details = HashSet::new();
        if let Some(include) = p.get("include") {
            let values = include
                .as_array()
                .filter(|a| a.len() <= 3)
                .ok_or_else(invalid)?;
            for item in values {
                let flag = item
                    .as_str()
                    .filter(|v| matches!(*v, "devices" | "network" | "location"))
                    .ok_or_else(invalid)?;
                if !details.insert(flag) {
                    return Err(invalid());
                }
            }
        }
        let selector = match (p.get("action"), p.get("person"), p.get("deviceId")) {
            (None, None, None) => Selector::List,
            (Some(action), None, None) if action == "list" => Selector::List,
            (Some(action), Some(person), None) if action == "person" => Selector::Person(
                text(person, 320)
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .ok_or_else(invalid)?,
            ),
            (Some(action), None, Some(device)) if action == "device" => Selector::Device(
                text(device, 320)
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(invalid)?,
            ),
            _ => return Err(invalid()),
        };
        Ok(Self {
            selector,
            devices: !details.is_empty(),
            network: details.contains("network"),
            location: details.contains("location"),
        })
    }
}

fn changed(peers: &BTreeMap<String, Seen>) {
    for entry in peers.values() {
        entry.updates.send_modify(|n| *n = n.saturating_add(1));
    }
}

pub(crate) async fn next_watch(receiver: &mut Option<watch::Receiver<u64>>) -> Option<u64> {
    let Some(receiver) = receiver else {
        return std::future::pending().await;
    };
    receiver.changed().await.ok()?;
    Some(*receiver.borrow_and_update())
}

impl Peer {
    pub(crate) fn watch(&self) -> Option<watch::Receiver<u64>> {
        Some(
            self.registry
                .0
                .lock()
                .ok()?
                .get(&self.owner)?
                .get(&self.connection)?
                .updates
                .subscribe(),
        )
    }
    fn viewers(&self, p: &Value) -> Checked<Value> {
        if !only(p, &["agentId", "sessionKeys"])
            || p.get("agentId").is_some_and(|v| v != DEFAULT_AGENT_ID)
        {
            return Err(invalid());
        }
        let keys = p["sessionKeys"]
            .as_array()
            .filter(|k| k.len() <= 32)
            .ok_or_else(invalid)?;
        let mut next = Vec::with_capacity(keys.len());
        for raw in keys {
            let key =
                local_chat::check_agent(raw.as_str().ok_or_else(invalid)?, Some(DEFAULT_AGENT_ID))
                    .map_err(|_| invalid())?;
            if key.len() > 512 {
                return Err(invalid());
            }
            next.push(key);
        }
        next.sort();
        next.dedup();
        let mut all = self.registry.0.lock().map_err(|_| unavailable())?;
        let peers = all.get_mut(&self.owner).ok_or_else(unavailable)?;
        let entry = peers.get_mut(&self.connection).ok_or_else(unavailable)?;
        if entry.watched != next {
            entry.watched.clone_from(&next);
            if !next.is_empty() {
                entry.activity = Some(now_ms().max(entry.connected));
            }
            changed(peers);
        }
        Ok(json!({"sessionKeys":next}))
    }
    fn viewer_rows(&self) -> Option<Vec<Value>> {
        let all = self.registry.0.lock().ok()?;
        let own = all.get(&self.owner)?;
        own.get(&self.connection)?;
        let mut result = vec![];
        for (id, entry) in own {
            if entry.watched.is_empty() {
                continue;
            }
            let key = format!(
                "local:{:x}",
                Sha256::digest(format!("watch:v1:{}:{id}", self.owner).as_bytes())
            );
            result.push(json!({"connectionId":key,"onlineSince":entry.connected,
                "ts":entry.activity.unwrap_or(entry.connected),"watchedSessions":entry.watched}));
        }
        Some(result)
    }
    pub(crate) fn viewer_event(&self, seq: u64) -> Option<Value> {
        let rows = self.viewer_rows()?;
        Some(
            json!({"type":"event","event":"presence","payload":{"presence":rows},
            "stateVersion":{"presence":seq,"health":0}}),
        )
    }
    fn active(&self, p: &Value) -> Checked<Value> {
        if !only(p, &[]) {
            return Err(invalid());
        }
        let mut records = self.registry.0.lock().map_err(|_| unavailable())?;
        let entry = records
            .get_mut(&self.owner)
            .and_then(|d| d.get_mut(&self.connection))
            .ok_or_else(unavailable)?;
        entry.activity = Some(now_ms().max(entry.connected));
        Ok(json!({"ok":true}))
    }
    fn report(&self, p: &Value, label: Option<&str>) -> Checked<Value> {
        let query = Query::new(p)?;
        let now = now_ms();
        let owner = &self.owner;
        let name = label.unwrap_or("Local device");
        let device_id = format!(
            "local:{:x}",
            Sha256::digest(format!("presence:v1:{owner}").as_bytes())
        );
        let mut result =
            json!({"observedAt":now,"status":"ok","people":[],"totalPeople":0,"truncated":false});
        let records = self.registry.0.lock().map_err(|_| unavailable())?;
        let own = records
            .get(owner)
            .filter(|map| map.contains_key(&self.connection))
            .ok_or_else(unavailable)?;
        let since = own
            .values()
            .map(|e| e.connected)
            .min()
            .ok_or_else(unavailable)?;
        let activity = own
            .values()
            .filter_map(|r| r.activity)
            .max()
            .map(|at| json!({"at":at,"source":"openclaw-interaction","deviceId":device_id}));
        let connections = own
            .keys()
            .map(|id| {
                let mut connection = json!({"id":id});
                if query.network {
                    connection["network"] = json!({"ip":null});
                }
                if query.location {
                    connection["location"] = json!({"source":"ip","status":"unavailable"});
                }
                connection
            })
            .collect::<Vec<_>>();
        drop(records);
        let device = json!({"id":device_id,"name":name,"kind":"client","personIds":[owner],
            "online":true,"activity":activity,"connections":connections});
        match query.selector {
            Selector::Device(key) => {
                result["devices"] = if key == device_id {
                    json!([device])
                } else {
                    result["status"] = json!("not-found");
                    json!([])
                };
            }
            Selector::Person(key)
                if !key.eq_ignore_ascii_case("me")
                    && key != owner
                    && key.to_lowercase() != name.to_lowercase() =>
            {
                result["status"] = json!("not-found");
            }
            _ => {
                let mut person = json!({"id":owner,"profileId":owner,"name":name,
                    "online":true,"onlineSince":since,"activity":activity,"deviceCount":1});
                if query.devices {
                    person["devices"] = json!([device]);
                }
                result["people"] = json!([person]);
                result["totalPeople"] = json!(1);
            }
        }
        Ok(result)
    }
}

fn ident() -> Checked<Value> {
    // One process-lifetime key. This does not read, create, or replace an
    // upstream device credential and is not a basis for durable pairing.
    static KEY: OnceLock<Option<Ed25519KeyPair>> = OnceLock::new();
    let key = KEY
        .get_or_init(|| {
            let pk = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).ok()?;
            Ed25519KeyPair::from_pkcs8(pk.as_ref()).ok()
        })
        .as_ref()
        .ok_or_else(unavailable)?;
    let public = key.public_key().as_ref();
    Ok(json!({"deviceId":format!("{:x}",Sha256::digest(public)),"publicKey":B64.encode(public)}))
}

fn disabled_titles(p: &Value) -> RpcDispatchOutcome {
    // Both pinned upstream chat handlers require valid input but explicitly
    // disable this endpoint. Never log or submit the tool arguments.
    let valid = only(p, &["sessionKey", "agentId", "items"])
        && text(&p["sessionKey"], usize::MAX).is_some()
        && p.get("agentId")
            .is_none_or(|v| text(v, usize::MAX).is_some())
        && p["items"].as_array().is_some_and(|items| {
            (1..=24).contains(&items.len())
                && items.iter().all(|i| {
                    only(i, &["id", "name", "input"])
                        && text(&i["id"], 64).is_some()
                        && text(&i["name"], 200).is_some()
                        && text(&i["input"], 4000).is_some()
                })
        });
    if valid {
        RpcDispatchOutcome::Handled(json!({"titles":{},"disabled":true}))
    } else {
        RpcDispatchOutcome::bad_request("invalid chat.toolTitles params")
    }
}

impl RpcDispatcher {
    pub(crate) async fn viewer_presence(&self, peer: Option<&Peer>) -> RpcDispatchOutcome {
        let mut rows = self.system.presence().await;
        // Imported presence is not authority for any device's declarations.
        for row in &mut rows {
            if let Some(map) = row.as_object_mut() {
                map.remove("watchedSessions");
            }
        }
        if let Some(peer) = peer {
            let Some(mine) = peer.viewer_rows() else {
                return unavailable();
            };
            rows.extend(mine);
        }
        RpcDispatchOutcome::Handled(json!(rows))
    }

    pub(crate) async fn handle_client_info(
        &self,
        req: &RpcRequestFrame,
        connection: Option<(&Peer, &local_profiles::Store)>,
    ) -> RpcDispatchOutcome {
        let method = normalize(&req.method);
        let result = match method.as_str() {
            "chat.tooltitles" => return disabled_titles(&req.params),
            "gateway.identity.get" if only(&req.params, &[]) => ident(),
            "presence.query" | "presence.activity" | "sessions.viewers.set" => {
                let Some((peer, store)) = connection else {
                    return RpcDispatchOutcome::bad_request(
                        "requires signed local profile connection",
                    );
                };
                if method == "sessions.viewers.set" {
                    peer.viewers(&req.params)
                } else if method == "presence.activity" {
                    peer.active(&req.params)
                } else {
                    peer.report(
                        &req.params,
                        store.display_name(&peer.owner).await.as_deref(),
                    )
                }
            }
            _ => Err(invalid()),
        };
        match result {
            Ok(value) => RpcDispatchOutcome::Handled(value),
            Err(e) => e,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn viewer_sets_replace_only_the_calling_connection_and_clear_on_drop() {
        let registry = Registry::default();
        let first = registry.join("one".into(), "private1").unwrap();
        let second = registry.join("one".into(), "private2").unwrap();
        let other = registry.join("other".into(), "private3").unwrap();
        let mut events = second.watch();
        let isolated = other.watch().unwrap();
        let p = json!({"sessionKeys":["session:beta"," main ","agent:main:session:beta"]});
        let result = first.viewers(&p).unwrap();
        assert_eq!(
            result,
            json!({"sessionKeys":["agent:main:main","agent:main:session:beta"]})
        );
        let seq = next_watch(&mut events).await.unwrap();
        assert_eq!(seq, 1);
        let event = second.viewer_event(seq).unwrap();
        let row = &event["payload"]["presence"][0];
        assert_eq!(row["watchedSessions"], result["sessionKeys"]);
        assert!(!row.to_string().contains("private1"));
        assert_eq!(other.viewer_rows().unwrap(), Vec::<Value>::new());
        assert!(!isolated.has_changed().unwrap());
        assert_eq!(first.viewers(&p).unwrap(), result);
        for bad in [
            json!({"sessionKeys":[" "]}),
            json!({"sessionKeys":["cron:internal"]}),
            json!({"sessionKeys":["agent:other:main"]}),
            json!({"sessionKeys":vec!["main";33]}),
            json!({"sessionKeys":["main"],"agentId":"other"}),
            json!({"sessionKeys":[],"owner":"one"}),
        ] {
            assert!(first.viewers(&bad).is_err());
        }
        assert!(!events.as_ref().unwrap().has_changed().unwrap());
        let replacement = first
            .viewers(&json!({"sessionKeys":["session:alpha"]}))
            .unwrap();
        assert_eq!(next_watch(&mut events).await, Some(2));
        second.viewers(&json!({"sessionKeys":["main"]})).unwrap();
        assert_eq!(next_watch(&mut events).await, Some(3));
        assert_eq!(first.viewer_rows().unwrap().len(), 2);
        let cleared = second.viewers(&json!({"sessionKeys":[]})).unwrap();
        assert_eq!(next_watch(&mut events).await, Some(4));
        assert_eq!(
            second.viewer_rows().unwrap()[0]["watchedSessions"],
            replacement["sessionKeys"]
        );
        drop(first);
        assert_eq!(next_watch(&mut events).await, Some(5));
        assert_eq!(second.viewer_rows().unwrap(), Vec::<Value>::new());
        assert!(!isolated.has_changed().unwrap());
        println!(
            "viewer-fixture:{}",
            json!([result, event, row, replacement, cleared])
        );
    }

    #[test]
    fn presence_is_self_only_and_tracks_each_live_connection() {
        let registry = Registry::default();
        let one = registry.join("owner1".into(), "c1").unwrap();
        assert!(registry.join("owner1".into(), "c1").is_none());
        let two = registry.join("owner1".into(), "c2").unwrap();
        let other = registry.join("owner2".into(), "private").unwrap();
        assert_eq!(
            one.report(&json!({}), None).unwrap()["people"][0]["activity"],
            Value::Null
        );
        assert_eq!(one.active(&json!({})).unwrap(), json!({"ok":true}));
        let me=two.report(&json!({"action":"person","person":"me","include":["devices","network","location"]}),Some("Example")).unwrap();
        assert_eq!(me["totalPeople"], 1);
        let mine = &me["people"][0];
        assert_eq!(mine["name"], "Example");
        assert_eq!(
            mine["devices"][0]["connections"].as_array().unwrap().len(),
            2
        );
        assert_eq!(
            mine["devices"][0]["connections"][0]["location"]["status"],
            "unavailable"
        );
        assert_eq!(
            mine["devices"][0]["connections"][0]["network"]["ip"],
            Value::Null
        );
        assert_eq!(mine["activity"]["deviceId"], mine["devices"][0]["id"]);
        assert!(!me.to_string().contains("private"));
        let lookup = json!({"action":"device","deviceId":mine["activity"]["deviceId"]});
        let absent = other.report(&lookup, None).unwrap();
        assert_eq!(absent["status"], "not-found");
        assert_eq!(absent["devices"], json!([]));
        assert_eq!(
            other
                .report(&json!({"action":"person","person":"Example"}), None)
                .unwrap()["status"],
            "not-found"
        );
        let device = one.report(&lookup, None).unwrap();
        assert_eq!(
            device["devices"][0]["connections"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        drop(one);
        let after = two
            .report(&json!({"include":["devices"],"limit":1}), None)
            .unwrap();
        let remaining = &after["people"][0];
        assert_eq!(remaining["activity"], Value::Null);
        assert_eq!(remaining["devices"][0]["connections"], json!([{"id":"c2"}]));
        let titles = json!({"sessionKey":"main","items":[{"id":"1","name":"read","input":"only test data"}]});
        let RpcDispatchOutcome::Handled(reply) = disabled_titles(&titles) else {
            panic!("titles");
        };
        assert_eq!(reply, json!({"disabled":true,"titles":{}}));
        println!(
            "online-fixture:{}",
            json!([me, absent, device, after, reply])
        );
        drop(two);
        drop(other);
        assert!(registry.0.lock().unwrap().is_empty());
    }

    #[test]
    fn no_authless_or_synthetic_user_input_for_activity() {
        let registry = Registry::default();
        let peer = registry.join("tester".into(), "a").unwrap();
        for invalid in [
            json!({"action":"person"}),
            json!({"action":"device","person":"a"}),
            json!({"action":"device","deviceId":" "}),
            json!({"limit":0}),
            json!({"limit":101}),
            json!({"include":["unknown"]}),
            json!({"action":null}),
            json!({"person":"me"}),
            json!({"include":["network","network"]}),
            json!({"action":"list","deviceId":"a"}),
            json!({"owner":"other"}),
        ] {
            assert!(peer.report(&invalid, None).is_err());
        }
        assert!(peer.active(&json!({"at":5})).is_err());
        assert!(peer.active(&json!({"ip":"127.0.0.1"})).is_err());
        let p = peer.report(&json!({}), None).unwrap();
        assert!(p["people"][0]["activity"].is_null());
        assert!(p["people"][0].get("devices").is_none());
        for malformed in [
            json!({"items":[],"sessionKey":"x"}),
            json!({"items":[{"name":"a","id":"b","input":"x".repeat(4001)}],"sessionKey":"x"}),
            json!({"items":[{"name":"a","id":"b","input":"c","extra":true}],"sessionKey":"x"}),
            json!({"sessionKey":"main","items":vec![json!({"name":"a","id":"b","input":"c"});25]}),
        ] {
            assert!(matches!(
                disabled_titles(&malformed),
                RpcDispatchOutcome::Error { .. }
            ));
        }
    }
    #[test]
    fn process_identity_is_stable_and_exposes_only_the_public_key() {
        let public = ident().unwrap();
        assert_eq!(public, ident().unwrap());
        let raw = B64.decode(public["publicKey"].as_str().unwrap()).unwrap();
        assert_eq!(raw.len(), 32);
        assert_eq!(public["deviceId"], format!("{:x}", Sha256::digest(&raw)));
        assert_eq!(public.as_object().unwrap().len(), 2);
    }
}
