//! Envelope validation: `spec/protocol/envelope.schema.json` and the member rules of
//! `spec/protocol/envelopes.md`, applied by hand so every failure names the member at fault.

use serde_json::{Map, Value};

use overcoil_protocol::envelope::{Request, RequestTag};

/// The operations that carry a `request_id`, as the envelope schema lists them.
pub const DEDUPLICATED_OPERATIONS: [&str; 14] = [
    "run.request",
    "verify.request",
    "proposal.create",
    "proposal.update",
    "proposal.adopt",
    "proposal.archive",
    "example.put",
    "example.remove",
    "repair.build",
    "export.raycast",
    "request.create",
    "profile.save",
    "profile.delete",
    "secret.import",
];

/// A validated envelope. The runtime acts on requests; the other two kinds are validated so a
/// client-side envelope is refused for the member that is wrong rather than for its kind.
#[derive(Debug, Clone, PartialEq)]
pub enum Validated {
    Request(Request),
    Response,
    Event,
}

/// Which member failed, as a JSON Pointer. The code is always `invalid_envelope`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid {
    pub field: String,
}

fn invalid(field: &str) -> Invalid {
    Invalid {
        field: format!("/{field}"),
    }
}

/// `^[A-Za-z0-9._:-]{1,64}$`
pub fn is_message_id(text: &str) -> bool {
    (1..=64).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

/// `^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$`
pub fn is_request_id(text: &str) -> bool {
    (1..=128).contains(&text.len())
        && text
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

/// `^[a-z][a-z_]*(\.[a-z][a-z_]*)+$`
pub fn is_name(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    parts.len() >= 2
        && parts.iter().all(|part| {
            part.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
                && part.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        })
}

fn is_subscription_id(text: &str) -> bool {
    crate::ids::is_id(text, "sub_")
}

fn is_count(value: &Value, minimum: u64) -> bool {
    value
        .as_u64()
        .is_some_and(|n| n >= minimum && n <= 9_007_199_254_740_991)
}

fn check_members(
    map: &Map<String, Value>,
    allowed: &[&str],
    required: &[&str],
) -> Result<(), Invalid> {
    if let Some(unknown) = map.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(invalid(unknown));
    }
    if let Some(missing) = required.iter().find(|key| !map.contains_key(**key)) {
        return Err(invalid(missing));
    }
    Ok(())
}

fn check_protocol(map: &Map<String, Value>, negotiated: u64) -> Result<(), Invalid> {
    match map.get("protocol").and_then(Value::as_u64) {
        Some(version) if version == negotiated => Ok(()),
        _ => Err(invalid("protocol")),
    }
}

/// Validates one frame payload. `negotiated` is the version every frame must carry: 1 before
/// and during `session.hello`, and the selected version after it.
pub fn validate(map: &Map<String, Value>, negotiated: u64) -> Result<Validated, Invalid> {
    match map.get("type").and_then(Value::as_str) {
        Some("request") => validate_request(map, negotiated).map(Validated::Request),
        Some("response") => validate_response(map, negotiated).map(|()| Validated::Response),
        Some("event") => validate_event(map, negotiated).map(|()| Validated::Event),
        _ => Err(invalid("type")),
    }
}

fn validate_request(map: &Map<String, Value>, negotiated: u64) -> Result<Request, Invalid> {
    check_members(
        map,
        &["protocol", "type", "id", "op", "params", "request_id"],
        &["protocol", "type", "id", "op", "params"],
    )?;
    check_protocol(map, negotiated)?;
    let id = map
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| is_message_id(id))
        .ok_or_else(|| invalid("id"))?;
    let op = map
        .get("op")
        .and_then(Value::as_str)
        .filter(|op| is_name(op))
        .ok_or_else(|| invalid("op"))?;
    let params = map
        .get("params")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("params"))?;
    let deduplicated = DEDUPLICATED_OPERATIONS.contains(&op);
    let request_id = match map.get("request_id") {
        Some(value) => {
            let request_id = value
                .as_str()
                .filter(|id| is_request_id(id))
                .ok_or_else(|| invalid("request_id"))?;
            if !deduplicated {
                return Err(invalid("request_id"));
            }
            Some(request_id.to_owned())
        }
        None if deduplicated => return Err(invalid("request_id")),
        None => None,
    };
    Ok(Request {
        protocol: u32::try_from(negotiated).unwrap_or(u32::MAX),
        tag: RequestTag::Request,
        id: id.to_owned(),
        op: op.to_owned(),
        params: params.clone(),
        request_id,
    })
}

fn validate_response(map: &Map<String, Value>, negotiated: u64) -> Result<(), Invalid> {
    check_members(
        map,
        &[
            "protocol",
            "type",
            "id",
            "ok",
            "result",
            "error",
            "request_id",
            "deduplicated",
        ],
        &["protocol", "type", "id", "ok"],
    )?;
    check_protocol(map, negotiated)?;
    match map.get("id") {
        Some(Value::Null) => {}
        Some(Value::String(id)) if is_message_id(id) => {}
        _ => return Err(invalid("id")),
    }
    let ok = map
        .get("ok")
        .and_then(Value::as_bool)
        .ok_or_else(|| invalid("ok"))?;
    if map.get("result").is_some_and(|result| !result.is_object()) {
        return Err(invalid("result"));
    }
    if map.get("error").is_some_and(|error| !error.is_object()) {
        return Err(invalid("error"));
    }
    if ok {
        if !map.contains_key("result") {
            return Err(invalid("result"));
        }
        if map.contains_key("error") {
            return Err(invalid("error"));
        }
    } else {
        if !map.contains_key("error") {
            return Err(invalid("error"));
        }
        if map.contains_key("result") {
            return Err(invalid("result"));
        }
    }
    if map
        .get("request_id")
        .is_some_and(|id| !id.as_str().is_some_and(is_request_id))
    {
        return Err(invalid("request_id"));
    }
    if map
        .get("deduplicated")
        .is_some_and(|flag| !flag.is_boolean())
    {
        return Err(invalid("deduplicated"));
    }
    match (
        map.contains_key("request_id"),
        map.contains_key("deduplicated"),
    ) {
        (true, false) => Err(invalid("deduplicated")),
        (false, true) => Err(invalid("deduplicated")),
        _ => Ok(()),
    }
}

fn validate_event(map: &Map<String, Value>, negotiated: u64) -> Result<(), Invalid> {
    check_members(
        map,
        &["protocol", "type", "subscription", "seq", "event", "data"],
        &["protocol", "type", "subscription", "seq", "event", "data"],
    )?;
    check_protocol(map, negotiated)?;
    match map.get("subscription") {
        Some(Value::Null) => {}
        Some(Value::String(id)) if is_subscription_id(id) => {}
        _ => return Err(invalid("subscription")),
    }
    if !map.get("seq").is_some_and(|seq| is_count(seq, 1)) {
        return Err(invalid("seq"));
    }
    if !map
        .get("event")
        .and_then(Value::as_str)
        .is_some_and(is_name)
    {
        return Err(invalid("event"));
    }
    if !map.get("data").is_some_and(Value::is_object) {
        return Err(invalid("data"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns() {
        assert!(is_message_id("a.b:c-1_"));
        assert!(!is_message_id(""));
        assert!(!is_message_id(&"x".repeat(65)));
        assert!(is_request_id("0b7f6c1e-8a2d"));
        assert!(!is_request_id("-x"));
        assert!(is_name("run.request"));
        assert!(is_name("client.enroll.begin"));
        assert!(!is_name("status"));
        assert!(!is_name("Run.request"));
        assert!(!is_name("run.1"));
    }
}
