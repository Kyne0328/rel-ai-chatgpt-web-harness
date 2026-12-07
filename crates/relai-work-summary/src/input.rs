//! Strict wire shape for already-selected record fields. No generic metadata.
use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, Visitor, value::MapAccessDeserializer},
};
use std::{fmt, marker::PhantomData};

pub(crate) const MAX_ITEMS: usize = 256;

// serde-derived structs also accept positional arrays. This wire format only
// permits named fields, including inside lists. Keep duplicate-field checks.
pub(crate) struct Object<T>(pub(crate) T);
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Named<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Named<T> {
            type Value = Object<T>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a named-field object")
            }
            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }
        d.deserialize_map(Named(PhantomData))
    }
}
fn list<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Vec<T>, D::Error> {
    struct Bounded<T>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>> Visitor<'de> for Bounded<T> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a bounded array")
        }
        fn visit_seq<A: de::SeqAccess<'de>>(self, mut items: A) -> Result<Vec<T>, A::Error> {
            let mut result = Vec::new();
            while let Some(item) = items.next_element()? {
                if result.len() == MAX_ITEMS {
                    return Err(de::Error::custom("array limit exceeded"));
                }
                result.push(item);
            }
            Ok(result)
        }
    }
    d.deserialize_seq(Bounded(PhantomData))
}
fn present_plan<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Object<Plan>>, D::Error> {
    Object::deserialize(d).map(Some)
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Session {
    pub objective: String,
    pub title: String,
    pub result_summary: String,
    pub summary: String,
    pub validation_status: String,
    pub validation: String,
    pub context_summary: String,
    pub current_stage: String,
    pub current_activity: String,
    pub operation: String,
    pub last_tool: String,
    pub last_outcome: String,
    pub status: String,
    #[serde(deserialize_with = "list")]
    pub changed_files: Vec<String>,
    #[serde(deserialize_with = "list")]
    pub events: Vec<Object<Event>>,
    #[serde(deserialize_with = "list")]
    pub workflow_evidence: Vec<Object<Evidence>>,
    #[serde(deserialize_with = "present_plan")]
    pub plan: Option<Object<Plan>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Plan {
    #[serde(default)]
    pub revision: i64,
    #[serde(deserialize_with = "list")]
    pub steps: Vec<Object<Step>>,
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Step {
    pub id: String,
    pub title: String,
    pub status: String,
    pub detail: String,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Event {
    pub internal_operation: String,
    pub status: String,
    pub tool: String,
    pub summary: String,
    pub message: String,
    pub category: String,
    pub workspace_relative_path: String,
    #[serde(deserialize_with = "list")]
    pub changed_files: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Evidence {
    pub kind: String,
    pub outcome: String,
    pub source_tool: String,
    pub command_id: String,
    #[serde(deserialize_with = "list")]
    pub paths: Vec<String>,
}
