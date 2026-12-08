//! The wire: what every message and catalog document passes before its own fields are read.
//!
//! The decoders — [`negotiation::Message::decode`](crate::negotiation::Message::decode),
//! [`transfer::Message::decode`](crate::transfer::Message::decode),
//! [`catalog::Message::decode`](crate::catalog::Message::decode),
//! [`Catalog::decode`](crate::catalog::Catalog::decode) and
//! [`Dataset::decode`](crate::catalog::Dataset::decode) — read a body once into typed values;
//! nothing reads the raw JSON afterwards. All refuse, in order:
//!
//! 1. a body over [`Limits::max_message_bytes`] (`decode.too-large`);
//! 2. anything but a JSON object, nesting deeper than 128 or a key repeated in one object
//!    (`decode.json`);
//! 3. an `@context` other than exactly the 2025-1 context (`decode.context`, `[DSP §4.2]`);
//! 4. an `@type` that is not a message of their protocol (`decode.type`);
//! 5. JSON-LD keywords that change meaning (`@graph`, `@included`, `@reverse`, `@nest`, a
//!    nested `@context`, …) and prefixed or IRI keys such as `dspace:providerPid`, at any
//!    depth (`decode.field`);
//! 6. missing, malformed or forbidden fields of the message (`decode.field`).
//!
//! A catalog document also carries Dublin Core and DCAT metadata: `dct:` and `dcat:` keys
//! such as `dct:title` are kept as [`Metadata`](crate::catalog::Metadata), except the prefixed
//! form of a term the context defines (`dcat:dataset`, `dct:format`, …), which is refused —
//! written so, it would say again, differently, what the compact term says.
//!
//! Unknown plain keys are ignored: the schemas admit additional properties.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};

use crate::callback::CallbackUrl;
use crate::id::IdError;
use crate::refusal::{Code, Protocol, Refusal, SpecRef};

/// The one JSON-LD context of Dataspace Protocol 2025-1.
pub const CONTEXT: &str = "https://w3id.org/dspace/2025/1/context.jsonld";

/// Bounds on what a decoder reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    /// The longest body accepted, in bytes. Default: 1 MiB.
    pub max_message_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self { max_message_bytes: 1 << 20 }
    }
}

impl Limits {
    /// These limits with a different byte limit.
    #[must_use]
    pub const fn with_max_message_bytes(mut self, bytes: usize) -> Self {
        self.max_message_bytes = bytes;
        self
    }
}

// ---------------------------------------------------------------------------------------
// Strict JSON: a value whose objects never repeat a key.

struct Strict(Value);

impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_any(StrictVisitor)
    }
}

struct StrictVisitor;

impl<'de> Visitor<'de> for StrictVisitor {
    type Value = Strict;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }
    fn visit_bool<E>(self, v: bool) -> Result<Strict, E> {
        Ok(Strict(Value::Bool(v)))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Strict, E> {
        Ok(Strict(Value::from(v)))
    }
    fn visit_u64<E>(self, v: u64) -> Result<Strict, E> {
        Ok(Strict(Value::from(v)))
    }
    fn visit_f64<E>(self, v: f64) -> Result<Strict, E> {
        Ok(Strict(serde_json::Number::from_f64(v).map_or(Value::Null, Value::Number)))
    }
    fn visit_str<E>(self, v: &str) -> Result<Strict, E> {
        Ok(Strict(Value::String(v.into())))
    }
    fn visit_string<E>(self, v: String) -> Result<Strict, E> {
        Ok(Strict(Value::String(v)))
    }
    fn visit_unit<E>(self) -> Result<Strict, E> {
        Ok(Strict(Value::Null))
    }
    fn visit_none<E>(self) -> Result<Strict, E> {
        Ok(Strict(Value::Null))
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Strict, A::Error> {
        let mut items = Vec::new();
        while let Some(Strict(v)) = seq.next_element()? {
            items.push(v);
        }
        Ok(Strict(Value::Array(items)))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Strict, A::Error> {
        let mut out = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if out.contains_key(&key) {
                return Err(de::Error::custom(format_args!("the key `{key}` is repeated")));
            }
            let Strict(v) = map.next_value()?;
            out.insert(key, v);
        }
        Ok(Strict(Value::Object(out)))
    }
}

pub(crate) fn parse_strict(body: &[u8]) -> Result<Value, String> {
    serde_json::from_slice::<Strict>(body).map(|Strict(v)| v).map_err(|e| e.to_string())
}

/// Which keys a document may carry besides the compact terms of the context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Keys {
    /// Messages: compact terms only.
    Strict,
    /// Catalog documents: also Dublin Core and DCAT metadata such as `dct:title`.
    Metadata,
}

/// The catalog terms of the 2025-1 context in their prefixed form: written so, they would
/// say again, differently, what the compact term says.
const DEFINED_TERMS: [&str; 8] = [
    "dcat:dataset",
    "dcat:catalog",
    "dcat:service",
    "dcat:distribution",
    "dcat:accessService",
    "dcat:endpointURL",
    "dcat:endpointDescription",
    "dct:format",
];

/// A `dct:` or `dcat:` key that is not a term the context defines: metadata such as
/// `dct:title` or `dcat:keyword`.
pub(crate) fn is_metadata_key(key: &str) -> bool {
    let Some((prefix, local)) = key.split_once(':') else {
        return false;
    };
    matches!(prefix, "dct" | "dcat")
        && !local.is_empty()
        && local.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        && !DEFINED_TERMS.contains(&key)
}

/// Refuses JSON-LD keywords other than `@type`, `@id`, `@value` and `@language`, and keys
/// that are prefixed or full IRIs, everywhere below the top-level `@context` — except
/// metadata keys when `keys` allows them.
pub(crate) fn scan(v: &Value, path: &mut String, top: bool, keys: Keys) -> Result<(), Refusal> {
    match v {
        Value::Object(m) => {
            for (key, child) in m {
                let allowed = matches!(key.as_str(), "@type" | "@id" | "@value" | "@language")
                    || (top && key == "@context")
                    || (!key.starts_with('@') && !key.contains(':'))
                    || (keys == Keys::Metadata && is_metadata_key(key));
                let len = path.len();
                path.push('/');
                path.push_str(&pointer_escape(key));
                if !allowed {
                    let what = if key.starts_with('@') {
                        "a JSON-LD keyword this protocol does not use"
                    } else if DEFINED_TERMS.contains(&key.as_str()) {
                        "the prefixed form of a term the 2025-1 context defines; use the compact term"
                    } else if keys == Keys::Metadata {
                        "a prefixed or IRI key outside the `dct:` and `dcat:` metadata; use the compact term"
                    } else {
                        "a prefixed or IRI key; use the compact term of the 2025-1 context"
                    };
                    return Err(Refusal::new(Code::Field, format!("`{key}` is {what}")).at(path.clone()));
                }
                if !(top && key == "@context") {
                    scan(child, path, false, keys)?;
                }
                path.truncate(len);
            }
            Ok(())
        }
        Value::Array(items) => {
            for (i, child) in items.iter().enumerate() {
                let len = path.len();
                path.push('/');
                path.push_str(&i.to_string());
                scan(child, path, false, keys)?;
                path.truncate(len);
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn pointer_escape(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

// ---------------------------------------------------------------------------------------
// Field access with paths.

/// One JSON object of a message, with its JSON-pointer path and the clause that governs it.
pub(crate) struct Fields<'a> {
    map: &'a Map<String, Value>,
    path: String,
    spec: SpecRef,
}

impl<'a> Fields<'a> {
    pub(crate) fn root(map: &'a Map<String, Value>, spec: SpecRef) -> Self {
        Self { map, path: String::new(), spec }
    }

    pub(crate) fn get(&self, key: &str) -> Option<&'a Value> {
        self.map.get(key)
    }

    /// The same object, governed by `spec`.
    pub(crate) fn citing(&self, spec: SpecRef) -> Fields<'a> {
        Fields { map: self.map, path: self.path.clone(), spec }
    }

    pub(crate) fn entries(&self) -> impl Iterator<Item = (&'a String, &'a Value)> + use<'a> {
        self.map.iter()
    }

    fn path_of(&self, key: &str) -> String {
        format!("{}/{}", self.path, pointer_escape(key))
    }

    pub(crate) fn refuse(&self, key: &str, detail: impl fmt::Display) -> Refusal {
        Refusal::new(Code::Field, format!("`{key}` {detail}")).at(self.path_of(key)).citing(self.spec)
    }

    pub(crate) fn refuse_at(&self, sub: &str, detail: impl fmt::Display) -> Refusal {
        Refusal::new(Code::Field, detail.to_string()).at(format!("{}/{sub}", self.path)).citing(self.spec)
    }

    pub(crate) fn refuse_here(&self, detail: impl fmt::Display) -> Refusal {
        let path = if self.path.is_empty() { String::from("/") } else { self.path.clone() };
        Refusal::new(Code::Field, detail.to_string()).at(path).citing(self.spec)
    }

    pub(crate) fn string(&self, key: &str) -> Result<&'a str, Refusal> {
        match self.map.get(key) {
            Some(Value::String(s)) => Ok(s),
            Some(_) => Err(self.refuse(key, "must be a string")),
            None => Err(self.refuse(key, "is missing")),
        }
    }

    pub(crate) fn opt_string(&self, key: &str) -> Result<Option<&'a str>, Refusal> {
        match self.map.get(key) {
            Some(Value::String(s)) => Ok(Some(s)),
            Some(_) => Err(self.refuse(key, "must be a string")),
            None => Ok(None),
        }
    }

    pub(crate) fn id<T: TryFrom<&'a str, Error = IdError>>(&self, key: &str) -> Result<T, Refusal> {
        T::try_from(self.string(key)?).map_err(|e| self.refuse(key, e))
    }

    pub(crate) fn opt_id<T: TryFrom<&'a str, Error = IdError>>(
        &self,
        key: &str,
    ) -> Result<Option<T>, Refusal> {
        self.opt_string(key)?.map(|s| T::try_from(s).map_err(|e| self.refuse(key, e))).transpose()
    }

    pub(crate) fn array(&self, key: &str) -> Result<Option<&'a Vec<Value>>, Refusal> {
        match self.map.get(key) {
            Some(Value::Array(items)) => Ok(Some(items)),
            Some(_) => Err(self.refuse(key, "must be an array")),
            None => Ok(None),
        }
    }

    pub(crate) fn object(&self, key: &str) -> Result<Fields<'a>, Refusal> {
        match self.map.get(key) {
            Some(v) => self.object_at(&pointer_escape(key), v),
            None => Err(self.refuse(key, "is missing")),
        }
    }

    pub(crate) fn object_at(&self, sub: &str, v: &'a Value) -> Result<Fields<'a>, Refusal> {
        match v {
            Value::Object(map) => Ok(Fields { map, path: format!("{}/{sub}", self.path), spec: self.spec }),
            _ => Err(self.refuse_at(sub, "must be an object")),
        }
    }

    pub(crate) fn type_is(&self, expected: &str) -> Result<(), Refusal> {
        match self.opt_string("@type")? {
            Some(t) if t == expected => Ok(()),
            Some(t) => Err(self.refuse("@type", format_args!("is `{t}`, expected `{expected}`"))),
            None => Err(self.refuse("@type", format_args!("is missing, expected `{expected}`"))),
        }
    }

    pub(crate) fn reasons(&self, key: &str) -> Result<Vec<String>, Refusal> {
        let Some(items) = self.array(key)? else {
            return Ok(Vec::new());
        };
        if items.is_empty() {
            return Err(self.refuse(key, "must not be empty when present"));
        }
        Ok(items
            .iter()
            .map(|v| match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .collect())
    }
}

// ---------------------------------------------------------------------------------------
// Decode and encode.

/// The key under which a receiver finds the process a message is for:
/// [`negotiation::Message::lookup`](crate::negotiation::Message::lookup),
/// [`transfer::Message::lookup`](crate::transfer::Message::lookup).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Lookup<'a> {
    /// The receiver's own process id: load the process stored under it (its `local_pid`).
    Local(&'a str),
    /// The message starts a process and carries only the sender's process id. Load the
    /// process stored for the authenticated sender with this `peer_pid` — it exists only when
    /// the message is a retransmission — or pass none.
    Peer(&'a str),
}

/// The checks every message passes before its own fields are read: size, strict JSON, the
/// context, an `@type` that `spec_of` knows, and no meaning-changing keys. Returns the value and
/// the clause of its type.
pub(crate) fn read(
    body: &[u8],
    limits: Limits,
    protocol: Protocol,
    spec_of: fn(&str) -> Option<SpecRef>,
    keys: Keys,
) -> Result<(Value, SpecRef), Refusal> {
    if body.len() > limits.max_message_bytes {
        return Err(Refusal::new(
            Code::TooLarge,
            format!("the body has {} bytes, the limit is {}", body.len(), limits.max_message_bytes),
        )
        .within(protocol));
    }
    let value = parse_strict(body).map_err(|e| Refusal::new(Code::Json, e).within(protocol))?;
    let Value::Object(map) = &value else {
        return Err(Refusal::new(Code::Json, "the body is not a JSON object").within(protocol));
    };
    let echo = |r: Refusal| echoing(map, r.within(protocol));
    check_context(map).map_err(echo)?;
    let ty = match map.get("@type") {
        Some(Value::String(t)) => t.as_str(),
        Some(_) => return Err(echo(Refusal::new(Code::Type, "`@type` must be a string").at("/@type"))),
        None => return Err(echo(Refusal::new(Code::Type, "`@type` is missing").at("/@type"))),
    };
    let what = match protocol {
        Protocol::Negotiation => "a contract negotiation message",
        Protocol::Transfer => "a transfer process message",
        Protocol::Catalog | Protocol::Version => "a catalog document of this kind",
    };
    let Some(spec) = spec_of(ty) else {
        return Err(echo(Refusal::new(Code::Type, format!("`{ty}` is not {what}")).at("/@type")));
    };
    scan(&value, &mut String::new(), true, keys).map_err(|r| echo(r.citing(spec)))?;
    Ok((value, spec))
}

/// Remembers the pids the body carries, for the peer's error body.
pub(crate) fn echoing(map: &Map<String, Value>, r: Refusal) -> Refusal {
    let pid = |key: &str| match map.get(key) {
        Some(Value::String(s)) => Some(s.as_str()),
        _ => None,
    };
    r.echoing(pid("providerPid"), pid("consumerPid"))
}

pub(crate) fn check_context(map: &Map<String, Value>) -> Result<(), Refusal> {
    let ok = match map.get("@context") {
        Some(Value::String(s)) => s == CONTEXT,
        Some(Value::Array(items)) => {
            matches!(items.as_slice(), [Value::String(s)] if s == CONTEXT)
        }
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(Refusal::new(Code::Context, format!("`@context` must be exactly [\"{CONTEXT}\"]"))
            .at("/@context"))
    }
}

pub(crate) fn callback(f: &Fields<'_>, key: &str, spec: SpecRef) -> Result<Option<CallbackUrl>, Refusal> {
    let Some(raw) = f.opt_string(key)? else {
        return Ok(None);
    };
    CallbackUrl::parse(raw)
        .map(Some)
        .map_err(|e| Refusal::new(Code::CallbackInvalid, e.to_string()).at(format!("/{key}")).citing(spec))
}
