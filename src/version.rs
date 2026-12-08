//! The version document every connector serves at [`PATH`] `[DSP §4.3]`: which protocol
//! versions it speaks, where, and how it authenticates.
//!
//! The document is public by definition — no authentication, no `@context` — so this crate
//! writes only 2025-1 entries over HTTPS and, reading a peer's, selects only those.
//!
//! ```
//! use dataspace::version::{Auth, ProtocolVersion, VersionDocument};
//!
//! // Provider: served unauthenticated at GET /.well-known/dspace-version.
//! let doc = VersionDocument::new(
//!     ProtocolVersion::new("/dsp/2025-1").with_auth(Auth::new("DCP", "1.0").with_profile("vc20-bssl/jwt")),
//! );
//! let body = doc.encode();
//!
//! // Consumer: the base address of the peer's 2025-1 endpoint, or end the exchange.
//! let peer = VersionDocument::decode(body.as_bytes(), &Default::default())?;
//! let entry = peer.supported().next().expect("the peer speaks 2025-1 over HTTPS");
//! let base = entry.base(&"https://provider.example".parse()?).expect("an absolute path");
//! assert_eq!(base.as_str(), "https://provider.example/dsp/2025-1");
//! # Ok::<(), Box<dyn core::error::Error>>(())
//! ```

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use serde_json::{Map, Value};

use crate::callback::CallbackUrl;
use crate::refusal::{Code, Protocol, Refusal, clause};
use crate::wire::{Fields, Limits, parse_strict};

/// Where the version document is served, relative to the connector's root `[DSP §4.3]`.
pub const PATH: &str = "/.well-known/dspace-version";

/// The version this crate speaks.
pub const VERSION: &str = "2025-1";

/// The binding this crate speaks.
pub const BINDING: &str = "HTTPS";

/// A version document: one entry per version and endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionDocument {
    entries: Vec<ProtocolVersion>,
}

/// One entry of a version document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtocolVersion {
    version: String,
    path: String,
    binding: String,
    service_id: Option<String>,
    identifier_type: Option<String>,
    auth: Option<Auth>,
}

/// How an endpoint authenticates: `auth` of an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Auth {
    protocol: String,
    version: String,
    profile: Vec<String>,
}

impl Auth {
    /// An authentication protocol and its version, for example `DCP` `1.0`.
    pub fn new(protocol: impl Into<String>, version: impl Into<String>) -> Self {
        Self { protocol: protocol.into(), version: version.into(), profile: Vec::new() }
    }

    /// Adds a profile of the protocol.
    #[must_use]
    pub fn with_profile(mut self, profile: impl Into<String>) -> Self {
        self.profile.push(profile.into());
        self
    }

    /// `protocol`.
    pub fn protocol(&self) -> &str {
        &self.protocol
    }

    /// `version`.
    pub fn version(&self) -> &str {
        &self.version
    }

    /// `profile`.
    pub fn profile(&self) -> &[String] {
        &self.profile
    }
}

impl ProtocolVersion {
    /// A 2025-1 HTTPS endpoint at `path`, relative to the connector's root, such as
    /// `/dsp/2025-1`.
    pub fn new(path: impl Into<String>) -> Self {
        Self {
            version: VERSION.into(),
            path: path.into(),
            binding: BINDING.into(),
            service_id: None,
            identifier_type: None,
            auth: None,
        }
    }

    /// Sets `serviceId`: the data service of the catalog this endpoint is.
    #[must_use]
    pub fn with_service_id(mut self, id: impl Into<String>) -> Self {
        self.service_id = Some(id.into());
        self
    }

    /// Sets `identifierType`, for example `did:web`.
    #[must_use]
    pub fn with_identifier_type(mut self, kind: impl Into<String>) -> Self {
        self.identifier_type = Some(kind.into());
        self
    }

    /// Sets `auth`.
    #[must_use]
    pub fn with_auth(mut self, auth: Auth) -> Self {
        self.auth = Some(auth);
        self
    }

    /// `version`.
    pub fn version(&self) -> &str {
        &self.version
    }

    /// `path`.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// `binding`.
    pub fn binding(&self) -> &str {
        &self.binding
    }

    /// `serviceId`.
    pub fn service_id(&self) -> Option<&str> {
        self.service_id.as_deref()
    }

    /// `identifierType`.
    pub fn identifier_type(&self) -> Option<&str> {
        self.identifier_type.as_deref()
    }

    /// `auth`.
    pub fn auth(&self) -> Option<&Auth> {
        self.auth.as_ref()
    }

    /// Whether this crate speaks this entry: version 2025-1 over HTTPS.
    pub fn is_supported(&self) -> bool {
        self.version == VERSION && self.binding == BINDING
    }

    /// The protocol base address of this entry on the connector at `root`: `root` followed
    /// by the path. `None` when the path is not absolute (`/…`) or the result is not a
    /// valid address — a path cannot move the request to another host.
    pub fn base(&self, root: &CallbackUrl) -> Option<CallbackUrl> {
        if !self.path.starts_with('/') || self.path.starts_with("//") {
            return None;
        }
        let mut url = String::from(root.as_str());
        url.push_str(&self.path);
        CallbackUrl::parse(&url).ok()
    }

    fn from_json(f: &Fields<'_>) -> Result<Self, Refusal> {
        let auth = if f.get("auth").is_some() {
            let a = f.object("auth")?;
            Some(Auth {
                protocol: a.string("protocol")?.into(),
                version: a.string("version")?.into(),
                profile: strings(&a, "profile")?,
            })
        } else {
            None
        };
        Ok(Self {
            version: f.string("version")?.into(),
            path: f.string("path")?.into(),
            binding: f.string("binding")?.into(),
            service_id: f.opt_string("serviceId")?.map(String::from),
            identifier_type: f.opt_string("identifierType")?.map(String::from),
            auth,
        })
    }

    fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("version".into(), self.version.as_str().into());
        m.insert("path".into(), self.path.as_str().into());
        m.insert("binding".into(), self.binding.as_str().into());
        if let Some(s) = &self.service_id {
            m.insert("serviceId".into(), s.as_str().into());
        }
        if let Some(s) = &self.identifier_type {
            m.insert("identifierType".into(), s.as_str().into());
        }
        if let Some(a) = &self.auth {
            let mut am = Map::new();
            am.insert("protocol".into(), a.protocol.as_str().into());
            am.insert("version".into(), a.version.as_str().into());
            if !a.profile.is_empty() {
                am.insert(
                    "profile".into(),
                    Value::Array(a.profile.iter().map(|p| p.as_str().into()).collect()),
                );
            }
            m.insert("auth".into(), Value::Object(am));
        }
        Value::Object(m)
    }
}

impl VersionDocument {
    /// A document with its first entry.
    pub fn new(entry: ProtocolVersion) -> Self {
        Self { entries: alloc::vec![entry] }
    }

    /// Adds an entry.
    #[must_use]
    pub fn with(mut self, entry: ProtocolVersion) -> Self {
        self.entries.push(entry);
        self
    }

    /// Every entry, as written.
    pub fn entries(&self) -> &[ProtocolVersion] {
        &self.entries
    }

    /// The entries this crate speaks — 2025-1 over HTTPS — in document order. None: there is
    /// no endpoint to talk to, and the caller ends the exchange.
    pub fn supported(&self) -> impl Iterator<Item = &ProtocolVersion> {
        self.entries.iter().filter(|e| e.is_supported())
    }

    /// The JSON body of `GET` [`PATH`].
    pub fn encode(&self) -> String {
        let mut m = Map::new();
        m.insert(
            "protocolVersions".into(),
            Value::Array(self.entries.iter().map(ProtocolVersion::to_json).collect()),
        );
        Value::Object(m).to_string()
    }

    /// Reads a peer's version document.
    ///
    /// # Errors
    ///
    /// `decode.too-large`, `decode.json` (not a JSON object, or a repeated key) and
    /// `decode.field` (no non-empty `protocolVersions`, an entry without `version`, `path`
    /// or `binding`), citing `[DSP §4.3]`.
    pub fn decode(body: &[u8], limits: &Limits) -> Result<Self, Refusal> {
        let refuse = |r: Refusal| r.within(Protocol::Version);
        if body.len() > limits.max_message_bytes {
            return Err(refuse(Refusal::new(
                Code::TooLarge,
                alloc::format!(
                    "the body has {} bytes, the limit is {}",
                    body.len(),
                    limits.max_message_bytes
                ),
            )));
        }
        let value = parse_strict(body).map_err(|e| refuse(Refusal::new(Code::Json, e)))?;
        let Value::Object(map) = &value else {
            return Err(refuse(Refusal::new(Code::Json, "the body is not a JSON object")));
        };
        let f = Fields::root(map, clause::VERSIONS);
        let items = f
            .array("protocolVersions")
            .map_err(refuse)?
            .ok_or_else(|| refuse(f.refuse("protocolVersions", "is missing")))?;
        if items.is_empty() {
            return Err(refuse(f.refuse("protocolVersions", "must list at least one version")));
        }
        let entries = items
            .iter()
            .enumerate()
            .map(|(i, v)| {
                ProtocolVersion::from_json(&f.object_at(&alloc::format!("protocolVersions/{i}"), v)?)
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(refuse)?;
        Ok(Self { entries })
    }
}

fn strings(f: &Fields<'_>, key: &str) -> Result<Vec<String>, Refusal> {
    let Some(items) = f.array(key)? else {
        return Ok(Vec::new());
    };
    items
        .iter()
        .enumerate()
        .map(|(i, v)| match v {
            Value::String(s) => Ok(s.clone()),
            _ => Err(f.refuse_at(&alloc::format!("{key}/{i}"), "must be a string")),
        })
        .collect()
}
