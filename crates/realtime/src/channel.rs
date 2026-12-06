//! Channel names and the message envelope.

use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::RealtimeError;

/// Namespace of the personal channels `user:#<user_id>`, reserved for the
/// framework.
pub const USER_NAMESPACE: &str = "user";

/// Centrifugo's default `channel.max_length`.
const MAX_CHANNEL_LEN: usize = 255;
const MAX_NAMESPACE_LEN: usize = 64;

/// A channel `<namespace>:<id>`, validated.
///
/// ```
/// use fw_realtime::Channel;
///
/// let ch = Channel::new("posts", "0193f0aa-1234")?;
/// assert_eq!(ch.as_str(), "posts:0193f0aa-1234");
/// # Ok::<(), fw_realtime::RealtimeError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Channel {
    full: String,
    split: usize,
}

impl Channel {
    /// `id` may contain ASCII letters, digits, `_`, `-` and `.`.
    pub fn new(namespace: &str, id: impl fmt::Display) -> Result<Self, RealtimeError> {
        let id = id.to_string();
        if namespace == USER_NAMESPACE {
            return Err(RealtimeError::InvalidChannel(
                "the 'user' namespace is reserved; use Channel::user".into(),
            ));
        }
        validate_namespace(namespace).map_err(RealtimeError::InvalidChannel)?;
        if id.is_empty() || !id.bytes().all(is_id_byte) {
            return Err(RealtimeError::InvalidChannel(format!(
                "channel id '{id}' may only contain A-Z a-z 0-9 _ - ."
            )));
        }
        Self::build(namespace, &id)
    }

    /// The personal channel `user:#<user_id>` of a user.
    pub fn user(user_id: Uuid) -> Self {
        Self {
            full: format!("{USER_NAMESPACE}:#{user_id}"),
            split: USER_NAMESPACE.len(),
        }
    }

    /// Parses a full channel name, e.g. from a subscribe-token request.
    pub fn parse(raw: &str) -> Result<Self, RealtimeError> {
        let (namespace, id) = raw.split_once(':').ok_or_else(|| {
            RealtimeError::InvalidChannel("channel must have the form '<namespace>:<id>'".into())
        })?;
        if namespace == USER_NAMESPACE {
            let user_id = id
                .strip_prefix('#')
                .and_then(|u| u.parse::<Uuid>().ok())
                .ok_or_else(|| {
                    RealtimeError::InvalidChannel(
                        "user channels have the form 'user:#<uuid>'".into(),
                    )
                })?;
            return Ok(Self::user(user_id));
        }
        Self::new(namespace, id)
    }

    fn build(namespace: &str, id: &str) -> Result<Self, RealtimeError> {
        let full = format!("{namespace}:{id}");
        if full.len() > MAX_CHANNEL_LEN {
            return Err(RealtimeError::InvalidChannel(format!(
                "channel longer than {MAX_CHANNEL_LEN} characters"
            )));
        }
        Ok(Self {
            full,
            split: namespace.len(),
        })
    }

    pub fn namespace(&self) -> &str {
        &self.full[..self.split]
    }

    /// The part after `:`. For a user channel, `#<user_id>`.
    pub fn id(&self) -> &str {
        &self.full[self.split + 1..]
    }

    /// The user of a `user:#<id>` channel.
    pub fn user_id(&self) -> Option<Uuid> {
        if self.namespace() != USER_NAMESPACE {
            return None;
        }
        self.id().strip_prefix('#')?.parse().ok()
    }

    pub fn as_str(&self) -> &str {
        &self.full
    }
}

impl fmt::Display for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.full)
    }
}

impl TryFrom<String> for Channel {
    type Error = RealtimeError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<Channel> for String {
    fn from(channel: Channel) -> Self {
        channel.full
    }
}

fn is_id_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')
}

/// `[a-z][a-z0-9_]*`, 2 to 64 characters.
pub fn validate_namespace(name: &str) -> Result<(), String> {
    let mut bytes = name.bytes();
    let valid = (2..=MAX_NAMESPACE_LEN).contains(&name.len())
        && matches!(bytes.next(), Some(b'a'..=b'z'))
        && bytes.all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_'));
    if valid {
        Ok(())
    } else {
        Err(format!(
            "namespace '{name}' must match [a-z][a-z0-9_]* with 2 to 64 characters"
        ))
    }
}

/// An event to publish: a name and its data.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    name: String,
    data: serde_json::Value,
}

impl Event {
    /// `name` is `<module>.<event>`, e.g. `posts.updated`.
    pub fn new(name: impl Into<String>, data: impl Serialize) -> Result<Self, RealtimeError> {
        let name = name.into();
        validate_event_name(&name)?;
        Ok(Self {
            name,
            data: serde_json::to_value(data)?,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn data(&self) -> &serde_json::Value {
        &self.data
    }

    /// The message clients receive.
    pub fn into_envelope(self, id: Uuid, ts: DateTime<Utc>) -> Envelope {
        Envelope {
            id,
            event: self.name,
            ts,
            data: self.data,
        }
    }
}

fn validate_event_name(name: &str) -> Result<(), RealtimeError> {
    let segments: Vec<&str> = name.split('.').collect();
    let segment_ok = |s: &&str| {
        let mut bytes = s.bytes();
        matches!(bytes.next(), Some(b'a'..=b'z'))
            && bytes.all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_'))
    };
    if name.len() <= 100 && segments.len() >= 2 && segments.iter().all(segment_ok) {
        Ok(())
    } else {
        Err(RealtimeError::InvalidEvent(format!(
            "event name '{name}' must have the form '<module>.<event>' in lowercase"
        )))
    }
}

/// What clients receive in every publication.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    /// Unique per event; also the Centrifugo idempotency key.
    pub id: Uuid,
    pub event: String,
    /// When the event was created.
    pub ts: DateTime<Utc>,
    pub data: serde_json::Value,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_and_parses_channels() {
        let ch = Channel::new("posts", "abc-1.2_3").unwrap();
        assert_eq!((ch.namespace(), ch.id()), ("posts", "abc-1.2_3"));
        assert_eq!(Channel::parse("posts:abc-1.2_3").unwrap(), ch);

        let user = Uuid::now_v7();
        let personal = Channel::user(user);
        assert_eq!(personal.as_str(), format!("user:#{user}"));
        assert_eq!(
            Channel::parse(personal.as_str()).unwrap().user_id(),
            Some(user)
        );
        assert_eq!(ch.user_id(), None);
    }

    #[test]
    fn rejects_invalid_channels() {
        for bad in [
            "posts",
            ":x",
            "Posts:x",
            "p:x",
            "posts:",
            "posts:a b",
            "posts:a#b",
            "posts:a:b",
        ] {
            assert!(Channel::parse(bad).is_err(), "{bad}");
        }
        assert!(
            Channel::new("user", "x").is_err(),
            "user namespace is reserved"
        );
        assert!(Channel::parse("user:#not-a-uuid").is_err());
        assert!(Channel::parse("user:abc").is_err());
        assert!(Channel::new("posts", "x".repeat(250)).is_err(), "too long");
    }

    #[test]
    fn events_have_module_names_and_serialize_as_envelope() {
        assert!(Event::new("posts", 1).is_err());
        assert!(Event::new("Posts.updated", 1).is_err());
        let event = Event::new("posts.updated", serde_json::json!({ "id": 7 })).unwrap();
        let id = Uuid::now_v7();
        let ts: DateTime<Utc> = "2027-01-01T00:00:00Z".parse().unwrap();
        let json = serde_json::to_value(event.into_envelope(id, ts)).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "id": id, "event": "posts.updated", "ts": "2027-01-01T00:00:00Z", "data": { "id": 7 }
            })
        );
    }
}
