//! The runtime's own warning about a command whose `env` names a secret slot the store holds no
//! secret for (`spec/protocol/operations.md`, `command.show`). Unlike the `environment` area's
//! findings, it reads a fact about this Mac, so `check` never reports it: the runtime does in a
//! review and in a proposal's result, and `command_validate` does when its session can list the
//! slots.

use overcoil_format::Command;

use crate::findings::{Finding, Severity};

/// The warning's code.
pub const SECRET_SLOT_MISSING: &str = "secret_slot_missing";

/// The warning's sentence for a slot. Kept in one place, so what it tells the person to do can
/// change with the ways a slot gets its secret.
pub fn missing_message(variable: &str, slot: &str) -> String {
    format!(
        "{variable} takes its value from the secret slot {slot}, and no secret is saved in that slot on this Mac, so a run of this command is refused until the person saves one in Overcoil."
    )
}

/// One warning for each variable whose slot `saved` says the store doesn't hold, in the order
/// the file writes its `env`, spanning that member's key, with `field` `/env/<variable>`.
pub fn missing(command: &Command, saved: &dyn Fn(&str) -> bool) -> Vec<Finding> {
    let Some(env) = &command.frontmatter.env else {
        return Vec::new();
    };
    let Some(member) = command.members.iter().find(|member| member.key == "env") else {
        return Vec::new();
    };
    member
        .entries
        .iter()
        .filter_map(|(variable, span)| {
            let overcoil_format::EnvValue::Secret(reference) = env.get(variable)? else {
                return None;
            };
            (!saved(&reference.secret)).then(|| Finding {
                code: SECRET_SLOT_MISSING.to_owned(),
                severity: Severity::Warning,
                field: Some(format!(
                    "/env/{}",
                    variable.replace('~', "~0").replace('/', "~1")
                )),
                span: *span,
                message: missing_message(variable, &reference.secret),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slot_the_store_lacks_is_warned_about_at_its_variable() {
        let text = "---\novercoil: 1\nid: \"3f2a1b0c-9d8e-4f7a-8b6c-5d4e3f2a1b0c\"\nname: t\ntitle: T\nrisk: confirm\ncwd: /tmp\nenv:\n  PLAIN: literal\n  KEY: {secret: api_key}\n  OTHER: {secret: saved_key}\n---\n\n# T\n\n## Run\n\n```bash\ntrue\n```\n";
        let command = overcoil_format::parse(text.as_bytes())
            .command
            .expect("valid");
        let found = missing(&command, &|slot| slot == "saved_key");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].code, SECRET_SLOT_MISSING);
        assert_eq!(found[0].severity, Severity::Warning);
        assert_eq!(found[0].field.as_deref(), Some("/env/KEY"));
        assert!(found[0].message.contains("api_key"), "{}", found[0].message);
        let start = usize::try_from(found[0].span.start).unwrap();
        assert!(text[start..].starts_with("KEY:"));
        assert!(missing(&command, &|_| true).is_empty());
    }
}
