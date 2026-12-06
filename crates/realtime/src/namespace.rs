//! Namespaces declared by modules, the policies deciding who may subscribe,
//! and the validated [`Namespaces`] registry.
//!
//! ```ignore
//! fn namespaces(&self) -> Vec<Namespace> {
//!     vec![Namespace::new("posts"), Namespace::new("chat").presence().history(50, Duration::from_secs(600))]
//! }
//!
//! fn channel_policies(&self, ctx: &Ctx) -> Vec<ChannelPolicy> {
//!     let db = ctx.db.clone();
//!     vec![
//!         ChannelPolicy::new("posts", move |principal, channel| {
//!             let db = db.clone();
//!             async move { Ok(repo::can_read(&db, channel.id(), principal.user_id()).await?.into()) }
//!         }),
//!         ChannelPolicy::permission("chat", perms::CHAT_READ),
//!     ]
//! }
//! ```

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use fw_kernel::AppError;
use fw_rbac::{Permission, Principal};
use serde_json::{Map, Value, json};

use crate::channel::{Channel, USER_NAMESPACE, validate_namespace};

type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;
type PolicyFn = dyn Fn(Principal, Channel) -> BoxFuture<Result<Decision, AppError>> + Send + Sync;

/// A Centrifugo channel namespace and its options. Presence and history are
/// off unless enabled.
#[derive(Debug, Clone)]
pub struct Namespace {
    name: &'static str,
    options: Map<String, Value>,
}

impl Namespace {
    pub fn new(name: &'static str) -> Self {
        let mut options = Map::new();
        // Publications are always the JSON envelope; anything else is a bug.
        options.insert("publication_data_format".into(), json!("json_object"));
        Self { name, options }
    }

    /// Online presence: who is subscribed.
    pub fn presence(self) -> Self {
        self.option("presence", true)
    }

    /// Join/leave messages, pushed to subscribers. Implies presence.
    pub fn join_leave(self) -> Self {
        self.presence()
            .option("join_leave", true)
            .option("force_push_join_leave", true)
    }

    /// Keeps the last `size` publications for `ttl`, and lets reconnecting
    /// clients recover the ones they missed.
    pub fn history(self, size: u32, ttl: Duration) -> Self {
        self.option("history_size", size)
            .option("history_ttl", format!("{}s", ttl.as_secs().max(1)))
            .option("force_recovery", true)
    }

    /// Any other Centrifugo namespace option, e.g. `("channel_regex", "^\\d+$")`.
    pub fn option(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.options.insert(key.to_string(), value.into());
        self
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    /// The namespace object of Centrifugo's `channel.namespaces`.
    pub fn to_centrifugo(&self) -> Value {
        let mut object = Map::new();
        object.insert("name".into(), json!(self.name));
        object.extend(self.options.clone());
        Value::Object(object)
    }

    fn user() -> Self {
        Self {
            name: USER_NAMESPACE,
            options: Map::new(),
        }
        .option("allow_user_limited_channels", true)
        .option("publication_data_format", "json_object")
    }
}

/// Outcome of a [`ChannelPolicy`]. `bool` converts into it.
///
/// A struct rather than `bool`, so that later versions can attach
/// subscription `info` or `data` without breaking policies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decision {
    allowed: bool,
}

impl Decision {
    pub fn allow() -> Self {
        Self { allowed: true }
    }

    pub fn deny() -> Self {
        Self { allowed: false }
    }

    pub fn is_allowed(&self) -> bool {
        self.allowed
    }
}

impl From<bool> for Decision {
    fn from(allowed: bool) -> Self {
        Self { allowed }
    }
}

/// Decides whether a signed-in user may subscribe to a channel of one
/// namespace. Asked again every time the subscription token is refreshed.
#[derive(Clone)]
pub struct ChannelPolicy {
    namespace: &'static str,
    check: Arc<PolicyFn>,
}

impl ChannelPolicy {
    pub fn new<F, Fut>(namespace: &'static str, check: F) -> Self
    where
        F: Fn(Principal, Channel) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Decision, AppError>> + Send + 'static,
    {
        Self {
            namespace,
            check: Arc::new(move |principal, channel| Box::pin(check(principal, channel))),
        }
    }

    /// Allowed when the user has `permission`.
    pub fn permission(namespace: &'static str, permission: Permission) -> Self {
        Self::new(
            namespace,
            move |principal: Principal, _channel| async move { Ok(principal.has(permission).into()) },
        )
    }

    /// Allowed for every signed-in user.
    pub fn signed_in(namespace: &'static str) -> Self {
        Self::new(namespace, |_principal, _channel| async {
            Ok(Decision::allow())
        })
    }

    pub fn namespace(&self) -> &'static str {
        self.namespace
    }

    pub async fn check(
        &self,
        principal: Principal,
        channel: Channel,
    ) -> Result<Decision, AppError> {
        (self.check)(principal, channel).await
    }
}

impl fmt::Debug for ChannelPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChannelPolicy")
            .field("namespace", &self.namespace)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum NamespaceError {
    #[error("{source_name}: {reason}")]
    InvalidName { source_name: String, reason: String },
    #[error("namespace 'user' is reserved for the framework ({0})")]
    Reserved(String),
    #[error("namespace '{name}' is declared by both '{first}' and '{second}'")]
    Duplicate {
        name: String,
        first: String,
        second: String,
    },
    #[error("'{source_name}' has a policy for undeclared namespace '{name}'")]
    UndeclaredPolicy { source_name: String, name: String },
    #[error("namespace '{0}' has more than one policy")]
    DuplicatePolicy(String),
}

/// Validated namespaces of the application, with their policies.
#[derive(Debug, Clone, Default)]
pub struct Namespaces {
    namespaces: Vec<Namespace>,
    policies: HashMap<&'static str, ChannelPolicy>,
}

impl Namespaces {
    /// `namespaces` and `policies` are `(module, item)` pairs.
    pub fn new<'a>(
        namespaces: impl IntoIterator<Item = (&'a str, Namespace)>,
        policies: impl IntoIterator<Item = (&'a str, ChannelPolicy)>,
    ) -> Result<Self, NamespaceError> {
        let mut owners: HashMap<&'static str, String> = HashMap::new();
        let mut list = Vec::new();
        for (source, namespace) in namespaces {
            let name = namespace.name;
            if name == USER_NAMESPACE {
                return Err(NamespaceError::Reserved(source.to_string()));
            }
            validate_namespace(name).map_err(|reason| NamespaceError::InvalidName {
                source_name: source.to_string(),
                reason,
            })?;
            if let Some(first) = owners.insert(name, source.to_string()) {
                return Err(NamespaceError::Duplicate {
                    name: name.to_string(),
                    first,
                    second: source.to_string(),
                });
            }
            list.push(namespace);
        }

        let mut seen = HashSet::new();
        let mut map = HashMap::new();
        for (source, policy) in policies {
            if !owners.contains_key(policy.namespace) {
                return Err(NamespaceError::UndeclaredPolicy {
                    source_name: source.to_string(),
                    name: policy.namespace.to_string(),
                });
            }
            if !seen.insert(policy.namespace) {
                return Err(NamespaceError::DuplicatePolicy(
                    policy.namespace.to_string(),
                ));
            }
            map.insert(policy.namespace, policy);
        }
        Ok(Self {
            namespaces: list,
            policies: map,
        })
    }

    pub fn policy(&self, namespace: &str) -> Option<&ChannelPolicy> {
        self.policies.get(namespace)
    }

    /// Declared namespaces, without the framework's `user`.
    pub fn names(&self) -> Vec<&'static str> {
        self.namespaces.iter().map(Namespace::name).collect()
    }

    /// Namespaces without a policy: clients cannot subscribe to them.
    pub fn without_policy(&self) -> Vec<&'static str> {
        self.names()
            .into_iter()
            .filter(|n| !self.policies.contains_key(n))
            .collect()
    }

    /// Centrifugo's `channel.namespaces`, `user` first.
    pub fn to_centrifugo(&self) -> Vec<Value> {
        std::iter::once(Namespace::user())
            .chain(self.namespaces.iter().cloned())
            .map(|n| n.to_centrifugo())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn namespace_options() {
        let ns = Namespace::new("chat")
            .join_leave()
            .history(50, Duration::from_secs(600))
            .option("channel_regex", "^\\d+$");
        assert_eq!(
            ns.to_centrifugo(),
            json!({
                "name": "chat",
                "publication_data_format": "json_object",
                "presence": true,
                "join_leave": true,
                "force_push_join_leave": true,
                "history_size": 50,
                "history_ttl": "600s",
                "force_recovery": true,
                "channel_regex": "^\\d+$",
            })
        );
        assert_eq!(
            Namespace::new("posts").to_centrifugo(),
            json!({ "name": "posts", "publication_data_format": "json_object" })
        );
    }

    #[test]
    fn registry_validation() {
        let ok = Namespaces::new(
            [
                ("posts", Namespace::new("posts")),
                ("feed", Namespace::new("feed")),
            ],
            [("posts", ChannelPolicy::signed_in("posts"))],
        )
        .unwrap();
        assert!(ok.policy("posts").is_some());
        assert_eq!(ok.without_policy(), vec!["feed"]);
        let names: Vec<Value> = ok
            .to_centrifugo()
            .into_iter()
            .map(|v| v["name"].clone())
            .collect();
        assert_eq!(names, vec![json!("user"), json!("posts"), json!("feed")]);
        assert_eq!(
            ok.to_centrifugo()[0]["allow_user_limited_channels"],
            json!(true)
        );

        let err = |ns: Vec<(&'static str, Namespace)>, p: Vec<(&'static str, ChannelPolicy)>| {
            Namespaces::new(ns, p).unwrap_err()
        };
        assert!(matches!(
            err(vec![("m", Namespace::new("user"))], vec![]),
            NamespaceError::Reserved(_)
        ));
        assert!(matches!(
            err(vec![("m", Namespace::new("Bad"))], vec![]),
            NamespaceError::InvalidName { .. }
        ));
        assert!(matches!(
            err(
                vec![("a", Namespace::new("x1")), ("b", Namespace::new("x1"))],
                vec![]
            ),
            NamespaceError::Duplicate { .. }
        ));
        assert!(matches!(
            err(vec![], vec![("m", ChannelPolicy::signed_in("nope"))]),
            NamespaceError::UndeclaredPolicy { .. }
        ));
        assert!(matches!(
            err(
                vec![("m", Namespace::new("x1"))],
                vec![
                    ("m", ChannelPolicy::signed_in("x1")),
                    ("m", ChannelPolicy::signed_in("x1"))
                ]
            ),
            NamespaceError::DuplicatePolicy(_)
        ));
    }
}
