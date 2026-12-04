//! Permissions declared in code.
//!
//! A permission is a code `resource:action`, e.g. `posts:update`. Modules
//! declare their permissions as constants and return them from
//! `Module::permissions`. At startup the framework writes them to
//! `fw.permissions`, where an admin can grant them to roles.
//!
//! ```
//! use fw_rbac::Permission;
//!
//! pub const CREATE: Permission =
//!     Permission::new("posts:create", "Create posts").granted_to_member();
//! pub const UPDATE: Permission = Permission::new("posts:update", "Edit own posts");
//! pub const UPDATE_ANY: Permission = Permission::new("posts:update_any", "Edit any post");
//! ```

use std::collections::HashMap;
use std::fmt;

/// Prefix reserved for the framework's own permissions.
pub const FRAMEWORK_PREFIX: &str = "fw.";

const MAX_CODE_LEN: usize = 100;

#[derive(Debug, Clone, Copy)]
pub struct Permission {
    code: &'static str,
    description: &'static str,
    member_default: bool,
}

impl Permission {
    pub const fn new(code: &'static str, description: &'static str) -> Self {
        Self {
            code,
            description,
            member_default: false,
        }
    }

    /// Grants the permission to the `member` role (every signed-in user) the
    /// first time it is registered. Later changes by an admin are kept: a
    /// permission removed from `member` is not granted again on restart.
    pub const fn granted_to_member(mut self) -> Self {
        self.member_default = true;
        self
    }

    pub const fn code(&self) -> &'static str {
        self.code
    }

    pub const fn description(&self) -> &'static str {
        self.description
    }

    pub const fn is_granted_to_member(&self) -> bool {
        self.member_default
    }
}

impl fmt::Display for Permission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code)
    }
}

/// Checks the format `resource:action`.
///
/// - `resource`: one or more segments separated by `.`, e.g. `posts` or `fw.users`
/// - `action`: one segment, e.g. `update_any`
/// - a segment starts with `a-z` and continues with `a-z`, `0-9` or `_`
/// - at most 100 characters
pub fn validate_code(code: &str) -> Result<(), &'static str> {
    if code.len() > MAX_CODE_LEN {
        return Err("longer than 100 characters");
    }
    let (resource, action) = code
        .split_once(':')
        .ok_or("must have the form 'resource:action'")?;
    if action.contains(':') {
        return Err("must contain exactly one ':'");
    }
    if !resource.split('.').all(is_segment) {
        return Err("resource must be lowercase segments separated by '.'");
    }
    if !is_segment(action) {
        return Err("action must be lowercase letters, digits or '_'");
    }
    Ok(())
}

fn is_segment(s: &str) -> bool {
    let mut bytes = s.bytes();
    matches!(bytes.next(), Some(b'a'..=b'z'))
        && bytes.all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_'))
}

/// Invalid permission declarations, detected before the application starts.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DeclarationError {
    #[error("permission '{code}' of module '{module}' is invalid: {reason}")]
    InvalidCode {
        module: String,
        code: String,
        reason: &'static str,
    },
    #[error("permission '{code}' of module '{module}' uses the reserved prefix 'fw.'")]
    ReservedPrefix { module: String, code: String },
    #[error("permission '{code}' is declared by both '{first}' and '{second}'")]
    Duplicate {
        code: String,
        first: String,
        second: String,
    },
}

/// Name of the source that declares the framework's own permissions.
pub const FRAMEWORK_SOURCE: &str = "fw";

/// Validates `(module name, permission)` pairs: format, reserved prefix and
/// uniqueness across modules.
pub fn check_declarations(declarations: &[(&str, Permission)]) -> Result<(), DeclarationError> {
    let mut owners: HashMap<&str, &str> = HashMap::new();
    for (module, permission) in declarations {
        let code = permission.code();
        if let Err(reason) = validate_code(code) {
            return Err(DeclarationError::InvalidCode {
                module: module.to_string(),
                code: code.to_string(),
                reason,
            });
        }
        if *module != FRAMEWORK_SOURCE && code.starts_with(FRAMEWORK_PREFIX) {
            return Err(DeclarationError::ReservedPrefix {
                module: module.to_string(),
                code: code.to_string(),
            });
        }
        if let Some(first) = owners.insert(code, module) {
            return Err(DeclarationError::Duplicate {
                code: code.to_string(),
                first: first.to_string(),
                second: module.to_string(),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_codes() {
        for code in [
            "posts:read",
            "posts:update_any",
            "fw.users:ban",
            "a1.b_2:c3",
        ] {
            assert_eq!(validate_code(code), Ok(()), "{code}");
        }
    }

    #[test]
    fn rejects_invalid_codes() {
        for code in [
            "",
            "posts",
            ":read",
            "posts:",
            "Posts:read",
            "posts:Read",
            "posts:read:x",
            "posts..x:read",
            "1posts:read",
            "posts:re-ad",
            "posts :read",
        ] {
            assert!(validate_code(code).is_err(), "{code}");
        }
        assert!(validate_code(&format!("a:{}", "b".repeat(100))).is_err());
    }

    #[test]
    fn detects_reserved_prefix_and_duplicates() {
        let p = Permission::new("fw.users:ban", "");
        assert!(check_declarations(&[("fw", p)]).is_ok());
        assert!(matches!(
            check_declarations(&[("posts", p)]),
            Err(DeclarationError::ReservedPrefix { .. })
        ));

        let q = Permission::new("posts:read", "");
        assert!(matches!(
            check_declarations(&[("posts", q), ("blog", q)]),
            Err(DeclarationError::Duplicate { .. })
        ));
    }
}
