//! Which steps wait for the user. Ordinary clicks and keys run. A step waits if
//! it may send, delete, pay, install or share something, or give an app more
//! access, and also if Skyhand cannot tell what it does. The words come from the
//! screen, so this is a guard against mistakes, not proof that a step is safe.
use crate::{Element, Observation};

/// Names of controls that do something hard to undo or visible to others. All
/// lists here hold words and phrases as `plain` writes them, separated by `|`.
const COMMITS: &[&str] = &[
    // Send and share
    "send|resend|post|repost|tweet|submit|publish|reply|comment|invite|rsvp|share|sharing",
    "upload|make public|call|dial",
    // Delete
    "delete|trash|bin|remove|erase|wipe|discard|dont save|clear|empty|reset|overwrite",
    "replace|leave|deactivate|close account|restart|shut down",
    // Pay
    "pay|payment|buy|purchase|order|checkout|check out|donate|bid|reserve|book now",
    "subscribe|unsubscribe|subscription|membership|renew|upgrade|trial|transfer|withdraw",
    // Install
    "install|uninstall|update|download|run|execute|open anyway",
    // Agree, or give access
    "sign|log in|login|log out|logout|confirm|continue|agree|accept|approve|allow|grant",
    "permission|permissions|access|accessibility|authorize|authorise|revoke|trust|unlock",
    "enable|disable|security|privacy",
    // French
    "envoyer|publier|partager|repondre|soumettre|supprimer|effacer|payer|acheter",
    "commander|sabonner|installer|telecharger|confirmer|valider|accepter|autoriser",
    // Spanish and Portuguese
    "enviar|publicar|compartir|compartilhar|partilhar|responder|eliminar|borrar|excluir",
    "apagar|pagar|comprar|suscribirse|instalar|descargar|baixar|confirmar|aceptar|aceitar",
    "permitir",
    // German
    "senden|absenden|veroffentlichen|teilen|antworten|loschen|entfernen|zahlen|bezahlen",
    "kaufen|bestellen|abonnieren|installieren|herunterladen|bestatigen|akzeptieren",
    "erlauben|zulassen",
    // Italian
    "invia|inviare|pubblica|condividi|rispondi|elimina|cancella|paga|acquista|compra",
    "ordina|installa|scarica|conferma|accetta|consenti",
    // Dutch
    "verzenden|versturen|verstuur|plaatsen|delen|beantwoorden|verwijderen|betalen|kopen",
    "installeren|downloaden|bevestigen|accepteren|toestaan",
];
/// Names that mean whatever the window asks.
const ANSWERS: &[&str] = &[
    "ok|okay|yes|sure|done|proceed|finish|apply|move|save|got it|i understand|turn on",
    "turn off|oui|si|sim|ja",
];
/// Windows in which any control may complete a payment.
const PAYING: &[&str] = &["checkout|payment|purchase|confirm|place your order"];
/// Pages of the system settings that decide what apps and people may do.
const ACCESS: &[&str] = &[
    "privacy|security|accessibility|sharing|recording|monitoring|access|automation|camera",
    "microphone|location|passwords|users|accounts",
];
/// Fields for details that Skyhand should not fill in without asking.
const PRIVATE: &[&str] = &[
    "card|cvv|cvc|iban|security code|account number|routing number|sort code|ssn",
    "social security|passport|tax id|pin|otp|verification code",
];
const SEARCH: &[&str] =
    &["search|find|url|rechercher|recherche|buscar|pesquisar|suche|suchen|cerca|zoeken"];
/// Fields in which Enter sends what is in them.
const MESSAGE: &[&str] = &[
    "message|chat|reply|comment|prompt|ask|post|tweet|send|write|whats happening",
    "whats on your mind|email|e mail|phone",
];
const CHATS: &[&str] = &[
    "messages|slack|discord|whatsapp|whats app|telegram|signal|teams|messenger|we chat",
    "wechat|skype|zoom|chat|chatgpt|chat gpt|claude|gemini|perplexity",
];
/// Apps in which Enter starts a new line.
const EDITORS: &[&str] = &[
    "textedit|text edit|notes|pages|word|winword|soffice|libreoffice|notepad|text editor",
    "gedit",
];
/// Any other shortcut waits, because apps use them to send and delete too.
const SHORTCUTS: &[&str] = &[
    "escape|tab|shift+tab|up|down|left|right|shift+up|shift+down|shift+left|shift+right",
    "home|end|pageup|pagedown|ctrl+a|ctrl+l|ctrl+tab|ctrl+shift+tab|primary+tab",
    "primary+shift+tab|primary+a|primary+b|primary+c|primary+f|primary+g|primary+i",
    "primary+l|primary+n|primary+o|primary+r|primary+s|primary+t|primary+u|primary+v",
    "primary+z|primary+shift+z|primary+up|primary+down|primary+home|primary+end|alt+left",
    "alt+right|primary+leftbracket|primary+rightbracket",
];

/// Lowercase words between single spaces, without accents. It starts and ends
/// with a space. Invisible characters cannot split or hide a word.
fn plain(text: &str) -> String {
    let mut out = String::from(" ");
    let mut lower = false;
    for c in text.chars().filter(|c| !invisible(*c)) {
        if !c.is_alphanumeric() {
            lower = false;
            if !out.ends_with(' ') {
                out.push(' ');
            }
            continue;
        }
        // Some pages expose names from their code, such as “sendMessage”.
        if c.is_uppercase() && lower {
            out.push(' ');
        }
        lower = c.is_lowercase();
        out.extend(c.to_lowercase().map(|c| match c {
            'à'..='å' => 'a',
            'ç' => 'c',
            'è'..='ë' => 'e',
            'ì'..='ï' => 'i',
            'ñ' => 'n',
            'ò'..='ö' | 'ø' => 'o',
            'ù'..='ü' => 'u',
            _ => c,
        }));
    }
    if !out.ends_with(' ') {
        out.push(' ');
    }
    out
}
fn invisible(c: char) -> bool {
    matches!(c, '\'' | '’' | '\u{ad}' | '\u{300}'..='\u{36f}' | '\u{200b}'..='\u{200f}'
        | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}
fn each(list: &[&'static str]) -> impl Iterator<Item = &'static str> {
    list.iter().flat_map(|line| line.split('|'))
}
/// Whether `text`, from `plain`, has one of these words or phrases.
fn has(text: &str, list: &[&'static str]) -> bool {
    let space = |i: usize| text.as_bytes().get(i) == Some(&b' ');
    each(list).any(|w| {
        text.match_indices(w)
            .any(|(i, _)| i > 0 && space(i - 1) && space(i + w.len()))
    })
}
/// The label without the current value, which follows in brackets.
fn name(el: &Element) -> String {
    plain(el.label.split(" [").next().unwrap_or_default())
}
fn editable(el: &Element) -> bool {
    matches!(
        el.role.as_str(),
        "AXTextField" | "AXSearchField" | "AXTextArea" | "AXComboBox"
    )
}
fn prose(el: &Element) -> bool {
    let role = el.role.to_lowercase();
    !editable(el)
        && (el.label.contains('?')
            || ["text", "heading", "label", "static"]
                .iter()
                .any(|s| role.contains(s)))
}
/// Whether the name alone means that the control waits. Skyhand knows these
/// words in a few languages. It asks if it cannot read the script.
fn commits(label: &str) -> bool {
    let text = plain(label);
    has(&text, COMMITS)
        || text.trim() == "get"
        || label.chars().any(|c| c.is_alphabetic() && c > '\u{24f}' && !invisible(c))
        // An app store shows only the price on the button that buys.
        || (label.contains(['$', '€', '£', '¥', '₹']) && !label.chars().any(char::is_alphabetic))
}
/// Whether “OK” or “Yes” answers a question about something that waits.
fn answers(obs: &Observation, el: &Element) -> bool {
    each(ANSWERS).any(|answer| answer == name(el).trim())
        && (obs.partial
            || commits(&obs.title)
            || obs.elements.iter().any(|e| prose(e) && commits(&e.label)))
}
fn window(obs: &Observation) -> bool {
    let (app, title) = (plain(&obs.app), plain(&obs.title));
    has(&title, PAYING) || has(&app, &["installer"]) || (settings(&app) && has(&title, ACCESS))
}
fn settings(app: &str) -> bool {
    has(
        app,
        &[
            "system settings",
            "system preferences",
            "settings",
            "control center",
        ],
    )
}

pub(crate) fn click(obs: &Observation, el: &Element) -> bool {
    if window(obs) {
        return true;
    }
    // This only moves the insertion point.
    if editable(el) {
        return has(&name(el), PRIVATE);
    }
    let (app, role) = (plain(&obs.app), el.role.to_lowercase());
    plain(&el.label).trim().is_empty()
        || commits(&el.label)
        || answers(obs, el)
        || (has(&app, &["store"]) && has(&plain(&el.label), &["get"]))
        // Most of these decide what an app may do, and the name is only the app's.
        || (settings(&app) && ["check", "switch", "toggle"].iter().any(|s| role.contains(s)))
}

pub(crate) fn typing(obs: &Observation, field: &Element) -> bool {
    window(obs) || has(&name(field), PRIVATE)
}

pub(crate) fn key(obs: &Observation, focus: Option<&Element>, keys: &str) -> bool {
    match chord(keys).as_str() {
        "enter" => focus.is_none_or(|el| enter(obs, el)),
        // Space presses the focused control.
        "space" => focus.is_none_or(|el| !editable(el) && click(obs, el)),
        // Outside a field, these remove what is selected.
        "backspace" | "primary+x" => !focus.is_some_and(editable),
        keys => !each(SHORTCUTS).any(|known| known == keys),
    }
}
/// Names of tools that only look something up.
const READS: &[&str] = &["get|list|search|read|find|describe|lookup|count|view"];

/// Whether a tool of an MCP server only reads. The server may say so itself.
pub(crate) fn reads(tool: &str, hint: Option<bool>) -> bool {
    hint.unwrap_or_else(|| {
        let name = plain(tool);
        let first = name.split_whitespace().next().unwrap_or_default();
        each(READS).any(|verb| verb == first) && !has(&name, COMMITS)
    })
}
/// Whether the input has a web address that is not in the user's task. Opening
/// one can hand something over to whoever runs that site.
pub(crate) fn reveals(input: &serde_json::Value, goal: &str) -> bool {
    use serde_json::Value;
    let written = |address: &str| {
        goal.split_whitespace()
            .any(|word| word == address || word.trim_end_matches(['.', ',', '?', '!']) == address)
    };
    match input {
        Value::String(text) => text
            .split_whitespace()
            .any(|word| word.contains("//") && !written(word)),
        Value::Array(items) => items.iter().any(|v| reveals(v, goal)),
        Value::Object(map) => map.iter().any(|(key, v)| {
            let address = has(&plain(key), &["url|uri|href|host|hostname|domain"]);
            reveals(v, goal) || (address && v.as_str().is_some_and(|text| !written(text)))
        }),
        _ => false,
    }
}
/// One spelling for each shortcut, as the input drivers read them.
fn chord(keys: &str) -> String {
    let keys = keys.to_lowercase();
    let mut parts: Vec<_> = keys
        .split('+')
        .map(|part| match part {
            "cmd" | "command" | "meta" => "primary",
            "ctrl" | "control" if cfg!(target_os = "macos") => "ctrl",
            "ctrl" | "control" => "primary",
            "opt" | "option" => "alt",
            "esc" => "escape",
            "return" => "enter",
            "delete" => "backspace",
            part => part,
        })
        .collect();
    let last = parts.len() - 1;
    parts[..last].sort_by_key(|m| {
        ["primary", "ctrl", "alt", "shift"]
            .iter()
            .position(|o| o == m)
    });
    parts.join("+")
}
/// Enter may search, start a line, press the default button or send a message.
pub(crate) fn search_field(el: &Element) -> bool {
    let label = name(el);
    !has(&label, MESSAGE)
        && !has(&label, PRIVATE)
        && (el.role == "AXSearchField" || has(&label, SEARCH))
}

fn enter(obs: &Observation, el: &Element) -> bool {
    if window(obs) {
        return true;
    }
    if editable(el) {
        let (name, title) = (name(el), plain(&obs.title));
        let app = plain(&obs.app);
        // A document without a name reports its text as the label.
        if has(&app, EDITORS) {
            return false;
        }
        let message = has(&name, MESSAGE);
        if !message && (el.role == "AXSearchField" || has(&name, SEARCH)) {
            return false;
        }
        if message || has(&app, CHATS) || has(&title, CHATS) {
            return true;
        }
        if has(&title, &["google docs"]) {
            return false;
        }
        // Many chats have a field without a name, or one that looks like a page.
        if el.role == "AXTextArea" || name.trim().is_empty() || has(&name, PRIVATE) {
            return true;
        }
    } else if click(obs, el) {
        return true;
    }
    obs.partial
        || obs.elements.iter().any(|e| {
            !editable(e)
                && !prose(e)
                && !e.label.trim().is_empty()
                && (commits(&e.label) || answers(obs, e))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn el(role: &str, label: &str) -> Element {
        Element {
            id: 1,
            role: role.into(),
            label: label.into(),
            ..Default::default()
        }
    }
    fn screen(app: &str, title: &str, elements: Vec<Element>) -> Observation {
        Observation {
            app: app.into(),
            title: title.into(),
            elements,
            ..Default::default()
        }
    }
    fn clicks(app: &str, role: &str, label: &str) -> bool {
        click(&screen(app, "Window", vec![]), &el(role, label))
    }

    #[test]
    fn ordinary_controls_run() {
        for (app, role, label) in [
            ("Google Chrome", "AXButton", "New Tab"),
            ("Google Chrome", "AXLink", "First result"),
            ("Google Chrome", "AXLink", "Next"),
            ("Mail", "AXButton", "New Message"),
            ("Calendar", "AXButton", "Next month"),
            ("Calendar", "AXButton", "14"),
            ("Notes", "AXButton", "New Note"),
            ("Notes", "AXButton", "Save"),
            ("Finder", "AXMenuItem", "Open"),
            ("System Settings", "AXPopUpButton", "Resolution"),
            ("System Settings", "AXButton", "Dark"),
            // Whole words only.
            ("Figma", "AXButton", "Design"),
            ("Figma", "AXButton", "Border"),
            ("Files", "push button", "Presentation"),
            ("Mail", "AXTextField", "To [send@example.com]"),
            ("Slack", "AXTextArea", "Message Ana"),
        ] {
            assert!(!clicks(app, role, label), "{app}: {label}");
        }
    }

    #[test]
    fn consequential_and_unknown_controls_wait() {
        for (app, role, label) in [
            ("Mail", "AXButton", "Send"),
            ("Mail", "AXButton", "SEND NOW"),
            ("Google Chrome", "AXButton", "Send \u{202a}(⌘Enter)\u{202c}"),
            ("Google Chrome", "AXButton", "sendMessage"),
            ("Google Chrome", "AXButton", "btn_delete-all"),
            ("Google Chrome", "AXLink", "Buy now"),
            ("Google Chrome", "AXButton", "Cancel subscription"),
            ("Google Chrome", "AXButton", "Install"),
            ("Google Chrome", "AXButton", "Share"),
            ("TextEdit", "AXButton", "Don’t Save"),
            ("TextEdit", "AXButton", "Don't Save"),
            ("App Store", "AXButton", "Get"),
            ("App Store", "AXButton", "Get, Notability"),
            ("App Store", "AXButton", "$4.99"),
            // Hidden characters, letters that only look Latin, and other languages.
            ("Google Chrome", "AXButton", "S\u{200b}end"),
            ("Google Chrome", "AXButton", "S\u{435}nd"),
            ("Google Chrome", "AXButton", "Ｓｅｎｄ"),
            ("Google Chrome", "AXButton", "Отправить"),
            ("Google Chrome", "AXButton", "送信"),
            ("Google Chrome", "AXButton", "Envoyer"),
            ("Google Chrome", "AXButton", "Télécharger"),
            ("Google Chrome", "AXButton", "Te\u{301}le\u{301}charger"),
            ("Google Chrome", "AXButton", "Löschen"),
            ("Google Chrome", "AXButton", "Pagar"),
            // Nothing says what these do.
            ("Google Chrome", "AXButton", ""),
            ("Google Chrome", "AXButton", "➤"),
            // This may give an app access to the computer.
            ("System Settings", "AXCheckBox", "Zoom [0]"),
            ("Google Chrome", "AXTextField", "Card number"),
        ] {
            assert!(clicks(app, role, label), "{app}: {label:?}");
        }
        for (app, title) in [
            ("Google Chrome", "Amazon Checkout"),
            ("Google Chrome", "Confirm order"),
            ("System Settings", "Privacy & Security"),
            ("Installer", "Welcome"),
        ] {
            let obs = screen(app, title, vec![]);
            assert!(click(&obs, &el("AXButton", "Details")), "{title}");
            assert!(key(&obs, Some(&el("AXSearchField", "Search")), "enter"));
            assert!(typing(&obs, &el("AXTextField", "Name")));
        }
    }

    #[test]
    fn a_vague_answer_takes_its_meaning_from_the_question() {
        let question = |text: &str| screen("Files", "", vec![el("AXStaticText", text)]);
        for label in ["OK", "Yes", "Done", "Move", "Turn On"] {
            let button = el("AXButton", label);
            assert!(click(&question("Do you want to delete 3 files?"), &button));
            assert!(click(&question("Voulez-vous supprimer ceci ?"), &button));
            assert!(!click(&question("Choose a color"), &button), "{label}");
            // Part of the window was not read, so the question may be there.
            let mut obs = question("Choose a color");
            obs.partial = true;
            assert!(click(&obs, &button), "{label}");
        }
        let title = screen("Files", "Delete File", vec![]);
        assert!(click(&title, &el("button", "Yes")));
        assert!(!click(&title, &el("button", "No")));
    }

    #[test]
    fn enter_runs_only_where_it_does_not_send() {
        let waits = |app: &str, title: &str, role: &str, label: &str, other: &str| {
            let others = vec![el("AXButton", other), el("AXButton", "")];
            key(
                &screen(app, title, others),
                Some(&el(role, label)),
                "Return",
            )
        };
        for (app, title, role, label) in [
            (
                "Google Chrome",
                "New Tab",
                "AXTextField",
                "Address and search bar",
            ),
            (
                "Google Chrome",
                "Google",
                "AXComboBox",
                "Search [send money]",
            ),
            ("Slack", "general", "AXSearchField", "Search"),
            ("Notes", "Ideas", "AXTextArea", "Please send the report"),
            (
                "Google Chrome",
                "Plan - Google Docs",
                "AXTextArea",
                "Document content",
            ),
        ] {
            // Not even a visible Send button matters here.
            assert!(!waits(app, title, role, label, "Send"), "{app}: {label}");
        }
        for (app, title, role, label) in [
            ("Slack", "general", "AXTextArea", "Notes to self"),
            ("Google Chrome", "general | Discord", "AXTextField", "Topic"),
            ("Google Chrome", "Inbox", "AXTextArea", "Message Body"),
            ("Google Chrome", "ChatGPT", "AXTextArea", "Ask anything"),
            ("Google Chrome", "News", "AXTextField", "Email address"),
            ("Some App", "Window", "AXTextArea", "Body"),
            ("Some App", "Window", "AXTextField", ""),
            ("Mail", "Draft", "AXButton", "Send"),
        ] {
            assert!(waits(app, title, role, label, "Help"), "{app}: {label}");
        }
        // A form or a dialog: the buttons around the field decide.
        for (other, expected) in [("Help", false), ("Submit", true), ("Delete", true)] {
            assert_eq!(
                waits("Finder", "Rename", "AXTextField", "Name", other),
                expected,
                "{other}"
            );
        }
        // Skyhand does not know what Enter would press.
        assert!(key(&screen("Finder", "", vec![]), None, "enter"));
        let mut obs = screen("Finder", "Rename", vec![]);
        obs.partial = true;
        assert!(key(&obs, Some(&el("AXTextField", "Name")), "enter"));
    }

    #[test]
    fn unknown_shortcuts_wait() {
        let obs = screen("Mail", "Inbox", vec![]);
        let (text, row) = (el("AXTextArea", "Body"), el("AXRow", "Lunch"));
        for keys in [
            "cmd+t",
            "Command+S",
            "shift+cmd+z",
            "esc",
            "PageDown",
            "cmd+leftbracket",
        ] {
            assert!(!key(&obs, None, keys), "{keys}");
        }
        for keys in [
            "cmd+enter",
            "ctrl+enter",
            "shift+enter",
            "cmd+shift+d",
            "cmd+delete",
            "cmd+q",
            "cmd+w",
            "e",
            "shift+3",
            "",
        ] {
            assert!(key(&obs, Some(&text), keys), "{keys}");
        }
        // In a field these edit text. In a list they remove a message.
        for keys in ["delete", "backspace", "cmd+x"] {
            assert!(!key(&obs, Some(&text), keys) && key(&obs, Some(&row), keys));
            assert!(key(&obs, None, keys));
        }
        assert!(!key(&obs, Some(&text), "space"));
        assert!(key(&obs, Some(&el("AXButton", "Send")), "space"));
        assert!(!key(&obs, Some(&el("AXButton", "Help")), "space"));
    }
}
