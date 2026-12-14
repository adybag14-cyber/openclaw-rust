//! Personal, revisioned text bundles. Storage and reads stay within the
//! verified device profile. No path is opened, unpacked or executed.
use super::*;
pub(super) mod discovery;
mod upload;
pub(super) use upload::{upload, Uploads};

const MAX_VERSIONS: usize = 16;
const MAX_SKILLS: usize = 32;
const MAX_REFERENCES: usize = 8;
const MAIN: &str = "SKILL.md";
type Files = BTreeMap<String, String>;

fn missing() -> RpcDispatchOutcome {
    RpcDispatchOutcome::not_found("personal skill or revision not found")
}
fn conflict() -> RpcDispatchOutcome {
    RpcDispatchOutcome::bad_request("skill revision or name conflict; refresh the library")
}
fn valid_slug(slug: &str) -> bool {
    (1..=63).contains(&slug.len())
        && !slug.starts_with('-')
        && slug
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}
fn valid_path(path: &str) -> bool {
    let Some(file) = path.strip_prefix("references/") else {
        return false;
    };
    let Some((slug, ext)) = file.rsplit_once('.') else {
        return false;
    };
    valid_slug(slug)
        && matches!(ext, "txt" | "md")
        && !matches!(slug, "con" | "nul" | "aux" | "prn")
        && !((slug.starts_with("com") || slug.starts_with("lpt"))
            && slug.len() == 4
            && matches!(slug.as_bytes()[3], b'1'..=b'9'))
}
fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == b'-',
            _ => c.is_ascii_digit() || (b'a'..=b'f').contains(&c),
        })
}
fn new_id() -> Checked<String> {
    let mut bytes = [0; 16];
    getrandom::getrandom(&mut bytes).map_err(|_| unavailable())?;
    bytes[6] = (bytes[6] & 15) | 64;
    bytes[8] = (bytes[8] & 63) | 128;
    let hex = format!("{:032x}", u128::from_be_bytes(bytes));
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}
fn command(slug: &str, id: &str) -> String {
    let label = slug
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("_");
    format!(
        "s_{}_{}",
        label[..label.len().min(9)].trim_end_matches('_'),
        &id.replace('-', "")[..20]
    )
}
// The local format deliberately accepts just two plain scalar fields,
// not arbitrary YAML, anchors, directives or executable metadata.
fn description<'a>(text: &'a str, slug: &str) -> Option<&'a str> {
    if text.len() > 65536 || text.contains('\0') {
        return None;
    }
    let mut lines = text.lines();
    if lines.next()? != "---" {
        return None;
    }
    let mut name = None;
    let mut description = None;
    for line in lines.by_ref().take(3) {
        if line == "---" && name == Some(slug) {
            return description;
        }
        let (k, v) = line.split_once(": ")?;
        let v = v.trim();
        match k {
            "name" if name.is_none() => name = Some(v),
            "description"
                if description.is_none()
                    && v.starts_with(char::is_alphanumeric)
                    && !v.chars().any(char::is_control)
                    && !v.contains(" #")
                    && !v.contains(": ")
                    && v.encode_utf16().count() <= 1024 =>
            {
                description = Some(v)
            }
            _ => return None,
        }
    }
    None
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestFile<'a> {
    path: &'a str,
    sha256: String,
    size_bytes: usize,
    executable: bool,
}
impl<'a> ManifestFile<'a> {
    fn make(path: &'a str, text: &str) -> Self {
        Self {
            path,
            sha256: digest(text.as_bytes()),
            size_bytes: text.len(),
            executable: false,
        }
    }
}

#[derive(Clone, PartialEq, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Version {
    at: u64,
    text: String,
    files: Files,
}
impl Version {
    fn revision(&self) -> String {
        // Canonical upstream tree v1: ASCII paths in lexical order, field
        // order from the serialized manifest, byte lengths not JS characters.
        let items = std::iter::once(ManifestFile::make(MAIN, &self.text))
            .chain(self.files.iter().map(|(p, v)| ManifestFile::make(p, v)))
            .collect::<Vec<_>>();
        digest(
            &serde_json::to_vec(&("openclaw.skill-library.tree.v1", items))
                .expect("bounded string manifest is serializable"),
        )
    }
    fn valid(&self, slug: &str) -> bool {
        description(&self.text, slug).is_some()
            && self.files.len() <= MAX_REFERENCES
            && self
                .files
                .iter()
                .all(|(p, t)| valid_path(p) && t.len() <= 8192 && !t.contains('\0'))
    }
}

#[derive(Clone, PartialEq, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Record {
    slug: String,
    revision: String,
    enabled: bool,
    created: u64,
    updated: u64,
    versions: BTreeMap<String, Version>,
}
struct Owner<'a> {
    id: &'a str,
    label: &'a str,
    writer: bool,
}
impl Record {
    fn entry(&self, who: &Owner<'_>, id: &str, rev: &str, removed: bool) -> Checked<Value> {
        let v = self.versions.get(rev).ok_or_else(missing)?;
        let desc = description(&v.text, &self.slug).ok_or_else(unavailable)?;
        Ok(
            json!({"skillId":id,"slug":self.slug,"name":command(&self.slug,id),
            "description":desc,"ownerProfileId":who.id,"ownerLabel":who.label,
            "authorProfileId":who.id,"shared":false,"enabled":self.enabled,
            "removed":removed,"revision":rev,"createdAt":self.created,
            "updatedAt":self.updated,"canEdit":who.writer}),
        )
    }
    fn receipt(&self, who: &Owner<'_>, id: &str, state: &str) -> Checked<Value> {
        Ok(json!({"state":state,"target":"personal",
            "entry":self.entry(who,id,&self.revision,state=="removed")?,
            "sessionActivation":"new-sessions",
            "nextAction":if state=="removed"{"Removed from this device's library."}
            else{"Stored as a private text bundle. Automatic session activation is unavailable."}}))
    }
    fn read(&self, who: &Owner<'_>, id: &str, rev: &str) -> Checked<Value> {
        let v = self.versions.get(rev).ok_or_else(missing)?;
        let mut revisions: Vec<_> = self.versions.iter().collect();
        revisions.sort_by_key(|(_, v)| std::cmp::Reverse(v.at));
        Ok(
            json!({"entry":self.entry(who,id,rev,false)?,"content":v.text,
            "files":v.files.iter().map(|(p,t)|json!({"path":p,"content":t,"encoding":"utf8","executable":false})).collect::<Vec<_>>(),
            "revisions":revisions.into_iter().map(|(r,v)|json!({"revision":r,"createdAt":v.at})).collect::<Vec<_>>() }),
        )
    }
}

#[derive(Clone, PartialEq, Deserialize, serde::Serialize, Default)]
#[serde(transparent)]
pub(super) struct Library(BTreeMap<String, Record>);

impl Library {
    pub(super) fn valid(&self) -> bool {
        let mut slugs = HashSet::new();
        self.0.len() <= MAX_SKILLS
            && self.0.iter().all(|(id, item)| {
                valid_id(id)
                    && valid_slug(&item.slug)
                    && slugs.insert(&item.slug)
                    && item.versions.len() <= MAX_VERSIONS
                    && item.versions.contains_key(&item.revision)
                    && item
                        .versions
                        .iter()
                        .all(|(r, v)| v.valid(&item.slug) && *r == v.revision())
            })
    }
    fn checked(&mut self, id: &str, expected: &str) -> Checked<&mut Record> {
        let item = self.0.get_mut(id).ok_or_else(missing)?;
        if item.revision != expected {
            return Err(conflict());
        }
        Ok(item)
    }
}

pub(super) enum Request {
    Upload(upload::Input),
    List(bool),
    Read(String, Option<String>),
    Save {
        base: Option<(String, String)>,
        slug: String,
        text: String,
        files: Files,
        keep: Vec<String>,
    },
    Mutate {
        id: String,
        expected: String,
        action: String,
        target: Option<String>,
    },
}
fn field<'a>(p: &'a Value, key: &str, valid: fn(&str) -> bool) -> Checked<&'a str> {
    p[key].as_str().filter(|s| valid(s)).ok_or_else(invalid)
}
fn array<'a>(p: &'a Value, key: &str) -> Checked<&'a [Value]> {
    match p.get(key) {
        None => Ok(&[]),
        Some(Value::Array(a)) if a.len() <= MAX_REFERENCES => Ok(a),
        _ => Err(invalid()),
    }
}
impl Request {
    pub(super) fn parse(name: &str, p: &Value) -> Checked<Self> {
        match name {
            "skills.library.upload" => upload::Input::parse(p).map(Self::Upload),
            "skills.library.list" => {
                only(p, &["scope"])?;
                match p.get("scope") {
                    None => Ok(Self::List(false)),
                    Some(Value::String(s)) if matches!(s.as_str(), "mine" | "all" | "team") => {
                        Ok(Self::List(s == "team"))
                    }
                    _ => Err(invalid()),
                }
            }
            "skills.library.read" => {
                only(p, &["skillId", "revision"])?;
                Ok(Self::Read(
                    field(p, "skillId", valid_id)?.into(),
                    p.get("revision")
                        .map(|_| field(p, "revision", hex).map(String::from))
                        .transpose()?,
                ))
            }
            "skills.library.save" => {
                only(
                    p,
                    &[
                        "slug",
                        "content",
                        "skillId",
                        "expectedRevision",
                        "files",
                        "retainFiles",
                    ],
                )?;
                let slug = field(p, "slug", valid_slug)?;
                let text = p["content"].as_str().ok_or_else(invalid)?;
                if description(text, slug).is_none() {
                    return Err(invalid());
                }
                let base = match (p.get("skillId"), p.get("expectedRevision")) {
                    (None, Some(Value::Null)) => None,
                    (Some(_), Some(_)) => Some((
                        field(p, "skillId", valid_id)?.into(),
                        field(p, "expectedRevision", hex)?.into(),
                    )),
                    _ => return Err(invalid()),
                };
                let mut files = Files::new();
                for file in array(p, "files")? {
                    only(file, &["path", "content", "encoding", "executable"])?;
                    let path = field(file, "path", valid_path)?;
                    let body = file["content"]
                        .as_str()
                        .filter(|t| t.len() <= 8192 && !t.contains('\0'))
                        .ok_or_else(invalid)?;
                    if file.get("encoding").is_some_and(|v| v != "utf8")
                        || file.get("executable").is_some_and(|v| v != false)
                        || files.insert(path.into(), body.into()).is_some()
                    {
                        return Err(invalid());
                    }
                }
                let mut keep = vec![];
                for path in array(p, "retainFiles")? {
                    keep.push(
                        path.as_str()
                            .filter(|s| valid_path(s))
                            .ok_or_else(invalid)?
                            .to_owned(),
                    );
                }
                if (!keep.is_empty() && base.is_none()) || files.len() + keep.len() > MAX_REFERENCES
                {
                    return Err(invalid());
                }
                Ok(Self::Save {
                    base,
                    slug: slug.into(),
                    text: text.into(),
                    files,
                    keep,
                })
            }
            "skills.library.mutate" => {
                only(p, &["skillId", "expectedRevision", "action", "revision"])?;
                let action = field(p, "action", |s| {
                    matches!(s, "enable" | "disable" | "remove" | "rollback")
                })?;
                let target = p
                    .get("revision")
                    .map(|_| field(p, "revision", hex).map(String::from))
                    .transpose()?;
                if (action == "rollback") != target.is_some() {
                    return Err(invalid());
                }
                Ok(Self::Mutate {
                    id: field(p, "skillId", valid_id)?.into(),
                    expected: field(p, "expectedRevision", hex)?.into(),
                    action: action.into(),
                    target,
                })
            }
            _ => Err(invalid()),
        }
    }
    pub(super) fn run(self, profile: &mut Profile, owner_id: &str, writer: bool) -> Checked<Value> {
        let owner = Owner {
            id: owner_id,
            label: profile.display_name.as_deref().unwrap_or(owner_id),
            writer,
        };
        let library = &mut profile.library;
        let now = now_ms();
        match self {
            Self::List(team) => {
                let entries = if team {
                    vec![]
                } else {
                    library
                        .0
                        .iter()
                        .map(|(id, item)| item.entry(&owner, id, &item.revision, false))
                        .collect::<Checked<Vec<_>>>()?
                };
                Ok(
                    json!({"entries":entries,"profileId":owner_id,"multipleProfiles":false,
                    "defaultTarget":if writer{"personal"}else{"unavailable"},
                    "canManageWorkspace":false,"defaultSelectionLimit":0,
                    "defaultSelectionNotice":"Private authoring only; no automatic session activation."}),
                )
            }
            Self::Read(id, rev) => {
                let item = library.0.get(&id).ok_or_else(missing)?;
                item.read(&owner, &id, rev.as_deref().unwrap_or(&item.revision))
            }
            Self::Upload(_) => Err(invalid()), // Needs the gateway-wide upload limit.
            _ if !writer => Err(invalid()),
            Self::Save {
                base,
                slug,
                text,
                mut files,
                keep,
            } => {
                let id = if let Some((id, expected)) = base {
                    let item = library.checked(&id, &expected)?;
                    if item.slug != slug {
                        return Err(conflict());
                    }
                    let previous = item.versions.get(&expected).ok_or_else(unavailable)?;
                    for path in keep {
                        let retained = previous.files.get(&path).ok_or_else(invalid)?;
                        if files.insert(path, retained.clone()).is_some() {
                            return Err(invalid());
                        }
                    }
                    id
                } else {
                    if library.0.len() >= MAX_SKILLS || library.0.values().any(|v| v.slug == slug) {
                        return Err(conflict());
                    }
                    let id = new_id()?;
                    if library.0.contains_key(&id) {
                        return Err(unavailable());
                    }
                    library.0.insert(
                        id.clone(),
                        Record {
                            slug,
                            revision: String::new(),
                            enabled: true,
                            created: now,
                            updated: now,
                            versions: BTreeMap::new(),
                        },
                    );
                    id
                };
                let item = library.0.get_mut(&id).ok_or_else(unavailable)?;
                let version = Version {
                    at: now.max(item.updated),
                    text,
                    files,
                };
                let rev = version.revision();
                if rev == item.revision {
                    return item.receipt(&owner, &id, "unchanged");
                }
                if item.versions.len() >= MAX_VERSIONS && !item.versions.contains_key(&rev) {
                    return Err(RpcDispatchOutcome::bad_request(
                        "personal skill history limit reached",
                    ));
                }
                item.updated = version.at;
                item.versions.entry(rev.clone()).or_insert(version);
                item.revision = rev;
                item.receipt(&owner, &id, "published")
            }
            Self::Mutate {
                id,
                expected,
                action,
                target,
            } => {
                let item = library.checked(&id, &expected)?;
                match action.as_str() {
                    "enable" | "disable" => item.enabled = action == "enable",
                    "rollback" => {
                        let revision = target
                            .filter(|rev| item.versions.contains_key(rev))
                            .ok_or_else(missing)?;
                        item.revision = revision;
                    }
                    "remove" => {
                        item.updated = item.updated.max(now);
                        let response = item.receipt(&owner, &id, "removed")?;
                        library.0.remove(&id);
                        return Ok(response);
                    }
                    _ => return Err(invalid()),
                }
                item.updated = item.updated.max(now);
                item.receipt(&owner, &id, "published")
            }
        }
    }
}
