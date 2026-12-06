//! Order hints for already authorized selected History event values.
//! Holds no persisted event values/text; no separate query or route.
use serde::{
    Deserializer, Serialize, Serializer,
    de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor},
    ser::{SerializeMap, SerializeSeq},
};
use serde_json::Value;
use std::fmt;

const TOOL: &[&str; 3] = &["name", "operation", "invocationId"];
const ERROR: &[&str; 3] = &["message", "code", "retryable"];
const MAX_HINT_EVENTS: usize = 500;
const IDENTITY: &[&str; 5] = &["schemaVersion", "eventId", "taskId", "sessionId", "id"];

/// A shape check, not a claim about which program or year authored the row.
/// Existing fallback fields may not make a legacy row eligible.
pub(super) fn canonical_event(event: &Value, id: &str) -> bool {
    event["schemaVersion"].as_u64() == Some(3)
        && event["eventId"]
            .as_str()
            .is_some_and(|value| !value.trim().is_empty())
        && event["taskId"] == id
        && event["sessionId"] == id
        && event.get("id").is_none()
}

#[derive(Clone, Copy, Debug, Default)]
struct KeyOrder {
    // Fixed known key indices, in authored storage order. No raw values
    // or unrecognized names are retained by this shape observer.
    slots: [u8; 3],
    len: usize,
}

struct KnownKeys(&'static [&'static str; 3]);
impl<'de> DeserializeSeed<'de> for KnownKeys {
    type Value = KeyOrder;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<KeyOrder, D::Error> {
        d.deserialize_map(self)
    }
}
impl<'de> Visitor<'de> for KnownKeys {
    type Value = KeyOrder;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a selected event's structured member")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<KeyOrder, A::Error> {
        let mut result = KeyOrder::default();
        let mut invalid = false;
        while let Some(name) = map.next_key::<String>()? {
            if let Some(index) = self.0.iter().position(|key| *key == name)
                && result.len < result.slots.len()
                && !result.slots[..result.len].contains(&(index as u8))
            {
                result.slots[result.len] = index as u8;
                result.len += 1;
            } else {
                invalid = true;
            }
            map.next_value::<IgnoredAny>()?;
        }
        Ok(if invalid { KeyOrder::default() } else { result })
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct EventOrder {
    tool: KeyOrder,
    error: KeyOrder,
}
impl EventOrder {
    pub(super) fn from_row(raw: &str, projected: &Value) -> Self {
        let shapes = ShapeFlags::of(projected);
        let mut d = serde_json::Deserializer::from_str(raw);
        Self::from_deserializer(&mut d, shapes).unwrap_or_default()
    }

    fn from_deserializer<'de, D: Deserializer<'de>>(
        deserializer: D,
        flags: ShapeFlags,
    ) -> Result<Self, D::Error> {
        EventSeed(flags).deserialize(deserializer)
    }

    /// The caller performs the existing shallow update of the same event.
    /// A nonmatching or unsupported incoming replacement clears its hint.
    pub(super) fn overlay(&mut self, incoming: Self, entry: &Value) {
        if entry.get("tool").is_some() {
            self.tool = incoming.tool;
        }
        if entry.get("error").is_some() {
            self.error = incoming.error;
        }
    }
}

#[derive(Clone, Copy)]
struct ShapeFlags {
    tool: bool,
    error: bool,
}
impl ShapeFlags {
    fn of(value: &Value) -> Self {
        Self {
            tool: value["tool"].is_object(),
            error: value["error"].is_object(),
        }
    }
}

struct EventSeed(ShapeFlags);
impl<'de> DeserializeSeed<'de> for EventSeed {
    type Value = EventOrder;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<EventOrder, D::Error> {
        d.deserialize_map(self)
    }
}
impl<'de> Visitor<'de> for EventSeed {
    type Value = EventOrder;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a selected event")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<EventOrder, A::Error> {
        let mut out = EventOrder::default();
        let (mut tool_seen, mut error_seen) = (false, false);
        let mut identity_seen = 0_u8;
        let mut ambiguous = false;
        while let Some(name) = map.next_key::<String>()? {
            if let Some(slot) = IDENTITY.iter().position(|key| *key == name) {
                let bit = 1 << slot;
                ambiguous |= identity_seen & bit != 0;
                identity_seen |= bit;
            }
            match name.as_str() {
                "tool" if !tool_seen && self.0.tool => {
                    tool_seen = true;
                    out.tool = map.next_value_seed(KnownKeys(TOOL))?;
                }
                "error" if !error_seen && self.0.error => {
                    error_seen = true;
                    out.error = map.next_value_seed(KnownKeys(ERROR))?;
                }
                "tool" if tool_seen => {
                    out.tool = KeyOrder::default();
                    map.next_value::<IgnoredAny>()?;
                }
                "error" if error_seen => {
                    out.error = KeyOrder::default();
                    map.next_value::<IgnoredAny>()?;
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(if ambiguous {
            EventOrder::default()
        } else {
            out
        })
    }
}

struct SessionSeed<'a>(&'a [Value], &'a str);
impl<'de> DeserializeSeed<'de> for SessionSeed<'_> {
    type Value = Vec<EventOrder>;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_map(self)
    }
}
impl<'de> Visitor<'de> for SessionSeed<'_> {
    type Value = Vec<EventOrder>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the selected session")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut positions = None;
        while let Some(name) = map.next_key::<String>()? {
            if name == "events" {
                if positions.is_some() {
                    return Err(de::Error::duplicate_field("events"));
                }
                positions = Some(map.next_value_seed(EventsSeed(self.0, self.1))?);
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        positions.ok_or_else(|| de::Error::missing_field("events"))
    }
}

struct EventsSeed<'a>(&'a [Value], &'a str);
impl<'de> DeserializeSeed<'de> for EventsSeed<'_> {
    type Value = Vec<EventOrder>;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_seq(self)
    }
}
impl<'de> Visitor<'de> for EventsSeed<'_> {
    type Value = Vec<EventOrder>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an unchanged selected event ordinal list")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Self::Value, A::Error> {
        let mut result = Vec::with_capacity(self.0.len());
        for event in self.0 {
            let order = if canonical_event(event, self.1) {
                items.next_element_seed(EventSeed(ShapeFlags::of(event)))?
            } else {
                items
                    .next_element::<IgnoredAny>()?
                    .map(|_| EventOrder::default())
            };
            result.push(order.ok_or_else(|| de::Error::custom("event order shape mismatch"))?);
        }
        if items.next_element::<IgnoredAny>()?.is_some() {
            return Err(de::Error::custom("event order shape mismatch"));
        }
        Ok(result)
    }
}

pub(super) fn session_orders(raw: &str, projected: &[Value], id: &str) -> Vec<EventOrder> {
    if projected.len() > MAX_HINT_EVENTS {
        return Vec::new();
    }
    let mut d = serde_json::Deserializer::from_str(raw);
    SessionSeed(projected, id)
        .deserialize(&mut d)
        .unwrap_or_default()
}

#[derive(Debug)]
pub struct HistoryReply {
    value: Value,
    hints: Option<(Scope, Vec<EventOrder>)>,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Scope {
    Detail,
    Activity,
}

impl From<Value> for HistoryReply {
    fn from(value: Value) -> Self {
        Self { value, hints: None }
    }
}
impl HistoryReply {
    /// Optional exact frontend presentation for the managed selected-detail reply.
    /// Scope::Detail remains explicit even for a record without any event hints.
    pub fn attach_retained_validation_notice(&mut self) {
        if matches!(self.hints, Some((Scope::Detail, _)))
            && self.value["ok"] == true
            && let Some(session) = self.value.get_mut("session")
        {
            super::retained_validation_notice::attach_closed_selected_notice(session);
        }
    }

    pub(super) fn into_value(self) -> Value {
        self.value
    }

    pub(super) fn selected(value: Value, scope: Scope, hints: Vec<EventOrder>) -> Self {
        Self {
            value,
            hints: Some((scope, hints)),
        }
    }
}

struct Members<'a> {
    value: &'a Value,
    path: &'a [&'a str],
    hints: &'a [EventOrder],
}

impl Serialize for HistoryReply {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let Some((scope, hints)) = &self.hints else {
            return self.value.serialize(s);
        };
        let path: &[&str] = match scope {
            Scope::Detail => &["session", "events"],
            Scope::Activity => &["activity", "entries"],
        };
        Members {
            value: &self.value,
            path,
            hints,
        }
        .serialize(s)
    }
}

impl Serialize for Members<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if let [key, rest @ ..] = self.path
            && let Some(object) = self.value.as_object()
        {
            let mut map = s.serialize_map(Some(object.len()))?;
            for (name, item) in object {
                if name == key {
                    map.serialize_entry(
                        name,
                        &Self {
                            value: item,
                            path: rest,
                            hints: self.hints,
                        },
                    )?;
                } else {
                    map.serialize_entry(name, item)?;
                }
            }
            return map.end();
        }
        if self.path.is_empty()
            && let Some(events) = self.value.as_array()
            && events.len() == self.hints.len()
        {
            let mut rows = s.serialize_seq(Some(events.len()))?;
            for (value, order) in events.iter().zip(self.hints) {
                rows.serialize_element(&OrderedEvent { value, order })?;
            }
            return rows.end();
        }
        self.value.serialize(s)
    }
}

struct OrderedEvent<'a> {
    value: &'a Value,
    order: &'a EventOrder,
}
impl Serialize for OrderedEvent<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let Some(object) = self.value.as_object() else {
            return self.value.serialize(s);
        };
        let mut map = s.serialize_map(Some(object.len()))?;
        for (key, value) in object {
            let hint = match key.as_str() {
                "tool" => Some((self.order.tool, TOOL)),
                "error" => Some((self.order.error, ERROR)),
                _ => None,
            };
            if let Some((order, fields)) = hint {
                map.serialize_entry(
                    key,
                    &OrderedMember {
                        value,
                        order,
                        fields,
                    },
                )?;
            } else {
                map.serialize_entry(key, value)?;
            }
        }
        map.end()
    }
}

struct OrderedMember<'a> {
    value: &'a Value,
    order: KeyOrder,
    fields: &'static [&'static str; 3],
}
impl Serialize for OrderedMember<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let names = self.order.slots[..self.order.len]
            .iter()
            .map(|&i| self.fields[i as usize]);
        let Some(object) = self.value.as_object().filter(|object| {
            self.order.len > 0
                && object.len() == self.order.len
                && object.contains_key(self.fields[0])
                && object.contains_key(self.fields[2])
                && names.clone().all(|name| {
                    object.get(name).is_some_and(|value| {
                        if name == "retryable" {
                            value.is_boolean()
                        } else {
                            value.is_string()
                        }
                    })
                })
        }) else {
            return self.value.serialize(s);
        };
        let mut map = s.serialize_map(Some(object.len()))?;
        for name in names {
            map.serialize_entry(name, object.get(name).expect("same projected shape"))?;
        }
        map.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn text_with(raw: &str, projected: Value) -> String {
        let order = EventOrder::from_row(raw, &projected);
        serde_json::to_string(&OrderedEvent {
            value: &projected,
            order: &order,
        })
        .unwrap()
    }

    #[test]
    fn opaque_unknown_and_duplicate_authoring_do_not_supply_hints() {
        for text in [
            r#"{"tool":{"invocationId":"fixture","name":"first","name":"last"}}"#,
            r#"{"tool":{"name":"first"},"tool":{"name":"last","invocationId":"fixture"}}"#,
            r#"{"tool":{"name":"fixture","unknown":"synthetic","invocationId":"fixture"}}"#,
            r#"{"tool":{"invocationId":"fixture","name":{"nested":"synthetic"}}}"#,
        ] {
            let projected: Value = serde_json::from_str(text).unwrap();
            assert_eq!(text_with(text, projected.clone()), projected.to_string());
        }
        let ambiguous = r#"{"events":[0, {"tool":{"name":"fixture","invocationId":"fixture"}}]}"#;
        let cleaned = [json!({"tool":{"name":"fixture","invocationId":"fixture"}})];
        assert!(session_orders(ambiguous, &cleaned, "fixture").is_empty());
    }

    #[test]
    fn canonical_shape_excludes_legacy_and_ambiguous_discriminators() {
        let author = r#"{"schemaVersion":3,"taskId":"t","sessionId":"t","eventId":"e","tool":{"name":"read","invocationId":"local"}}"#;
        let canonical: Value = serde_json::from_str(author).unwrap();
        assert!(canonical_event(&canonical, "t"));
        for (key, value) in [
            ("schemaVersion", json!(2)),
            ("eventId", json!(" ")),
            ("taskId", json!("another")),
            ("sessionId", Value::Null),
            ("id", json!("old")),
        ] {
            let mut legacy = canonical.clone();
            legacy[key] = value;
            assert!(!canonical_event(&legacy, "t"));
            let raw = format!(r#"{{"events":[{author}]}}"#);
            assert_eq!(session_orders(&raw, &[legacy], "t")[0].tool.len, 0);
        }
        let repeated = author.replacen(
            r#""schemaVersion":3"#,
            r#""schemaVersion":2,"schemaVersion":3"#,
            1,
        );
        assert_eq!(
            text_with(&repeated, canonical.clone()),
            canonical.to_string()
        );
    }

    #[test]
    fn annotation_reorders_only_values_still_present_in_clean_projection() {
        let raw = r#"{"summary":"raw only","tool":{"name":"raw","invocationId":"hidden"}}"#;
        let final_shape = json!({"summary":"redacted","tool":{"name":"existing"}});
        assert_eq!(text_with(raw, final_shape.clone()), final_shape.to_string());
        let final_values =
            json!({"summary":"redacted","tool":{"name":"existing","invocationId":"fixture"}});
        let serialized = text_with(raw, final_values.clone());
        assert_eq!(
            serde_json::from_str::<Value>(&serialized).unwrap(),
            final_values
        );
        assert!(serialized.contains(r#""tool":{"name":"existing","invocationId":"fixture"}"#));
        assert!(!serialized.contains("raw") && !serialized.contains("hidden"));
    }
}
