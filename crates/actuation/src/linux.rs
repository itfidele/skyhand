//! AT-SPI performs a control's own action where it offers one. XTest covers
//! keys, scrolling and the remaining controls, after checking what is on top.
mod activate;
mod input;
mod monitor;
pub use activate::matches_app;

use anyhow::{Context, Result, bail, ensure};
use input::Driver;
pub use monitor::{idle_seconds, monitor, monitoring_permission};
use skyhand_core::{Action, Observation};
use skyhand_perception::linux::{Target, run};

type Gate<'a> = &'a dyn Fn() -> Result<()>;
const ACTION: &str = "org.a11y.atspi.Action";
const TEXT: &str = "org.a11y.atspi.Text";
const EDITABLE_TEXT: &str = "org.a11y.atspi.EditableText";

/// Named in order of preference. Anything else, such as "expand", could differ
/// from what clicking the control does.
fn primary(names: &[String]) -> Option<i32> {
    ["click", "press", "toggle", "activate", "jump", "dodefault"]
        .iter()
        .find_map(|want| names.iter().position(|n| n.eq_ignore_ascii_case(want)))
        .and_then(|i| i.try_into().ok())
}

async fn click(obs: &Observation, id: u32, check: Gate<'_>, before_pixel: Gate<'_>) -> Result<()> {
    let target = Target::resolve(obs, id).await?;
    target.verify(false).await?;
    if target.editable() {
        // Activating a text field can submit its form. A click only focuses it.
        let component = target.interface("org.a11y.atspi.Component").await?;
        check()?;
        if component.call("GrabFocus", &()).await? {
            return Ok(());
        }
    } else if target.supports(ACTION).await? {
        let action = target.interface(ACTION).await?;
        // Never use GetActions. at-spi2-atk 2.38, as in Ubuntu 22.04, builds an
        // invalid reply to it, which aborts the target application.
        let count: i32 = action.get_property("NActions").await?;
        let mut names = Vec::new();
        for index in 0..count.min(8) {
            names.push(action.call::<_, _, String>("GetName", &index).await?);
        }
        if let Some(index) = primary(&names) {
            target.verify(false).await?;
            check()?;
            // Never follow an ambiguous reply with a second click.
            let done: bool = action.call("DoAction", &index).await?;
            ensure!(done, "The application refused this action");
            return Ok(());
        }
    }
    let driver = Driver::new()?;
    target.verify(false).await?;
    driver.click(target.point()?, check, before_pixel)
}

fn focused(obs: &Observation) -> Result<Target> {
    let field = obs.elements.iter().find(|e| e.focused && !e.secure);
    run(Target::resolve(
        obs,
        field.context("Cannot confirm focused input")?.id,
    ))
}

/// Set the value directly, but only when that cannot replace existing text.
async fn fill(target: &Target, text: &str, check: Gate<'_>) -> Result<bool> {
    if !target.supports(TEXT).await? || !target.supports(EDITABLE_TEXT).await? {
        return Ok(false);
    }
    let current = target.interface(TEXT).await?;
    let field = target.interface(EDITABLE_TEXT).await?;
    target.verify(true).await?;
    if current.get_property::<i32>("CharacterCount").await? != 0 {
        return Ok(false);
    }
    check()?;
    let done: bool = field.call("SetTextContents", &text).await?;
    ensure!(done, "The application refused this text");
    Ok(true)
}

fn type_text(obs: &Observation, text: &str, check: Gate, before_pixel: Gate) -> Result<()> {
    let target = focused(obs)?;
    run(target.verify(true))?;
    if run(fill(&target, text, check))? {
        return Ok(());
    }
    let driver = Driver::new()?;
    // Reject unsupported characters before typing any of them.
    let keys = text
        .chars()
        .map(|c| driver.character(c))
        .collect::<Result<Vec<_>>>()?;
    crate::each(keys, |chord| {
        run(target.verify(true))?;
        driver.press(chord, check, before_pixel)
    })
}

pub(super) fn dispatch(
    action: &Action,
    obs: &Observation,
    check: Gate,
    before_pixel: Gate,
) -> Result<()> {
    let check = &|| {
        check()?;
        monitor::require_active()
    };
    check()?;
    match action {
        Action::OpenApp { name } => activate::activate(name, check),
        Action::WebSearch { .. } | Action::OpenSite { .. } => {
            let (url, browser) = crate::browser_destination(action)?;
            activate::browse(&url, browser, check)
        }
        Action::Click { id } => run(click(obs, *id, check, before_pixel)),
        Action::TypeText { text } => type_text(obs, text, check, before_pixel),
        Action::Key { key } => {
            let driver = Driver::new()?;
            let chord = driver.shortcut(key)?;
            run(focused(obs)?.verify(false))?;
            driver.press(&chord, check, before_pixel)
        }
        Action::Scroll { dy } => Driver::new()?.scroll(obs, *dy, check, before_pixel),
        _ => bail!("Action is not a desktop mutation"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_click_equivalents_are_invoked() {
        let names = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(primary(&names(&["expand or contract", "Press"])), Some(1));
        assert_eq!(primary(&names(&["activate", "click"])), Some(1));
        assert_eq!(primary(&names(&["edit", "menu"])), None);
        assert_eq!(primary(&[]), None);
    }
}
