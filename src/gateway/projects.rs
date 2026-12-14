//! Local project registry. Files are never read from Git, and registration
//! never runs a command, clones a remote, or changes a checkout.
use super::*;
use unicode_normalization::char::is_combining_mark;

const MAX: usize = 256;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct List {
    include_observed: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Register {
    path: String,
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Rename {
    project_id: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Remove {
    id: String,
    delete_checkout: Option<bool>,
}

#[derive(Deserialize, serde::Serialize, Clone)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Project {
    id: String,
    display_name: String,
    repo_root: String,
}

impl Project {
    fn record(&self) -> Value {
        json!({"id":self.id,"displayName":self.display_name,"source":"registered"})
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn name(value: &str) -> Result<String, &'static str> {
    let clean = value.trim();
    if clean.is_empty()
        || value.encode_utf16().count() > 128
        || value.chars().any(char::is_control)
        || clean.contains(['/', '\\'])
        || clean.contains("://")
    {
        return Err("expected a non-empty display name, not a path or URL");
    }
    Ok(clean.into())
}

// Match project-registry.kernel and agents/worktrees/name. Normalized output
// is ASCII, so the byte slices below are always at character boundaries.
fn next_id(title: &str, entries: &[Project]) -> String {
    let normalized = title
        .nfkd()
        .filter(|c| !is_combining_mark(*c))
        .collect::<String>()
        .to_lowercase()
        .replace('&', " and ");
    let mut base = normalized
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if base.is_empty() {
        base = "project".into();
    }
    if base.len() > 64 {
        base.truncate(64);
        if let Some(n) = base.rfind('-') {
            base.truncate(n);
        }
    }
    let mut id = base.clone();
    let mut n = 2;
    while entries.iter().any(|item| item.id == id) {
        let suffix = format!("-{n}");
        let stem = base[..base.len().min(64 - suffix.len())].trim_end_matches('-');
        id = format!("{stem}{suffix}");
        n += 1;
    }
    id
}

fn path_key(path: &str) -> String {
    if cfg!(windows) {
        path.to_lowercase().replace('/', "\\")
    } else {
        path.to_string()
    }
}

fn registry(config: &Value) -> Result<Vec<Project>, &'static str> {
    let bad = "invalid local project registry";
    let Some(projects) = config.get("projects") else {
        return Ok(vec![]);
    };
    if !projects.is_object() {
        return Err(bad);
    }
    let Some(values) = projects.get("registered") else {
        return Ok(vec![]);
    };
    if values.as_array().is_none_or(|entries| entries.len() > MAX) {
        return Err(bad);
    }
    let entries: Vec<Project> = serde_json::from_value(values.clone()).map_err(|_| bad)?;
    let mut ids = HashSet::new();
    let mut roots = HashSet::new();
    for item in &entries {
        if !valid_id(&item.id)
            || !ids.insert(&item.id)
            || !roots.insert(path_key(&item.repo_root))
            || name(&item.display_name).as_deref() != Ok(item.display_name.as_str())
            || !Path::new(&item.repo_root).is_absolute()
        {
            return Err(bad);
        }
    }
    Ok(entries)
}

fn list(config: &Value, entries: &[Project]) -> Result<Value, &'static str> {
    // The local gateway has no multi-owner projection. Don't leak a roster
    // from a config that requires per-user or per-role project filtering.
    if config.pointer("/agents/ownership").is_some()
        || config.pointer("/gateway/roles/definitions").is_some()
    {
        return Err("multi-owner project views are unavailable");
    }
    let mut rows = entries.iter().map(Project::record).collect::<Vec<_>>();
    for agent in agent_state_from_config(config).entries.into_values() {
        let label = Path::new(&agent.workspace)
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| name(s).ok())
            .unwrap_or_else(|| agent.id.clone());
        rows.push(
            json!({"id":format!("workspace:{}",agent.id),"displayName":label,
                  "agentId":agent.id,"source":"workspace"}),
        );
    }
    rows.sort_by_cached_key(|row| {
        (
            row["displayName"]
                .as_str()
                .unwrap_or_default()
                .to_lowercase(),
            row["id"].as_str().unwrap_or_default().to_owned(),
        )
    });
    Ok(json!({"projects":rows}))
}

fn checkout(request: &str, roots: Vec<String>) -> Result<PathBuf, &'static str> {
    use config_commit::safe_local_path;
    let rejected = "expected a local Git checkout in projects.allowedRoots";
    if request.len() > 2048
        || request.trim() != request
        || request.chars().any(char::is_control)
        || roots.len() > 64
    {
        return Err(rejected);
    }
    let requested = Path::new(request);
    let allowed = roots
        .iter()
        .map(Path::new)
        .filter(|p| p.file_name().is_some() && requested.starts_with(p))
        .any(|p| safe_local_path(p) && p.is_dir());
    if !allowed || !safe_local_path(requested) {
        return Err(rejected);
    }
    let path: PathBuf = requested.components().collect();
    let git = path.join(".git");
    // Refuse linked worktrees and indirections. Do not follow any paths
    // from files in the repository or consult the user's Git config.
    for dir in [&git, &git.join("objects"), &git.join("refs")] {
        if !safe_local_path(dir) || !dir.is_dir() {
            return Err(rejected);
        }
    }
    let head = git.join("HEAD");
    if !safe_local_path(&head) || !head.is_file() {
        return Err(rejected);
    }
    Ok(path)
}

impl RpcDispatcher {
    pub(super) async fn local_projects(&self, req: &RpcRequestFrame) -> RpcDispatchOutcome {
        match self.project_action(req).await {
            Ok(row) => RpcDispatchOutcome::Handled(row),
            Err(e) => e,
        }
    }

    async fn project_action(&self, req: &RpcRequestFrame) -> Result<Value, RpcDispatchOutcome> {
        use session_ops::parse;
        let invalid = RpcDispatchOutcome::bad_request;
        let snapshot = self.config.get_snapshot().await;
        let mut entries = registry(&snapshot.config).map_err(invalid)?;
        let result = match normalize(&req.method).as_str() {
            "projects.list" => {
                if parse::<List>(req)?.include_observed == Some(true) {
                    return Err(invalid("observed checkouts are unavailable"));
                }
                return list(&snapshot.config, &entries).map_err(invalid);
            }
            "projects.register" => {
                let input = parse::<Register>(req)?;
                let roots: Vec<String> = snapshot
                    .config
                    .pointer("/projects/allowedRoots")
                    .cloned()
                    .and_then(|v| serde_json::from_value(v).ok())
                    .ok_or_else(|| invalid("projects.allowedRoots is required"))?;
                let path = tokio::task::spawn_blocking(move || checkout(&input.path, roots))
                    .await
                    .map_err(|_| RpcDispatchOutcome::internal_error("project worker unavailable"))?
                    .map_err(invalid)?;
                let repo_root = path
                    .to_str()
                    .ok_or_else(|| invalid("expected Unicode path"))?
                    .to_owned();
                let display_name = name(input.name.as_deref().unwrap_or_else(|| {
                    path.file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Project")
                }))
                .map_err(invalid)?;
                if let Some(previous) = entries
                    .iter()
                    .find(|p| path_key(&p.repo_root) == path_key(&repo_root))
                {
                    return Ok(previous.record());
                }
                if entries.len() >= MAX {
                    return Err(invalid("project limit reached"));
                }
                let project = Project {
                    id: next_id(&display_name, &entries),
                    display_name,
                    repo_root,
                };
                let row = project.record();
                entries.push(project);
                row
            }
            "projects.rename" => {
                let input = parse::<Rename>(req)?;
                let project = entries
                    .iter_mut()
                    .find(|p| p.id == input.project_id)
                    .ok_or_else(|| invalid("unknown project id"))?;
                project.display_name = name(&input.name).map_err(invalid)?;
                project.record()
            }
            "projects.remove" => {
                let input = parse::<Remove>(req)?;
                if input.delete_checkout == Some(true) {
                    return Err(invalid("registered checkouts cannot be deleted"));
                }
                let index = entries
                    .iter()
                    .position(|p| p.id == input.id)
                    .ok_or_else(|| invalid("unknown project id"))?;
                entries.remove(index);
                json!({"removed":true})
            }
            _ => return Err(invalid("unsupported project method")),
        };
        // Same revision, path and durability checks as config.patch.
        let change = json!({"projects":{"registered":entries}});
        self.config
            .patch(change.to_string(), Some(snapshot.hash))
            .await
            .map_err(RpcDispatchOutcome::bad_request)?;
        Ok(result)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture() -> PathBuf {
        let mut entropy = [0u8; 12];
        getrandom::getrandom(&mut entropy).unwrap();
        let root = std::env::temp_dir().join(format!(
            "projects-{}",
            BASE64_URL_SAFE_NO_PAD.encode(entropy)
        ));
        fs::create_dir(&root).unwrap();
        for basename in ["One", "Two"] {
            let git = root.join(basename).join(".git");
            fs::create_dir_all(git.join("objects")).unwrap();
            fs::create_dir(git.join("refs")).unwrap();
            fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
            fs::write(
                git.join("config"),
                "[remote \"origin\"]\nurl = https://fixture:private@example.invalid/repo",
            )
            .unwrap();
        }
        root
    }

    async fn dispatch(r: &RpcDispatcher, method: &str, p: Value) -> RpcDispatchOutcome {
        r.handle_request(&RpcRequestFrame {
            id: "test".into(),
            method: format!("projects.{method}"),
            params: p,
        })
        .await
    }

    async fn call(r: &RpcDispatcher, method: &str, p: Value) -> Value {
        match dispatch(r, method, p).await {
            RpcDispatchOutcome::Handled(v) => v,
            err => panic!("unexpected reply {err:?}"),
        }
    }

    async fn configure(r: &RpcDispatcher, root: &Path) {
        let rev = r.config.get_snapshot().await.hash;
        let doc = json!({"config":{"storePath":root.join("config.json")},"projects":{"allowedRoots":[root]}});
        r.config.patch(doc.to_string(), Some(rev)).await.unwrap();
    }

    #[tokio::test]
    async fn actual_directory_registry_persists_and_never_deletes_or_discloses_paths() {
        let r = RpcDispatcher::new();
        let root = fixture();
        configure(&r, &root).await;
        let one = root.join("One");
        let project = call(&r, "register", json!({"path":one,"name":"Café & Tea"})).await;
        assert_eq!(project["id"], "cafe-and-tea");
        assert_eq!(
            call(&r, "register", json!({"path":one,"name":"New name"})).await,
            project
        );
        let two = call(
            &r,
            "register",
            json!({"path":root.join("Two"),"name":"Cafe and Tea"}),
        )
        .await;
        assert_eq!(two["id"], "cafe-and-tea-2");
        let renamed = call(
            &r,
            "rename",
            json!({"projectId":project["id"],"name":" Zulu "}),
        )
        .await;
        assert_eq!(renamed["id"], project["id"]);
        assert_eq!(renamed["displayName"], "Zulu");
        let restart = RpcDispatcher::new();
        configure(&restart, &root).await;
        let list = call(&restart, "list", json!({})).await;
        assert_eq!(list["projects"][0], two);
        assert_eq!(list["projects"][1]["id"], "workspace:main");
        assert_eq!(list["projects"][2], renamed);
        assert!(!list.to_string().contains("projects-"));
        assert!(!list.to_string().contains("private"));
        assert!(!list.to_string().contains("repoRoot"));
        let removed = call(&restart, "remove", json!({"id":project["id"]})).await;
        assert_eq!(removed, json!({"removed":true}));
        assert!(one.join(".git/HEAD").is_file());
        assert_eq!(
            call(&restart, "list", json!({}))
                .await
                .get("projects")
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            2
        );
        println!(
            "projects-fixture:{}",
            json!([project, two, renamed, list, removed])
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn rejects_disallowed_checkout_roots_and_unsupported_operations() {
        let r = RpcDispatcher::new();
        let root = fixture();
        let one = root.join("One");
        let other = fixture();
        assert!(!matches!(
            dispatch(&r, "register", json!({"path":one})).await,
            RpcDispatchOutcome::Handled(_)
        ));
        configure(&r, &root).await;
        let registered = call(&r, "register", json!({"path":one})).await;
        let before = r.config.get_snapshot().await.hash;
        for (method, params) in [
            ("list", json!({"includeObserved":true})),
            ("register", json!({"path":other.join("Two")})),
            ("register", json!({"path":root})),
            (
                "register",
                json!({"path":root.join("One").join("..").join("Two")}),
            ),
            ("register", json!({"path":one,"name":"  "})),
            ("register", json!({"path":one,"gitUrl":"ignored"})),
            (
                "remove",
                json!({"id":registered["id"],"deleteCheckout":true}),
            ),
            ("remove", json!({"id":"workspace:main"})),
            ("rename", json!({"projectId":"workspace:main","name":"no"})),
            (
                "rename",
                json!({"projectId":registered["id"],"name":"\\secret"}),
            ),
        ] {
            assert!(!matches!(
                dispatch(&r, method, params).await,
                RpcDispatchOutcome::Handled(_)
            ));
        }
        #[cfg(unix)]
        {
            let link = root.join("alias");
            std::os::unix::fs::symlink(other.join("Two"), &link).unwrap();
            assert!(!matches!(
                dispatch(&r, "register", json!({"path":link})).await,
                RpcDispatchOutcome::Handled(_)
            ));
            std::fs::remove_file(link).unwrap();
        }
        assert_eq!(r.config.get_snapshot().await.hash, before);
        assert!(one.join(".git/HEAD").is_file());
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(other).unwrap();
    }

    #[test]
    fn slug_truncation_reserved_names_and_registry_duplicates() {
        assert_eq!(next_id("名字", &[]), "project");
        assert_eq!(next_id(&format!("hello {}", "x".repeat(80)), &[]), "hello");
        let id = "a".repeat(64);
        let p = Project {
            id: id.clone(),
            display_name: id.clone(),
            repo_root: std::env::temp_dir().to_str().unwrap().into(),
        };
        assert_eq!(
            next_id(&id, std::slice::from_ref(&p)),
            format!("{}-2", "a".repeat(62))
        );
        assert!(registry(&json!({"projects":{"registered":[p,p]}})).is_err());
        assert!(list(&json!({"agents":{"ownership":true}}), &[]).is_err());
    }
}
