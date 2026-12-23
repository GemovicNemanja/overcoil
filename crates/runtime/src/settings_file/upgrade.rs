//! The eligibility upgrade of the settings file (`spec/storage/settings-file.md`, eligibility
//! upgrade): version 2 of the catalogue lets low-risk work run without asking, and this keeps
//! every stricter value the person set.
//!
//! A line an earlier release generated, its comment and value byte for byte what that release
//! wrote for the key, says nothing about what the person wants. [`converted`] replaces each with
//! the key's current comment and the value in force, and takes out the retired key's. Any other
//! line is the person's: one that asks for something stricter than the value in force becomes a
//! signed record when the file is judged ([`super::safety::judge`]), whether or not the line
//! changed, so a value that equalled the earlier default keeps its effect.
//!
//! **Until then nothing is loosened.** [`super::Held::settled`] is false from a start until the
//! file has been converted and judged once, and while it is the gates keep the earlier rules
//! ([`crate::unapproved::Needs`]). A file that is broken, or gone though an earlier release read
//! lines in it, never settles; one this version judged before has, and stays so.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, PoisonError};

use overcoil_format::subset;
use overcoil_protocol::settings::{Key, SettingValue, catalogue};
use overcoil_store::chain::StoreError;
use overcoil_store::open::Store;

use super::resolve::{Recorded, Target, safety_in_force};
use super::write_back::{self, Located, block, comments_above, line_start, locate, path_of};
use super::{Unwritable, column, next_line, splice, terminator};
use crate::server::Shared;

/// The key only version 2 of the catalogue has, so a row of its line says this version judged
/// the file.
const ONE_CHOICE: &str = "approval.needed_when.access";

/// A top-level line an earlier release generated: where its comment starts, where the line ends,
/// and its value.
struct Generated {
    start: usize,
    end: usize,
    indent: usize,
    value: SettingValue,
    /// Whether another member of the same mapping stands beside it.
    has_sibling: bool,
}

/// `key`'s top-level line in `bytes` when its comment and line are, byte for byte, what an
/// earlier release wrote for the key with that value. An added or edited comment, a trailing one
/// or another spelling makes it the person's.
fn generated_line(bytes: &[u8], root: &subset::Node, key: &Key) -> Option<Generated> {
    let path = path_of(key, &Target::Global);
    let Located::Found(entry) = locate(root, &path) else {
        return None;
    };
    let value = write_back::line_value(key, entry)?;
    let line = line_start(bytes, entry.key_span.start as usize);
    let indent = column(bytes, entry.key_span.start as usize);
    let start = comments_above(bytes, line);
    let end = next_line(bytes, line).0;
    let eol = terminator(bytes);
    let mut expected: String = block(key, &Target::Global, "", indent)
        .iter()
        .map(|line| format!("{line}{eol}"))
        .collect();
    let leaf = path.last()?;
    expected.push_str(&format!(
        "{}{leaf}: {}",
        " ".repeat(indent),
        value.to_json()
    ));
    let found = bytes.get(start..end)?;
    let found = found.strip_suffix(eol.as_bytes()).unwrap_or(found);
    if found != expected.as_bytes() {
        return None;
    }
    let has_sibling = match locate(root, path.get(..path.len() - 1)?) {
        Located::Found(parent) => write_back::entries(&parent.value)?.len() > 1,
        _ => false,
    };
    Some(Generated {
        start,
        end,
        indent,
        value,
        has_sibling,
    })
}

/// The keys whose top-level line in `bytes` is an earlier release's own default, where that
/// default changed: nobody asked for the value the line states.
pub fn generated(bytes: &[u8]) -> BTreeSet<String> {
    let Ok(root) = subset::parse(bytes) else {
        return BTreeSet::new();
    };
    catalogue()
        .earlier
        .iter()
        .filter(|key| {
            catalogue()
                .key(&key.key)
                .is_some_and(|now| now.default != key.default)
        })
        .filter(|key| {
            generated_line(bytes, &root, key)
                .is_some_and(|line| Some(line.value) == key.default_in_force())
        })
        .map(|key| key.key.clone())
        .collect()
}

/// The file with each line an earlier release generated for a changed key brought up to date:
/// the key's current comment, and in place of the earlier default the value in force `recorded`
/// gives. A generated line of a retired key goes with its comment unless it is the only member of
/// its mapping. Every other byte stays, and none when nothing changes.
pub fn converted(bytes: &[u8], recorded: &Recorded) -> Option<Vec<u8>> {
    let mut edited = bytes.to_vec();
    for earlier in &catalogue().earlier {
        let Ok(root) = subset::parse(&edited) else {
            return None;
        };
        let Some(line) = generated_line(&edited, &root, earlier) else {
            continue;
        };
        let at_default = Some(&line.value) == earlier.default_in_force().as_ref();
        let text = match catalogue().key(&earlier.key) {
            Some(key) => {
                let value = if at_default {
                    safety_in_force(key, &Target::Global, recorded)?
                } else {
                    line.value
                };
                let eol = terminator(&edited);
                let ended = edited
                    .get(..line.end)
                    .is_some_and(|before| before.ends_with(eol.as_bytes()));
                let mut text: String = block(key, &Target::Global, "", line.indent)
                    .iter()
                    .map(|line| format!("{line}{eol}"))
                    .collect();
                let leaf = key.key.rsplit('.').next().unwrap_or(&key.key);
                text.push_str(&format!(
                    "{}{leaf}: {}{}",
                    " ".repeat(line.indent),
                    value.to_json(),
                    if ended { eol } else { "" }
                ));
                text
            }
            None if at_default && line.has_sibling => String::new(),
            None => continue,
        };
        edited = splice(&edited, line.start, line.end, &text);
    }
    // Nothing is written that no longer reads as a file.
    subset::parse(&edited).ok()?;
    (edited != bytes).then_some(edited)
}

/// Whether a line of `key` that didn't change since the last read is judged again: one of a key
/// whose default this version changed, since the earlier release saw nothing to record in it.
pub fn judged_again(key: &str) -> bool {
    catalogue().earlier(key).is_some_and(|earlier| {
        catalogue()
            .key(key)
            .is_some_and(|now| now.default != earlier.default)
    })
}

/// Whether this version judged the file of this store before.
pub fn judged_before(store: &Store) -> Result<bool, StoreError> {
    Ok(store
        .setting_lines()?
        .iter()
        .any(|row| row.key == ONE_CHOICE))
}

/// Whether an earlier release read a line of the file this version would have to weigh.
pub fn lines_known(store: &Store) -> Result<bool, StoreError> {
    Ok(store
        .setting_lines()?
        .iter()
        .any(|row| row.line.is_some() && judged_again(&row.key)))
}

/// At the start, before anything is served: converts the file ([`converted`]) as a managed edit
/// that replaces it only while it still holds what was read, then judges it, so a stricter value
/// is on the chain before any command is evaluated. What can't be read, written or judged leaves
/// the earlier rules in force until a later read can.
pub async fn at_start(shared: &Arc<Shared>) {
    if let Some(path) = shared.settings.path().map(Path::to_path_buf)
        && let Some(recorded) = write_back::in_force(shared).await
    {
        let writing = Arc::clone(&shared.settings.writing);
        let uid = crate::platform::current_uid();
        let wrote = tokio::task::spawn_blocking(move || {
            let _held = writing.lock().unwrap_or_else(PoisonError::into_inner);
            write_back::replace_file(&path, uid, |bytes| converted(bytes, &recorded))
        })
        .await;
        match wrote {
            Ok(Ok(true)) => {
                super::reload(shared).await;
                return;
            }
            Ok(Ok(false)) => {}
            Ok(Err(reason)) => not_converted(reason),
            Err(_) => not_converted(Unwritable::WriteFailed),
        }
    }
    let held = Arc::clone(shared);
    if let Err(failure) = shared
        .with_store(move |store| super::safety::judge_held(&held, store))
        .await
    {
        eprintln!(
            "overcoil-runtime: the settings file\u{2019}s safety lines were not judged: {failure}"
        );
    }
}

fn not_converted(reason: Unwritable) {
    eprintln!(
        "overcoil-runtime: the settings file\u{2019}s earlier defaults were not replaced ({}), so the earlier approval rules stay",
        reason.as_str()
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use overcoil_protocol::settings::Class;

    fn earlier(name: &str) -> &'static Key {
        catalogue()
            .earlier(&format!("approval.needed_when.{name}"))
            .unwrap()
    }

    /// The `approval.needed_when` mapping as an earlier release wrote it, each key with its value.
    fn file(lines: &[(&str, bool)]) -> String {
        let mut text = "approval:\n  needed_when:\n".to_owned();
        for (name, value) in lines {
            for line in block(earlier(name), &Target::Global, "", 4) {
                text.push_str(&format!("{line}\n"));
            }
            text.push_str(&format!("    {name}: {value}\n"));
        }
        text
    }

    fn value(bytes: &[u8], name: &str) -> Option<SettingValue> {
        let root = subset::parse(bytes).unwrap();
        let key = catalogue()
            .key(&format!("approval.needed_when.{name}"))
            .unwrap();
        match locate(&root, &path_of(key, &Target::Global)) {
            Located::Found(entry) => write_back::line_value(key, entry),
            _ => None,
        }
    }

    const RELEASED: [(&str, bool); 4] = [
        ("secret", true),
        ("button", true),
        ("risk_confirm", false),
        ("always", false),
    ];

    #[test]
    fn a_file_nobody_edited_takes_the_new_defaults_once() {
        for eol in ["\n", "\r\n"] {
            let before = file(&RELEASED).replace('\n', eol);
            assert_eq!(generated(before.as_bytes()).len(), 2);
            let after = converted(before.as_bytes(), &Recorded::new()).unwrap();
            for name in ["secret", "button", "always"] {
                assert_eq!(
                    value(&after, name),
                    Some(SettingValue::Bool(false)),
                    "{name}"
                );
            }
            let text = String::from_utf8(after.clone()).unwrap();
            assert!(!text.contains("risk_confirm"), "{text}");
            assert!(
                !text.contains("only to code you reviewed"),
                "an earlier reason: {text}"
            );
            assert_eq!(text.matches('\n').count(), text.matches(eol).count());
            assert!(generated(&after).is_empty());
            assert_eq!(converted(&after, &Recorded::new()), None);
        }
    }

    /// A signed value stands whatever the generated line said, and the line then states it.
    #[test]
    fn a_signed_value_is_what_a_generated_line_comes_to_state() {
        let recorded = Recorded::from([(
            ("approval.needed_when.secret".to_owned(), Target::Global),
            SettingValue::Bool(true),
        )]);
        let after = converted(file(&RELEASED).as_bytes(), &recorded).unwrap();
        assert_eq!(value(&after, "secret"), Some(SettingValue::Bool(true)));
        assert_eq!(value(&after, "button"), Some(SettingValue::Bool(false)));
    }

    /// One byte of the person's own keeps the line, its value and its comment.
    #[test]
    fn a_line_with_anything_of_the_persons_own_is_theirs() {
        let released = file(&[("secret", true), ("always", false)]);
        let bare = "approval:\n  needed_when:\n    secret: true\n".to_owned();
        for theirs in [
            bare,
            released.replace("    secret: true", "    secret: true  # keep"),
            released.replace("    secret: true", "    # Mine.\n    secret: true"),
            released.replace("only to code you reviewed", "only to code I reviewed"),
            released.replace("    secret: true", "    secret:  true"),
        ] {
            assert!(generated(theirs.as_bytes()).is_empty(), "{theirs}");
            let after = converted(theirs.as_bytes(), &Recorded::new())
                .unwrap_or_else(|| theirs.clone().into_bytes());
            assert_eq!(
                value(&after, "secret"),
                Some(SettingValue::Bool(true)),
                "{theirs}"
            );
        }
    }

    /// The retired key's line stays when the person changed it, and when nothing would be left
    /// beside it.
    #[test]
    fn a_retired_line_goes_only_at_its_default_and_beside_another() {
        let set = file(&[("risk_confirm", true), ("always", false)]);
        let after = converted(set.as_bytes(), &Recorded::new()).unwrap();
        assert!(
            String::from_utf8(after)
                .unwrap()
                .contains("risk_confirm: true")
        );
        let alone = file(&[("risk_confirm", false)]);
        assert_eq!(converted(alone.as_bytes(), &Recorded::new()), None);
    }

    #[test]
    fn only_a_changed_default_is_judged_again() {
        let again: Vec<&str> = catalogue()
            .keys
            .iter()
            .filter(|key| judged_again(&key.key))
            .map(|key| {
                assert_eq!(key.class, Class::Safety);
                key.key.as_str()
            })
            .collect();
        assert_eq!(
            again,
            ["approval.needed_when.secret", "approval.needed_when.button"]
        );
    }
}
