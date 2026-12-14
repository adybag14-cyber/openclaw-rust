//! Local profile appearance. Only inert tokenized palettes and approved
//! built-in metadata, never CSS declarations, assets, file names or code.
//! Port of OpenClaw packages/gateway-protocol/src/theme.ts and theme-ids.ts;
//! upstream attribution is in parity/manifest/openclaw-LICENSE.txt.
use super::*;
use regex::Regex;
use std::sync::LazyLock;

const ID: &str = "ui.theme";
const MODE: &str = "ui.themeMode";
const PREFIX: &str = "ui.themeDefinition.";
const COLORS: [&str; 19] = [
    "background",
    "foreground",
    "card",
    "card-foreground",
    "popover",
    "popover-foreground",
    "primary",
    "primary-foreground",
    "secondary",
    "secondary-foreground",
    "muted",
    "muted-foreground",
    "accent",
    "accent-foreground",
    "destructive",
    "destructive-foreground",
    "border",
    "input",
    "ring",
];
const FONTS: [&str; 2] = ["font-sans", "font-mono"];
const TYPEFACES: [&str; 10] = [
    "instrument-sans",
    "geist",
    "dm-sans",
    "ibm-plex-sans",
    "space-grotesk",
    "atkinson-hyperlegible",
    "fraunces",
    "lora",
    "jetbrains-mono",
    "system",
];
static BUILTINS: LazyLock<Vec<Value>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../parity/manifest/builtin-themes.json"))
        .expect("invalid embedded theme catalogue")
});
static LOCAL_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9][a-z0-9_-]{0,63}$").unwrap());
static OWNER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^@?[a-zA-Z0-9][a-zA-Z0-9._-]*(?:/[a-zA-Z0-9][a-zA-Z0-9._-]*)*$").unwrap()
});
static ICON: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^lobster:[a-z][a-z0-9-]{0,47}$").unwrap());
static INVISIBLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]").unwrap());
fn valid_id(s: &str) -> bool {
    s.len() <= 256
        && (BUILTINS.iter().any(|v| v["id"] == s)
            || s.rsplit_once('/').is_some_and(|(owner, local)| {
                !owner.starts_with("user/") && OWNER.is_match(owner) && LOCAL_ID.is_match(local)
            }))
}
fn valid_mode(s: &str) -> bool {
    matches!(s, "system" | "light" | "dark")
}
fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}
fn clean(v: &Value, max: usize) -> Checked<&str> {
    let raw = v.as_str().ok_or_else(invalid)?;
    let s = trim(raw);
    if s.is_empty() || s.encode_utf16().count() > max || raw.chars().any(|c| c.is_ascii_control()) {
        return Err(invalid());
    }
    Ok(s)
}
fn choice<'a>(v: &'a Value, allowed: &[&str]) -> Checked<&'a str> {
    v.as_str()
        .filter(|s| allowed.contains(s))
        .ok_or_else(invalid)
}
static COLOR: LazyLock<Regex> = LazyLock::new(|| {
    let n = r"[+-]?(?:[0-9]+(?:\.[0-9]+)?|\.[0-9]+)(?:e[+-]?[0-9]+)?";
    let c = format!("{n}%?");
    let h = format!("{n}(?:deg|grad|rad|turn)?");
    let legacy = format!(
        r"(?:(?:rgb|rgba)\( *(?:{n} *, *{n} *, *{n}|{n}% *, *{n}% *, *{n}%)|(?:hsl|hsla)\( *{h} *, *{n}% *, *{n}%)(?: *, *{c})? *\)"
    );
    let modern = format!(
        r"(?:(?:rgb|rgba|oklab|lab)\( *{c} +{c} +{c}|(?:hsl|hsla)\( *{h} +{c} +{c}|(?:oklch|lch)\( *{c} +{c} +{h}|color\( *(?:srgb|srgb-linear|display-p3|a98-rgb|prophoto-rgb|rec2020|xyz|xyz-d50|xyz-d65) +{c} +{c} +{c})(?: */ *{c})? *\)"
    );
    Regex::new(&format!(r"(?i)^(?:transparent|white|black|#(?:[0-9a-f]{{3,4}}|[0-9a-f]{{6}}|[0-9a-f]{{8}})|{legacy}|{modern})$")).unwrap()
});
static FONT_LIST: LazyLock<Regex> = LazyLock::new(|| {
    let identifier = r"(?:--[a-z0-9_-]*|-?[a-z_][a-z0-9_-]*)";
    let family =
        format!(r#"(?:"[a-z0-9 ,'._-]*"|'[a-z0-9 ,"._-]*'|{identifier}(?: +{identifier})*)"#);
    Regex::new(&format!("(?i)^{family}(?: *, *{family})*$")).unwrap()
});
static QUOTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""[^"]*"|'[^']*'"#).unwrap());
fn font(s: &str) -> bool {
    if !s.is_ascii() || !FONT_LIST.is_match(s) {
        return false;
    }
    QUOTED.replace_all(s, "").split(',').all(|family| {
        let lower = family.trim().to_ascii_lowercase();
        let multiple = lower.contains(' ');
        lower.split_ascii_whitespace().all(|w| {
            !(matches!(
                w,
                "inherit" | "initial" | "unset" | "revert" | "revert-layer" | "default"
            ) || (multiple
                && matches!(
                    w,
                    "serif"
                        | "sans-serif"
                        | "monospace"
                        | "cursive"
                        | "fantasy"
                        | "system-ui"
                        | "ui-serif"
                        | "ui-sans-serif"
                        | "ui-monospace"
                        | "ui-rounded"
                        | "emoji"
                        | "math"
                        | "fangsong"
                        | "-webkit-body"
                )))
        })
    })
}
fn palette(input: &Value) -> Checked<Value> {
    let map = input.as_object().ok_or_else(invalid)?;
    if !map
        .keys()
        .all(|k| COLORS.contains(&k.as_str()) || FONTS.contains(&k.as_str()))
    {
        return Err(invalid());
    }
    let mut out = json!({});
    for key in COLORS {
        let value = clean(&input[key], 120)?;
        if !value.is_ascii() || !COLOR.is_match(value) {
            return Err(invalid());
        }
        out[key] = json!(value);
    }
    for key in FONTS {
        if let Some(item) = input.get(key) {
            let value = clean(item, 120)?;
            if !font(value) {
                return Err(invalid());
            }
            out[key] = json!(value);
        }
    }
    Ok(out)
}
fn definition(input: &Value) -> Checked<Value> {
    only(
        input,
        &[
            "name",
            "description",
            "light",
            "dark",
            "mascot",
            "brandName",
            "brandIcon",
            "workingIndicator",
            "lobsterdex",
            "communityLinks",
            "workingPhrases",
            "critters",
            "avatarHat",
        ],
    )?;
    let mut out =
        json!({"name":clean(&input["name"],80)?,"description":clean(&input["description"],320)?});
    for mode in ["light", "dark"] {
        if let Some(value) = input.get(mode) {
            out[mode] = palette(value)?
        }
    }
    if out.get("light").is_none() && out.get("dark").is_none() {
        return Err(invalid());
    }
    if let Some(v) = input.get("brandName") {
        let name = clean(v, 80)?;
        if INVISIBLE.is_match(name) {
            return Err(invalid());
        }
        out["brandName"] = json!(name)
    }
    for (key, allowed) in [
        ("mascot", &["claw", "none"][..]),
        ("brandIcon", &["claw", "mark"]),
        ("workingIndicator", &["claw", "dots", "brand", "none"]),
        (
            "avatarHat",
            &["fedora", "crown", "santa", "party", "pumpkin"],
        ),
    ] {
        if let Some(v) = input.get(key) {
            out[key] = json!(choice(v, allowed)?)
        }
    }
    for key in ["lobsterdex", "communityLinks"] {
        if let Some(v) = input.get(key) {
            out[key] = json!(v.as_bool().ok_or_else(invalid)?)
        }
    }
    for (key, max) in [("workingPhrases", 24), ("critters", 8)] {
        if let Some(v) = input.get(key) {
            let mut items = Vec::new();
            for item in v
                .as_array()
                .filter(|a| a.len() <= max)
                .ok_or_else(invalid)?
            {
                let token = if key == "workingPhrases" {
                    clean(item, 24)?
                } else {
                    choice(item, &["penguin", "fedora"])?
                };
                if items.contains(&token) {
                    return Err(invalid());
                }
                items.push(token);
            }
            out[key] = json!(items);
        }
    }
    if out.to_string().len() > 4096 {
        return Err(invalid());
    }
    Ok(out)
}

pub(super) fn is_appearance(key: &str) -> bool {
    matches!(
        key,
        ID | MODE | super::BACKGROUND | "ui.accent" | "ui.fontUi" | "ui.fontChat" | "ui.tabIcon"
    ) || key.starts_with(PREFIX)
}
/// Keep the general preferences endpoint from becoming a palette-validation
/// bypass. It may set known appearance preferences, not author definitions.
pub(super) fn normalize_pref(key: &str, input: &mut Value) -> Checked<()> {
    if key.starts_with(PREFIX) {
        return Err(invalid());
    }
    if input.is_null() {
        return Ok(());
    }
    let s = input.as_str().unwrap_or_default();
    match key {
        ID if !valid_id(s) => Err(invalid()),
        MODE if !valid_mode(s) => Err(invalid()),
        "ui.accent" => {
            if s == "theme"
                || (s.len() == 7
                    && s.starts_with('#')
                    && s.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit))
            {
                *input = json!(s.to_ascii_lowercase());
                Ok(())
            } else {
                Err(invalid())
            }
        }
        "ui.fontUi" | "ui.fontChat" if !TYPEFACES.contains(&s) => Err(invalid()),
        "ui.tabIcon"
            if !(matches!(s, "default" | "agent" | "agent:rounded" | "agent:circle")
                || ICON.is_match(s)) =>
        {
            Err(invalid())
        }
        _ => Ok(()),
    }
}
#[derive(Clone)]
struct Theme {
    descriptor: Value,
    definition: Option<Value>,
}
impl Theme {
    fn imported(id: &str, def: Value) -> Self {
        let mut descriptor = def.clone();
        let map = descriptor
            .as_object_mut()
            .expect("validated theme definition");
        let modes = ["light", "dark"]
            .into_iter()
            .filter(|name| map.remove(*name).is_some())
            .collect::<Vec<_>>();
        map.insert("id".into(), json!(format!("user/{id}")));
        map.insert("source".into(), json!("user"));
        map.insert("modes".into(), json!(modes));
        Self {
            descriptor,
            definition: Some(def),
        }
    }
    fn supports(&self, mode: &str) -> bool {
        self.descriptor["modes"]
            .as_array()
            .is_some_and(|modes| modes.iter().any(|m| m == mode))
    }
    fn select_mode(&self, asked: Option<&Value>, current: &Value) -> Checked<Option<Value>> {
        let mode = match asked {
            Some(Value::Null) => "system",
            Some(v) => choice(v, &["light", "dark", "system"])?,
            None => current["mode"].as_str().ok_or_else(invalid)?,
        };
        if mode == "system" || self.supports(mode) {
            return Ok(asked.cloned());
        }
        if asked.is_some() {
            return Err(RpcDispatchOutcome::bad_request(
                "theme does not support the selected mode",
            ));
        }
        Ok(Some(json!(if self.supports("dark") {
            "dark"
        } else {
            "light"
        })))
    }
}
struct Catalog {
    items: Vec<Theme>,
    current: Value,
}
fn absent() -> RpcDispatchOutcome {
    RpcDispatchOutcome::bad_request("unknown theme; list installed themes first")
}
impl Catalog {
    fn new(prefs: &Entries) -> Self {
        let mut items = BUILTINS
            .iter()
            .map(|d| Theme {
                descriptor: d.clone(),
                definition: None,
            })
            .collect::<Vec<_>>();
        for (key, value) in prefs {
            if let Some(id) = key.strip_prefix(PREFIX).filter(|s| LOCAL_ID.is_match(s)) {
                if let Ok(def) = definition(value) {
                    items.push(Theme::imported(id, def))
                }
            }
        }
        let mut overrides = json!({});
        let id = prefs
            .get(ID)
            .and_then(Value::as_str)
            .filter(|s| valid_id(s));
        let mode = prefs
            .get(MODE)
            .and_then(Value::as_str)
            .filter(|s| valid_mode(s));
        if let Some(v) = id {
            overrides["id"] = json!(v)
        }
        if let Some(v) = mode {
            overrides["mode"] = json!(v)
        }
        let want = id.unwrap_or("claw");
        let selected = items.iter().find(|t| t.descriptor["id"] == want);
        let actual = selected.unwrap_or(&items[0]);
        let mode = mode.unwrap_or("system");
        let mut current = json!({"id":actual.descriptor["id"],"mode":mode,"scope":"profile","overrides":overrides});
        if selected.is_none() {
            current["requestedId"] = json!(want)
        }
        if actual.descriptor["modes"]
            .as_array()
            .is_some_and(|a| a.len() == 1)
        {
            current["effectiveMode"] = actual.descriptor["modes"][0].clone();
        } else if mode != "system" {
            current["effectiveMode"] = json!(mode)
        }
        Self { items, current }
    }
    fn get(&self, id: &str) -> Checked<&Theme> {
        self.items
            .iter()
            .find(|t| t.descriptor["id"] == id)
            .ok_or_else(absent)
    }
    fn reply(&self, inspect: Option<&str>, list: bool, saved: bool) -> Checked<Value> {
        let current = self.current["id"].as_str().ok_or_else(invalid)?;
        let selected = self.get(inspect.unwrap_or(current))?;
        let mut result = json!({"current":self.current,"theme":selected.descriptor});
        if let Some(def) = selected.definition.as_ref() {
            result["definition"] = def.clone();
        }
        if list {
            result["themes"] = json!(self.items.iter().map(|t| &t.descriptor).collect::<Vec<_>>());
        }
        if saved {
            result["application"] = json!("saved");
        }
        Ok(result)
    }
}
pub(super) enum Request {
    List,
    Read(Option<String>),
    Set(Entries),
    Import {
        id: String,
        def: Value,
        apply: bool,
        mode: Option<Value>,
    },
}
impl Request {
    pub(super) fn parse(method: &str, p: &Value) -> Checked<Self> {
        if p.to_string().len() > 32 * 1024 {
            return Err(invalid());
        }
        match method {
            "themes.list" => {
                only(p, &[])?;
                Ok(Self::List)
            }
            "themes.get" => {
                only(p, &["id"])?;
                let id = p
                    .get("id")
                    .map(|v| {
                        v.as_str()
                            .filter(|s| valid_id(s))
                            .map(str::to_owned)
                            .ok_or_else(invalid)
                    })
                    .transpose()?;
                Ok(Self::Read(id))
            }
            "themes.set" => {
                only(p, &["id", "mode", "appearance"])?;
                let mut updates = Entries::new();
                for (field, key) in [("id", ID), ("mode", MODE)] {
                    if let Some(v) = p.get(field) {
                        let mut v = v.clone();
                        normalize_pref(key, &mut v)?;
                        updates.insert(key.into(), v);
                    }
                }
                if updates.is_empty() {
                    return Err(invalid());
                }
                if let Some(appearance) = p.get("appearance") {
                    only(appearance, &["accent", "fontUi", "fontChat"])?;
                    for (field, v) in appearance.as_object().ok_or_else(invalid)? {
                        let key = format!("ui.{field}");
                        let mut value = v.clone();
                        normalize_pref(&key, &mut value)?;
                        updates.insert(key, value);
                    }
                }
                Ok(Self::Set(updates))
            }
            "themes.import" => {
                only(p, &["id", "definition", "apply", "mode"])?;
                let id = p["id"]
                    .as_str()
                    .filter(|v| LOCAL_ID.is_match(v))
                    .ok_or_else(invalid)?
                    .to_owned();
                let def = definition(&p["definition"])?;
                let apply = p
                    .get("apply")
                    .map(|v| v.as_bool().ok_or_else(invalid))
                    .transpose()?
                    .unwrap_or(false);
                let mode = p.get("mode").cloned();
                if mode.is_some() && (!apply || mode.as_ref().is_some_and(Value::is_null)) {
                    return Err(invalid());
                }
                Ok(Self::Import {
                    id,
                    def,
                    apply,
                    mode,
                })
            }
            _ => Err(invalid()),
        }
    }
    pub(super) fn run(self, prefs: &mut Entries, writer: bool) -> Checked<Value> {
        let catalog = Catalog::new(prefs);
        let mut inspection = None;
        let updates = match self {
            Self::List => return catalog.reply(None, true, false),
            Self::Read(id) => return catalog.reply(id.as_deref(), false, false),
            _ if !writer => {
                return Err(RpcDispatchOutcome::bad_request(
                    "theme changes require operator.write",
                ))
            }
            Self::Set(mut patch) => {
                let target = match patch.get(ID) {
                    Some(Value::Null) => "claw",
                    Some(id) => id.as_str().ok_or_else(invalid)?,
                    None => catalog.current["id"].as_str().ok_or_else(invalid)?,
                };
                if let Some(mode) = catalog
                    .get(target)?
                    .select_mode(patch.get(MODE), &catalog.current)?
                {
                    patch.insert(MODE.into(), mode);
                }
                patch
            }
            Self::Import {
                id,
                def,
                apply,
                mode,
            } => {
                let mut patch = Entries::new();
                let full = format!("user/{id}");
                if apply
                    || catalog
                        .current
                        .get("requestedId")
                        .unwrap_or(&catalog.current["id"])
                        == full.as_str()
                {
                    let theme = Theme::imported(&id, def.clone());
                    if let Some(mode) = theme.select_mode(mode.as_ref(), &catalog.current)? {
                        patch.insert(MODE.into(), mode);
                    }
                }
                if apply {
                    patch.insert(ID.into(), json!(full));
                }
                patch.insert(format!("{PREFIX}{id}"), def);
                inspection = Some(full);
                patch
            }
        };
        for (key, v) in updates {
            if v.is_null() {
                prefs.remove(&key);
            } else {
                prefs.insert(key, v);
            }
        }
        Catalog::new(prefs).reply(inspection.as_deref(), false, true)
    }
}

#[cfg(test)]
pub(super) fn sample() -> Value {
    let mut palette = json!({"font-sans":"\"UI Sans\", system-ui","font-mono":"'Mono', monospace"});
    for key in COLORS {
        palette[key] = json!("oklch(65% 0.08 300 / .95)");
    }
    json!({"name":"  Sky  ", "description":"  A local dark palette.  ", "dark":palette,
  "brandName":"  Night  ","mascot":"none","workingPhrases":[" Thinking ","Waiting"],
  "workingIndicator":"dots","brandIcon":"mark","avatarHat":"party","critters":["penguin"],"communityLinks":false,"lobsterdex":false})
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_palettes_accept_only_inert_tokens() {
        let mut cases = Vec::new();
        for (key, values, valid) in [
            (
                "accent",
                vec![
                    "#1C3456",
                    "#F00",
                    "#f00a",
                    "BLACK",
                    "transparent",
                    "white",
                    "rgb(10,20,30)",
                    "RGBA(100%, 50%, 1%, .9)",
                    "hsl(20deg 10% 35%)",
                    "lab(50% 0.1 0.2)",
                    "color(display-p3 0 .6 1 / 40%)",
                    "lch(30 0.12 80deg)",
                ],
                true,
            ),
            (
                "accent",
                vec![
                    "url(x)",
                    "var(--injected)",
                    "black;display:none",
                    "rgb(0,0,0);",
                    "white/*",
                    "letter",
                    " #12 ",
                    "hsl(0deg 3%)",
                    "calc(1 + 2)",
                    "@import",
                    "#12345",
                    "rgba(1, 2%, 3)",
                    "url(https://example.invalid/)",
                ],
                false,
            ),
            (
                "font-sans",
                vec![
                    "'Inter', system-ui",
                    "UI Sans, serif",
                    "-apple-system, BlinkMacSystemFont, sans-serif",
                    "\"Example, Demo\", ui-sans-serif",
                ],
                true,
            ),
            (
                "font-sans",
                vec![
                    "ui-serif, initial",
                    "Arial; color: red",
                    "var(--ui)",
                    "foo,,bar",
                    "\"Unbalanced",
                    "@font-face",
                    "url(./font.woff)",
                    "inherit",
                ],
                false,
            ),
        ] {
            for candidate in values {
                let mut input = sample();
                input["dark"][key] = json!(candidate);
                let result = definition(&input);
                assert_eq!(result.is_ok(), valid, "value {candidate}");
                cases.push(json!([key, candidate, result.is_ok()]));
            }
        }
        println!(
            "theme-palette-fixture:{}",
            json!({"input":sample(),"normalized":definition(&sample()).unwrap(),"cases":cases})
        );
    }

    #[test]
    fn typed_appearance_preferences_are_normalized_before_writing() {
        let mut samples = Vec::new();
        for (key, values) in [
            (
                "ui.theme",
                vec!["claw", "knot", "user/rose", "unknown", "/none"],
            ),
            (
                "ui.themeMode",
                vec!["light", "dark", "system", " Dark", "dawn"],
            ),
            ("ui.fontUi", TYPEFACES.to_vec()),
            (
                "ui.fontChat",
                vec!["geiST", "name; display:none", "system", "geist"],
            ),
            (
                "ui.accent",
                vec!["theme", "#00ABff", "#123", "#ABCDEF00", " var(--accent)"],
            ),
            (
                "ui.tabIcon",
                vec![
                    "default",
                    "agent",
                    "agent:circle",
                    "agent:rounded",
                    "lobster:happy",
                    "lobster:cool-1",
                    "lobster:Bad",
                    "lobster:../../x",
                    "lobster:",
                    "javascript:void(0)",
                ],
            ),
        ] {
            for raw in values {
                let mut value = json!(raw);
                let result = normalize_pref(key, &mut value).ok().map(|_| value);
                samples.push(json!([key, raw, result]));
            }
            let mut clear = Value::Null;
            assert!(normalize_pref(key, &mut clear).is_ok());
        }
        println!("theme-preferences-fixture:{}", json!(samples));
    }

    #[test]
    fn invalid_metadata_and_unsupported_ids_are_not_rendered() {
        for (key, value) in [
            ("name", json!("")),
            ("description", json!("  ")),
            ("brandName", json!("a\u{202e}bc")),
            ("workingPhrases", json!(["x", " x "])),
            ("critters", json!(["penguin", "penguin"])),
            ("lobsterdex", json!("false")),
            ("brandIcon", json!("https://example.invalid/brand.svg")),
            ("extra", json!(1)),
            ("light", json!({})),
            ("dark", json!(null)),
            ("avatarHat", json!("none")),
        ] {
            let mut entry = sample();
            entry[key] = value;
            assert!(definition(&entry).is_err(), "{key}");
        }
        let mut ids = Vec::new();
        for candidate in [
            "claw",
            "rose",
            "user/night",
            "@scope/pkg/storm",
            "org/nested/id",
            "user/org/night",
            "/night",
            "user/NIGHT",
            "user/../night",
            "user/",
            "/",
            "night",
            "../test",
            "//id",
            "my-org/1-dark_2",
        ] {
            ids.push(json!([candidate, valid_id(candidate)]));
        }
        println!("theme-ids-fixture:{}", json!(ids));
    }
}
