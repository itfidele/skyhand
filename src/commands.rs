//! Understanding typed commands: the local phrase rules, key chords and the
//! checks every action must pass before it runs.

use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

pub const MAX_STEPS: usize = 8;
pub const MAX_TEXT: usize = 5000;
pub const RANGE: f64 = 1000.0;
pub const MAX_SCROLL: i64 = 3000;
pub const SCROLL_STEP: i64 = 600;
pub const SMALL_SCROLL: i64 = 200;
pub const FOLLOW_UP_WINDOW: Duration = Duration::from_millis(15000);

pub const ACTIONS: &[&str] = &[
    "open", "move", "click", "double_click", "right_click", "scroll", "press", "type", "label",
    "box", "line", "copy_region", "record", "wait",
];

pub const FOLDERS: &[&str] = &["desktop", "downloads", "documents", "pictures", "videos"];

/// Short program name → (macOS app, other systems' launcher).
pub const PROGRAMS: &[(&str, &str, &str)] = &[
    ("calendar", "Calendar", "outlookcal:"),
    ("mail", "Mail", "mailto:"),
    ("calculator", "Calculator", "calc.exe"),
    ("notes", "Notes", "notepad.exe"),
    ("files", "Finder", "explorer.exe"),
    ("browser", "Safari", "https://www.google.com"),
    ("settings", "System Settings", "ms-settings:"),
    ("music", "Music", "spotify:"),
    ("camera", "Photo Booth", "microsoft.windows.camera:"),
    ("spotify", "Spotify", "spotify:"),
    ("chrome", "Google Chrome", "chrome.exe"),
    ("slack", "Slack", "slack:"),
    ("textedit", "TextEdit", "notepad.exe"),
    ("notepad", "TextEdit", "notepad.exe"),
];

const APP_ALIASES: &[(&str, &str)] = &[
    ("safari", "browser"),
    ("web browser", "browser"),
    ("default browser", "browser"),
    ("google chrome", "chrome"),
    ("microsoft edge", "edge"),
    ("microsoft word", "word"),
    ("microsoft excel", "excel"),
    ("microsoft teams", "teams"),
    ("visual studio code", "vscode"),
    ("vs code", "vscode"),
    ("finder", "files"),
    ("file explorer", "files"),
    ("system settings", "settings"),
    ("system preferences", "settings"),
    ("photo booth", "camera"),
    ("apple music", "music"),
];

const KEY_ALIASES: &[(&str, &str)] = &[
    ("control", "ctrl"), ("ctl", "ctrl"), ("cmd", "primary"), ("command", "primary"),
    ("win", "meta"), ("windows", "meta"), ("super", "meta"), ("os", "meta"), ("gui", "meta"),
    ("option", "alt"), ("opt", "alt"), ("return", "enter"), ("cr", "enter"), ("esc", "escape"),
    ("del", "delete"), ("bs", "backspace"), ("spacebar", "space"), ("space bar", "space"),
    ("arrowup", "up"), ("arrow_up", "up"), ("arrow up", "up"),
    ("arrowdown", "down"), ("arrow_down", "down"), ("arrow down", "down"),
    ("arrowleft", "left"), ("arrow_left", "left"), ("arrow left", "left"),
    ("arrowright", "right"), ("arrow_right", "right"), ("arrow right", "right"),
    ("pgup", "pageup"), ("page_up", "pageup"), ("page up", "pageup"), ("prior", "pageup"),
    ("pgdn", "pagedown"), ("page_down", "pagedown"), ("page down", "pagedown"), ("next", "pagedown"),
    ("equal", "="), ("equals", "="), ("minus", "-"), ("dash", "-"), ("hyphen", "-"),
    ("comma", ","), ("period", "."), ("dot", "."), ("slash", "/"), ("forwardslash", "/"),
    ("bracketleft", "["), ("leftbracket", "["), ("bracketright", "]"), ("rightbracket", "]"),
];

/// Phrase → chord, same on every system.
const KEYS: &[(&str, &str)] = &[
    ("new tab", "primary+t"),
    ("open a new tab", "primary+t"),
    ("open new tab", "primary+t"),
    ("next tab", "ctrl+tab"),
    ("previous tab", "ctrl+shift+tab"),
    ("last tab", "primary+9"),
    ("reopen closed tab", "primary+shift+t"),
    ("reopen the last tab", "primary+shift+t"),
    ("address bar", "primary+l"),
    ("select the address bar", "primary+l"),
    ("focus the address bar", "primary+l"),
    ("find on page", "primary+f"),
    ("find on this page", "primary+f"),
    ("zoom in", "primary+="),
    ("zoom out", "primary+-"),
    ("reset zoom", "primary+0"),
    ("actual size", "primary+0"),
    ("page down", "pagedown"),
    ("page up", "pageup"),
    ("select all", "primary+a"),
    ("copy selection", "primary+c"),
    ("copy the selection", "primary+c"),
    ("copy selected text", "primary+c"),
    ("bold the selection", "primary+b"),
    ("bold selected text", "primary+b"),
    ("italicize the selection", "primary+i"),
    ("italicize selected text", "primary+i"),
    ("underline the selection", "primary+u"),
    ("underline selected text", "primary+u"),
];

/// Phrase → (mac chord, other systems' chord).
const NAVIGATION: &[(&str, &str, &str)] = &[
    ("go back", "primary+[", "alt+left"),
    ("go forward", "primary+]", "alt+right"),
    ("switch apps", "primary+tab", "alt+tab"),
    ("scroll to the top", "primary+up", "ctrl+home"),
    ("scroll to the bottom", "primary+down", "ctrl+end"),
    ("start of line", "primary+left", "home"),
    ("end of line", "primary+right", "end"),
    ("select to the start of the line", "primary+shift+left", "shift+home"),
    ("select to the end of the line", "primary+shift+right", "shift+end"),
    ("select previous word", "alt+shift+left", "ctrl+shift+left"),
    ("select next word", "alt+shift+right", "ctrl+shift+right"),
];

/// One desktop action. Positions use 0..1000 on each axis.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    pub action: String,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub w: Option<f64>,
    pub h: Option<f64>,
    pub text: Option<String>,
    pub dy: Option<i64>,
    pub seconds: Option<i64>,
    /// Workflow input that fills `text` when the workflow runs.
    pub field: Option<String>,
    /// The AI flagged this step as risky: ask first.
    pub sensitive: bool,
}

impl Step {
    pub fn new(action: &str) -> Self {
        Step { action: action.into(), ..Default::default() }
    }
    pub fn with_text(action: &str, text: &str) -> Self {
        Step { action: action.into(), text: Some(text.into()), ..Default::default() }
    }
    fn scroll(dy: i64) -> Self {
        Step { action: "scroll".into(), dy: Some(dy), ..Default::default() }
    }
    fn press(chord: &str) -> Self {
        Step::with_text("press", chord)
    }

    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("action".into(), json!(self.action));
        for (k, v) in [("x", self.x), ("y", self.y), ("w", self.w), ("h", self.h)] {
            if let Some(v) = v {
                m.insert(k.into(), number(v));
            }
        }
        if let Some(t) = &self.text {
            m.insert("text".into(), json!(t));
        }
        if let Some(d) = self.dy {
            m.insert("dy".into(), json!(d));
        }
        if let Some(s) = self.seconds {
            m.insert("seconds".into(), json!(s));
        }
        if self.sensitive {
            m.insert("sensitive".into(), json!(true));
        }
        Value::Object(m)
    }

    /// Read a step the model sent. Wrong types are kept as "invalid" so the
    /// checks reject them with the same messages as missing values.
    pub fn from_json(v: &Value) -> Result<Self, String> {
        let o = v.as_object().ok_or("Unsupported action")?;
        let action = o.get("action").and_then(Value::as_str).ok_or("Unsupported action")?;
        let num = |k: &str| -> Result<Option<f64>, String> {
            match o.get(k) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::Number(n)) => Ok(n.as_f64()),
                Some(_) => Ok(Some(f64::NAN)),
            }
        };
        let int = |k: &str| -> Option<i64> {
            match o.get(k) {
                Some(Value::Number(n)) => n
                    .as_i64()
                    .or_else(|| n.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 1e15).map(|f| f as i64)),
                _ => None,
            }
        };
        let text = match o.get("text") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(_) => Some(String::new()),
        };
        Ok(Step {
            action: action.into(),
            x: num("x")?,
            y: num("y")?,
            w: num("w")?,
            h: num("h")?,
            text,
            dy: int("dy"),
            seconds: int("seconds"),
            field: None,
            sensitive: o.get("sensitive").and_then(Value::as_bool).unwrap_or(false),
        })
    }

    /// A short plain description for status lines and approvals.
    pub fn describe(&self) -> String {
        let at = match (self.x, self.y) {
            (Some(x), Some(y)) => format!(" at {},{}", fmt(x), fmt(y)),
            _ => String::new(),
        };
        let size = match (self.w, self.h) {
            (Some(w), Some(h)) => format!(" size {}×{}", fmt(w), fmt(h)),
            _ => String::new(),
        };
        let text = self.text.as_deref().map(|t| format!(" “{}”", short(t, 60))).unwrap_or_default();
        match self.action.as_str() {
            "scroll" => format!("scroll {}{}", self.dy.unwrap_or(0), at),
            "record" => format!("record {} s", self.seconds.unwrap_or(0)),
            a => format!("{}{}{}{}", a.replace('_', " "), text, at, size),
        }
    }
}

fn number(v: f64) -> Value {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        json!(v as i64)
    } else {
        json!(v)
    }
}

fn fmt(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{}", v as i64)
    } else {
        format!("{:.1}", v)
    }
}

fn short(t: &str, n: usize) -> String {
    let mut s: String = t.chars().take(n).collect();
    if t.chars().count() > n {
        s.push('…');
    }
    s
}

fn re(p: &str) -> Regex {
    Regex::new(p).expect("valid pattern")
}

static WS: LazyLock<Regex> = LazyLock::new(|| re(r"\s+"));

pub fn app_names() -> Vec<&'static str> {
    PROGRAMS.iter().map(|p| p.0).chain(FOLDERS.iter().copied()).collect()
}

pub fn program(name: &str) -> Option<&'static (&'static str, &'static str, &'static str)> {
    PROGRAMS.iter().find(|p| p.0 == name)
}

/// "Chrome", "Google Chrome.app" and "Safari" all mean listed programs.
pub fn app_name(text: &str) -> String {
    let name = WS.replace_all(&text.trim().to_lowercase(), " ").to_string();
    let name = name.strip_suffix(".app").map(str::to_string).unwrap_or(name);
    APP_ALIASES
        .iter()
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
        .unwrap_or(name)
}

const CHORD: &str = r"(?:(?:primary|ctrl|alt|shift|meta)\s*\+\s*){0,4}(?:[a-z0-9,./=\[\]-]|space|enter|tab|escape|backspace|delete|home|end|left|right|up|down|pageup|pagedown)";
static CHORD_ONLY: LazyLock<Regex> = LazyLock::new(|| re(&format!("(?i)^{CHORD}$")));

pub fn is_chord(s: &str) -> bool {
    CHORD_ONLY.is_match(s)
}

/// Map key spellings onto the canonical chord. Empty parts stay so that
/// "+delete" or "ctrl++a" are rejected instead of silently fixed.
pub fn normalize_shortcut(value: &str) -> String {
    static PLUS: LazyLock<Regex> = LazyLock::new(|| re(r"\s*\+\s*"));
    let lower = value.to_lowercase();
    let spaced = WS.replace_all(&lower, " ");
    let joined = PLUS.replace_all(spaced.trim(), "+");
    joined
        .split('+')
        .map(|p| KEY_ALIASES.iter().find(|(k, _)| *k == p).map(|(_, v)| *v).unwrap_or(p))
        .collect::<Vec<_>>()
        .join("+")
}

pub fn without_command_prefix(input: &str) -> String {
    static A: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(?:hey,?\s+)?(?:open\s*sky|sky\s*hand),?\s+"));
    static B: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(?:please,?\s+)?(?:can|could)\s+you\s+"));
    static C: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^please,?\s+"));
    let s = A.replace(input, "");
    let s = B.replace(&s, "");
    C.replace(&s, "").to_string()
}

/// The lower-case spoken form of a request with polite words removed.
pub fn spoken(input: &str) -> String {
    static END: LazyLock<Regex> = LazyLock::new(|| re(r"[.!?]+$"));
    static PLEASE: LazyLock<Regex> = LazyLock::new(|| re(r",? please$"));
    let lower = input.trim().to_lowercase();
    let t = END.replace(&lower, "");
    let t = WS.replace_all(t.trim(), " ").to_string();
    PLEASE.replace(&without_command_prefix(&t), "").to_string()
}

pub fn chinese_commands(language: &str) -> bool {
    matches!(language, "auto" | "zh" | "zh-Hans" | "zh-Hant")
}

/// Fixed phrases for tabs, navigation, scrolling and clicks.
pub fn shortcut(text: &str, platform: &str) -> Option<Step> {
    if let Some((_, mac, other)) = NAVIGATION.iter().find(|n| n.0 == text) {
        return Some(Step::press(if platform == "darwin" { mac } else { other }));
    }
    if let Some((_, k)) = KEYS.iter().find(|k| k.0 == text) {
        return Some(Step::press(k));
    }
    static RELATIVE: LazyLock<Regex> =
        LazyLock::new(|| re(r"^(?:go|switch) to (?:the )?((?:next|previous|last) tab)$"));
    if let Some(c) = RELATIVE.captures(text) {
        let k = KEYS.iter().find(|k| k.0 == &c[1]).map(|k| k.1)?;
        return Some(Step::press(k));
    }
    static TAB: LazyLock<Regex> = LazyLock::new(|| re(r"^(?:go to |switch to )?tab ([1-9])$"));
    if let Some(c) = TAB.captures(text) {
        return Some(Step::press(&format!("primary+{}", &c[1])));
    }
    static ARROW: LazyLock<Regex> =
        LazyLock::new(|| re(r"^press (?:the )?(left|right|up|down) arrow(?: key)?$"));
    if let Some(c) = ARROW.captures(text) {
        return Some(Step::press(&c[1]));
    }
    static SCROLL: LazyLock<Regex> = LazyLock::new(|| {
        re(r"^scroll (up|down)(?: (a (?:little(?: bit)?|bit)(?: more)?|more|again|\d+))?$")
    });
    if let Some(c) = SCROLL.captures(text) {
        let amount = c.get(2).map(|m| m.as_str());
        let dy = match amount {
            Some(a) if a.starts_with("a ") => SMALL_SCROLL,
            None | Some("more") | Some("again") => SCROLL_STEP,
            Some(n) => n.parse::<i64>().unwrap_or(i64::MAX),
        };
        return Some(Step::scroll(if &c[1] == "up" { -dy } else { dy }));
    }
    static CLICKS: LazyLock<Regex> = LazyLock::new(|| re(r"^(?:right|double)[ -]click$"));
    if CLICKS.is_match(text) {
        return Some(Step::new(if text.starts_with("right") { "right_click" } else { "double_click" }));
    }
    static SHOT: LazyLock<Regex> = LazyLock::new(|| re(r"^(?:take a |copy a )?screenshot$"));
    if SHOT.is_match(text) {
        return Some(Step {
            action: "copy_region".into(),
            x: Some(0.0),
            y: Some(0.0),
            w: Some(RANGE),
            h: Some(RANGE),
            ..Default::default()
        });
    }
    None
}

// ---- Phrasebook: scroll and opening two programs in many languages ----

const WHISPER_CODES: &str = "af am ar as az ba be bg bn bo br bs ca cs cy da de el en es et eu fa fi fr gl \
gu ha haw he hi hr ht hu hy id is it ja jw ka kk km kn ko la lb ln lo lt lv \
mg mi mk ml mn mr ms mt my ne nl nn no oc pa pl ps pt ro ru sa sd si sk sl \
sn so sq sr su sv sw ta te tg th tk tl tr tt uk ur uz vi yi yo zh fo";
const OTHER_CODES: &str = "ab ace ak ast awa az-Arab bal ban bem bho bm brx ckb co cv \
doi dyo dv dz ee eo ff fil fon fy ga gd gom gsw hil hmn ig ilo jv kab kam kg \
ki kok kr ks ku ky lg lu lua luo mai mni mos nd nds new nso ny om or os pcm \
raj rn rw sat sc scn se sg ss st syr ti tn ts ug ve wal wo xh yue za zgh zu \
zh-Hans zh-Hant pt-BR pt-PT sr-Latn pa-Arab nb";

static SUPPORTED: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    let mut s: HashSet<&str> = WHISPER_CODES.split_whitespace().chain(OTHER_CODES.split_whitespace()).collect();
    for c in ["tl", "jw", "no"] {
        s.remove(c);
    }
    s
});

pub fn language_code(value: &str) -> String {
    if SUPPORTED.contains(value) { value.to_string() } else { "auto".into() }
}

static PHRASES: LazyLock<Map<String, Value>> = LazyLock::new(|| {
    serde_json::from_str::<Value>(include_str!("phrases.json"))
        .ok()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
});

fn phrase_id(id: &str) -> Option<String> {
    if PHRASES.contains_key(id) {
        return Some(id.into());
    }
    match id {
        "zh-Hans" => Some("zh".into()),
        "pt-PT" => Some("pt".into()),
        _ => None,
    }
}

fn shortcut_language(id: &str) -> Option<String> {
    if id == "zh-Hant" { Some("zh".into()) } else { phrase_id(id) }
}

fn normalize_phrase(text: &str) -> String {
    static MARKS: LazyLock<Regex> = LazyLock::new(|| re(r"[\x{064B}-\x{0652}\x{0640}]"));
    static END: LazyLock<Regex> = LazyLock::new(|| re(r"[。.!！?？؟۔।።]+$"));
    let t = text.to_lowercase().replace('’', "'");
    let t = MARKS.replace_all(&t, "");
    let t = WS.replace_all(&t, " ");
    let t = END.replace(t.trim_end(), "");
    t.trim().to_string()
}

struct Phrase {
    command: &'static str,
    languages: HashSet<String>,
}

static QUICK: LazyLock<HashMap<String, Phrase>> = LazyLock::new(|| {
    let mut map: HashMap<String, Phrase> = HashMap::new();
    for (code, row) in PHRASES.iter() {
        for command in ["up", "down", "calculator", "browser"] {
            let texts: Vec<String> = match row.get(command) {
                Some(Value::String(s)) => vec![s.clone()],
                Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(String::from)).collect(),
                _ => vec![],
            };
            for text in texts {
                let key = normalize_phrase(&text);
                let entry = map.entry(key).or_insert(Phrase { command, languages: HashSet::new() });
                if entry.command != command {
                    continue; // a conflicting phrase keeps its first meaning
                }
                if let Some(l) = shortcut_language(code) {
                    entry.languages.insert(l);
                }
            }
        }
    }
    map
});

pub fn quick_command(text: &str, language: &str) -> Option<Step> {
    let hit = QUICK.get(&normalize_phrase(text))?;
    let id = language_code(language);
    if id != "auto" {
        let lang = shortcut_language(&id);
        let ok = lang.map(|l| hit.languages.contains(&l)).unwrap_or(false) || hit.languages.contains("en");
        if !ok {
            return None;
        }
    }
    Some(match hit.command {
        "up" => Step::scroll(-SCROLL_STEP),
        "down" => Step::scroll(SCROLL_STEP),
        c => Step::with_text("open", c),
    })
}

/// Commands that run on this computer without asking an AI.
pub fn local(input: &str, language: &str, platform: &str) -> Option<Step> {
    static TYPED: LazyLock<Regex> = LazyLock::new(|| re(r"(?is)^type (.+)$"));
    if let Some(c) = TYPED.captures(input.trim_start()) {
        if !c[1].trim().is_empty() {
            return Some(Step::with_text("type", &c[1]));
        }
    }
    static LABEL: LazyLock<Regex> = LazyLock::new(|| re(r"(?is)^label (.+)$"));
    if let Some(c) = LABEL.captures(input.trim()) {
        return Some(Step { x: Some(500.0), y: Some(400.0), ..Step::with_text("label", &c[1]) });
    }
    if chinese_commands(language) {
        static CHROME: LazyLock<Regex> =
            LazyLock::new(|| re(r"(?i)^(?:打开|打開|开启|開啟) *(?:Google +)?Chrome[。！.!]?$"));
        if CHROME.is_match(input.trim()) {
            return Some(Step::with_text("open", "chrome"));
        }
        static ARROW: LazyLock<Regex> = LazyLock::new(|| re(r"^按下?向([左右上下])[键鍵][。！.!]?$"));
        if let Some(c) = ARROW.captures(input.trim()) {
            let dir = match &c[1] {
                "左" => "left",
                "右" => "right",
                "上" => "up",
                _ => "down",
            };
            return Some(Step::press(dir));
        }
    }
    let text = spoken(input);
    static OPEN: LazyLock<Regex> =
        LazyLock::new(|| re(r"^open (?:up )?(?:(?:my|the) )?([a-z ]+?)(?: (app|folder))?$"));
    if let Some(c) = OPEN.captures(&text) {
        let name = app_name(&c[1]);
        let kind = c.get(2).map(|m| m.as_str());
        if (kind != Some("app") && FOLDERS.contains(&name.as_str()))
            || (kind != Some("folder") && program(&name).is_some())
        {
            return Some(Step::with_text("open", &name));
        }
    }
    if let Some(s) = shortcut(&text, platform) {
        return Some(s);
    }
    static KEY: LazyLock<Regex> = LazyLock::new(|| re(r"(?is)^press (.+)$"));
    let spaced = WS.replace_all(input.trim(), " ").to_string();
    for candidate in [input.trim().to_string(), without_command_prefix(&spaced), text.clone()] {
        if let Some(c) = KEY.captures(&candidate) {
            let chord = normalize_shortcut(&c[1]);
            if is_chord(&chord) {
                return Some(Step::press(&chord));
            }
        }
    }
    if text == "click" {
        return Some(Step::new("click"));
    }
    static RECORD: LazyLock<Regex> = LazyLock::new(|| re(r"^record (\d+)(?: seconds?)?$"));
    if let Some(c) = RECORD.captures(&text) {
        return Some(Step { seconds: Some(c[1].parse().unwrap_or(i64::MAX)), ..Step::new("record") });
    }
    quick_command(input, language)
}

/// Remembers the last local scroll so "a little more" can follow it.
#[derive(Default)]
pub struct LocalCommands {
    previous: Option<(Instant, i64)>,
}

impl LocalCommands {
    pub fn reset(&mut self) {
        self.previous = None;
    }
    pub fn matches(&mut self, input: &str, language: &str, platform: &str) -> Option<Step> {
        let previous = self.previous.take();
        if let Some((at, direction)) = previous {
            static MORE: LazyLock<Regex> =
                LazyLock::new(|| re(r"^(?:a little more|a bit more|scroll a little more)$"));
            static MORE_ZH: LazyLock<Regex> =
                LazyLock::new(|| re(r"^(?:再滚动一点|再滾動一點|再捲動一點)[。！？.!?]?$"));
            if at.elapsed() < FOLLOW_UP_WINDOW
                && (MORE.is_match(&spoken(input))
                    || (chinese_commands(language) && MORE_ZH.is_match(input.trim())))
            {
                return Some(Step::scroll(direction * SMALL_SCROLL));
            }
        }
        local(input, language, platform)
    }
    pub fn completed(&mut self, step: &Step) {
        if step.action == "scroll" {
            if let Some(dy) = step.dy.filter(|d| *d != 0) {
                self.previous = Some((Instant::now(), dy.signum()));
            }
        }
    }
}

fn finite_in_range(v: Option<f64>) -> bool {
    matches!(v, Some(n) if n.is_finite() && (0.0..=RANGE).contains(&n))
}

/// Check every step before anything runs. Names and chords are normalized.
pub fn validate(steps: &mut [Step]) -> Result<(), String> {
    if steps.is_empty() || steps.len() > MAX_STEPS {
        return Err(format!("Expected 1–{MAX_STEPS} actions"));
    }
    for s in steps.iter_mut() {
        if !ACTIONS.contains(&s.action.as_str()) {
            return Err("Unsupported action".into());
        }
        let a = s.action.clone();
        if ["open", "type", "press", "label"].contains(&a.as_str()) {
            match &s.text {
                Some(t) if !t.is_empty() && t.encode_utf16().count() <= MAX_TEXT => {}
                _ => return Err("Invalid text".into()),
            }
        }
        if a == "open" {
            let name = app_name(s.text.as_deref().unwrap_or(""));
            if !app_names().contains(&name.as_str()) {
                return Err("Unsupported app".into());
            }
            s.text = Some(name);
        }
        if a == "press" {
            let chord = normalize_shortcut(s.text.as_deref().unwrap_or(""));
            if !is_chord(&chord) {
                return Err("Unsupported shortcut".into());
            }
            s.text = Some(chord);
        }
        if a == "scroll" && !matches!(s.dy, Some(d) if d.abs() <= MAX_SCROLL) {
            return Err("Invalid scroll amount".into());
        }
        if a == "record" && !matches!(s.seconds, Some(n) if (1..=15).contains(&n)) {
            return Err("Record 1–15 seconds".into());
        }
        if ["move", "label", "line", "box", "copy_region"].contains(&a.as_str()) || s.x.is_some() || s.y.is_some() {
            if !(finite_in_range(s.x) && finite_in_range(s.y)) {
                return Err("Invalid position".into());
            }
        }
        if ["box", "line", "copy_region"].contains(&a.as_str()) {
            let ok = matches!((s.w, s.h), (Some(w), Some(h)) if w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0);
            if !ok || s.x.unwrap() + s.w.unwrap() > RANGE || s.y.unwrap() + s.h.unwrap() > RANGE {
                return Err("Invalid region".into());
            }
        }
    }
    Ok(())
}

/// The single "desktop" tool offered to AI models.
pub fn tool() -> Value {
    let number = json!({ "type": "number", "minimum": 0, "maximum": 1000 });
    json!({
        "type": "function",
        "function": {
            "name": "desktop",
            "description": format!("Perform 1–{MAX_STEPS} ordered actions per call, including waits. All positions and dimensions use 0 to 1000 on each axis. Inspect the new screen before the next batch."),
            "parameters": {
                "type": "object",
                "required": ["intent", "steps"],
                "properties": {
                    "intent": { "type": "string", "description": "One short sentence: what this batch does and why, e.g. \"Open Safari and search for flights\"." },
                    "steps": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": MAX_STEPS,
                        "items": {
                            "type": "object",
                            "required": ["action"],
                            "properties": {
                                "action": { "type": "string", "enum": ACTIONS },
                                "x": number, "y": number, "w": number, "h": number,
                                "text": { "type": "string", "description": format!("Literal typing, label, shortcut or app name: {}", app_names().join(", ")) },
                                "dy": { "type": "integer", "description": "Scroll amount. Positive down." },
                                "seconds": { "type": "number", "description": "Recording length, 1–15 seconds" },
                                "sensitive": { "type": "boolean", "description": "true if this step deletes, sends, buys, pays, publishes, submits, signs out, changes security or privacy settings, or can't be undone. The user is asked first." }
                            }
                        }
                    }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn l(s: &str) -> Option<Step> {
        local(s, "auto", "darwin")
    }
    #[test]
    fn rules() {
        assert_eq!(l("Open up Safari").unwrap().text.as_deref(), Some("browser"));
        assert_eq!(l("open my pictures folder").unwrap().text.as_deref(), Some("pictures"));
        assert!(l("open the pictures app").is_none());
        assert_eq!(l("Hey Opensky, scroll down a little.").unwrap().dy, Some(200));
        assert_eq!(l("Hey Skyhand, scroll up a bit").unwrap().dy, Some(-200));
        assert_eq!(l("scroll up").unwrap().dy, Some(-600));
        assert_eq!(l("press Cmd + Shift + T").unwrap().text.as_deref(), Some("primary+shift+t"));
        assert!(l("press ctrl++a").is_none());
        assert_eq!(l("go back").unwrap().text.as_deref(), Some("primary+["));
        assert_eq!(l("type Hello World").unwrap().text.as_deref(), Some("Hello World"));
        assert_eq!(l("record 3 seconds").unwrap().seconds, Some(3));
        assert_eq!(l("screenshot").unwrap().action, "copy_region");
        assert_eq!(l("Scroll down").unwrap().dy, Some(600));
        assert_eq!(l("Scroll up.").unwrap().dy, Some(-600));
        let mut steps = vec![Step { dy: Some(4000), ..Step::new("scroll") }];
        assert_eq!(validate(&mut steps).unwrap_err(), "Invalid scroll amount");
    }
}
