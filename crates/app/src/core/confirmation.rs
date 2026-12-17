//! The item URLs a notification's link carries (`spec/design/core-screens.md`, notifications),
//! read into the item each names, and the target a waiting run's admission names, as the
//! `policy` area's target object (`spec/policy/admission.md`, targets).

use overcoil_protocol::decisions::PendingRun;
use serde_json::Value as Json;

/// The key of the one field a label target has.
pub(crate) const LABEL_KEY: &str = "";

/// The target the admission names, as the `policy` area's target object.
pub(crate) enum Target {
    /// `confirm`, or `confirm_target` with no target derived: nothing to re-enter.
    None,
    Inputs(Vec<String>),
    Label,
}

pub(crate) fn target_of(run: &PendingRun) -> Target {
    let Some(target) = run.target.as_ref() else {
        return Target::None;
    };
    match target.get("kind").and_then(Json::as_str) {
        Some("inputs") => Target::Inputs(
            target
                .get("params")
                .and_then(Json::as_array)
                .into_iter()
                .flatten()
                .filter_map(Json::as_str)
                .map(str::to_owned)
                .collect(),
        ),
        Some("label") => Target::Label,
        _ => Target::None,
    }
}

/// The keys of the fields the person fills.
pub(crate) fn target_keys(run: &PendingRun) -> Vec<String> {
    match target_of(run) {
        Target::None => Vec::new(),
        Target::Inputs(params) => params,
        Target::Label => vec![LABEL_KEY.to_owned()],
    }
}

/// What an item URL names (`spec/design/core-screens.md`, Notifications): a run, or one of
/// the attention items the helper notifies about. The URL only selects what to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Item<'a> {
    Run(&'a str),
    /// A command's failed scheduled runs, by command ID.
    Failures(&'a str),
    /// A command whose schedule waits for review, by command ID.
    Blocked(&'a str),
    /// A command whose last run flagged findings, by command ID.
    Findings(&'a str),
    /// A command whose finish notification the person turned on, by command ID.
    Finished(&'a str),
    Lockdown,
    FullDiskAccess,
    /// What a flow run left for the person, by the run ID of the run that started its chain.
    Flow(&'a str),
    /// A command whose version waits for approval, by command ID.
    Approval(&'a str),
    /// A client's request for a decision only the person makes, by request ID.
    Request(&'a str),
    /// A client asking to connect, by enrollment ID.
    Enrollment(&'a str),
}

/// What a link the app is handed names (`spec/design/core-screens.md`, notifications and links):
/// an item, the menu or the decision window. Each only selects what to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Link<'a> {
    Item(Item<'a>),
    /// `overcoil://menu`: the menu bar icon's menu.
    Menu,
    /// `overcoil://needs-you`: the decision window at its first page waiting.
    NeedsYou,
}

/// The link `url` is: `overcoil://menu` or `overcoil://needs-you`, exactly, or an item URL.
/// Anything else is no link.
pub(crate) fn link_of(url: &str) -> Option<Link<'_>> {
    match url {
        "overcoil://menu" => Some(Link::Menu),
        "overcoil://needs-you" => Some(Link::NeedsYou),
        // The notification of an install opens the menu (`spec/design/core-screens.md`, updates).
        "overcoil://item/update-installed" => Some(Link::Menu),
        _ => item_of(url).map(Link::Item),
    }
}

/// The item an item URL names: `overcoil://item/<item>`, exactly, with a run ID or a command ID
/// of the protocol's form. Anything else names no item.
pub(crate) fn item_of(url: &str) -> Option<Item<'_>> {
    if let Some(id) = item_run_id(url) {
        return Some(Item::Run(id));
    }
    let item = url.strip_prefix("overcoil://item/")?;
    if is_id_of("req_", item) {
        return Some(Item::Request(item));
    }
    if is_id_of("enr_", item) {
        return Some(Item::Enrollment(item));
    }
    match item {
        "lockdown" => Some(Item::Lockdown),
        "full-disk-access" => Some(Item::FullDiskAccess),
        _ => {
            if let Some(id) = item
                .strip_prefix("failures.")
                .filter(|id| is_command_id(id))
            {
                Some(Item::Failures(id))
            } else if let Some(id) = item
                .strip_prefix("findings.")
                .filter(|id| is_command_id(id))
            {
                Some(Item::Findings(id))
            } else if let Some(id) = item
                .strip_prefix("finished.")
                .filter(|id| is_command_id(id))
            {
                Some(Item::Finished(id))
            } else if let Some(id) = item.strip_prefix("flow.").filter(|id| is_run_id(id)) {
                Some(Item::Flow(id))
            } else if let Some(id) = item
                .strip_prefix("approval.")
                .filter(|id| is_command_id(id))
            {
                Some(Item::Approval(id))
            } else {
                item.strip_prefix("blocked.")
                    .filter(|id| is_command_id(id))
                    .map(Item::Blocked)
            }
        }
    }
}

/// A command ID of the protocol's form: a lowercase UUID.
fn is_command_id(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => byte.is_ascii_digit() || (b'a'..=b'f').contains(byte),
        })
}

/// The run ID an item URL names: `overcoil://item/<run id>`, exactly, with a run ID of the
/// protocol's form. Anything else names no run.
pub(crate) fn item_run_id(url: &str) -> Option<&str> {
    let id = url.strip_prefix("overcoil://item/")?;
    is_run_id(id).then_some(id)
}

/// A run ID of the protocol's form: `run_` and 26 lowercase Crockford base32 characters.
fn is_run_id(text: &str) -> bool {
    is_id_of("run_", text)
}

/// An ID of the protocol's form with `prefix`: the prefix and 26 lowercase Crockford base32
/// characters, as run, request and enrollment IDs are.
fn is_id_of(prefix: &str, text: &str) -> bool {
    text.strip_prefix(prefix).is_some_and(|body| {
        body.len() == 26
            && body.bytes().all(|byte| {
                matches!(byte, b'0'..=b'9' | b'a'..=b'h' | b'j' | b'k' | b'm' | b'n' | b'p'..=b't' | b'v'..=b'z')
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_item_url_with_a_run_id_names_an_item() {
        let id = "run_01j8x4a0b2c4d6e8f0g2h4j6k8";
        assert_eq!(item_run_id(&format!("overcoil://item/{id}")), Some(id));
        for url in [
            "overcoil://item/",
            "overcoil://item/run_01j8x4a0b2c4d6e8f0g2h4j6k",
            "overcoil://item/run_01j8x4a0b2c4d6e8f0g2h4j6k8/",
            "overcoil://item/run_01j8x4a0b2c4d6e8f0g2h4j6k8?approve=1",
            "overcoil://item/run_01J8X4A0B2C4D6E8F0G2H4J6K8",
            "overcoil://item/run_01j8x4a0b2c4d6e8f0g2h4j6ki",
            "overcoil://approve/run_01j8x4a0b2c4d6e8f0g2h4j6k8",
            "OVERCOIL://item/run_01j8x4a0b2c4d6e8f0g2h4j6k8",
            "https://item/run_01j8x4a0b2c4d6e8f0g2h4j6k8",
            "overcoil://item/4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d",
            "",
        ] {
            assert_eq!(item_run_id(url), None, "{url}");
        }
    }

    #[test]
    fn the_menu_and_needs_you_links_are_exact() {
        assert_eq!(link_of("overcoil://menu"), Some(Link::Menu));
        assert_eq!(link_of("overcoil://needs-you"), Some(Link::NeedsYou));
        assert_eq!(
            link_of("overcoil://item/lockdown"),
            Some(Link::Item(Item::Lockdown))
        );
        for url in [
            "overcoil://menu/",
            "overcoil://menu?open=1",
            "overcoil://Menu",
            "OVERCOIL://menu",
            "overcoil://needs-you/",
            "overcoil://needs_you",
            "overcoil://needsyou",
            "overcoil://needs-you/run_01j8x4a0b2c4d6e8f0g2h4j6k8",
            "overcoil://item/menu",
            "overcoil://item/needs-you",
            "overcoil:menu",
            "https://menu",
            "overcoil://",
            "",
        ] {
            assert_eq!(link_of(url), None, "{url}");
        }
    }
}
