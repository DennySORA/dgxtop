//! Immutable text for high-volume record fields (provenance driver, device
//! path and channel).
//!
//! Thousands of observations per second carry and clone these values:
//! clones share one allocation, and decoding shares repeated values
//! through a bounded per-thread cache. The JSON form is a plain string;
//! length rules stay with the owning type's `validate`.

use std::borrow::Borrow;
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashSet;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::ops::Deref;
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::identity::{IdentityVisitor, InternCache, intern};

/// Shared immutable text; see the module documentation.
///
/// Comparing looks at the allocation first: a value and its clones, and
/// everything one thread decoded, are the same without reading a byte. The
/// maps of the live state compare their keys thousands of times a second.
#[derive(Clone)]
pub struct SharedText(Arc<str>);

impl PartialEq for SharedText {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

impl Eq for SharedText {}

impl Ord for SharedText {
    fn cmp(&self, other: &Self) -> Ordering {
        if Arc::ptr_eq(&self.0, &other.0) {
            Ordering::Equal
        } else {
            self.0.cmp(&other.0)
        }
    }
}

impl PartialOrd for SharedText {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Hash for SharedText {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

impl SharedText {
    pub fn new(value: impl AsRef<str>) -> Self {
        Self(Arc::from(value.as_ref()))
    }

    /// An already shared string, without a copy.
    pub(crate) const fn of(value: Arc<str>) -> Self {
        Self(value)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Decoding path: one allocation per distinct value.
    fn decoded(value: &str) -> Result<Self, std::convert::Infallible> {
        thread_local! {
            static CACHE: InternCache = RefCell::new(HashSet::new());
        }
        intern(&CACHE, value, |_| Ok(()))
    }
}

impl Default for SharedText {
    fn default() -> Self {
        Self::new("")
    }
}

impl Deref for SharedText {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for SharedText {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for SharedText {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl From<&str> for SharedText {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for SharedText {
    fn from(value: String) -> Self {
        Self(Arc::from(value))
    }
}

impl From<Arc<str>> for SharedText {
    /// Wraps an already shared string without copying it.
    fn from(value: Arc<str>) -> Self {
        Self(value)
    }
}

impl From<&String> for SharedText {
    fn from(value: &String) -> Self {
        Self::new(value)
    }
}

impl From<SharedText> for String {
    fn from(value: SharedText) -> Self {
        value.0.to_string()
    }
}

impl PartialEq<str> for SharedText {
    fn eq(&self, other: &str) -> bool {
        &*self.0 == other
    }
}

impl PartialEq<&str> for SharedText {
    fn eq(&self, other: &&str) -> bool {
        &*self.0 == *other
    }
}

impl PartialEq<String> for SharedText {
    fn eq(&self, other: &String) -> bool {
        &*self.0 == other.as_str()
    }
}

impl fmt::Debug for SharedText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&*self.0, formatter)
    }
}

impl fmt::Display for SharedText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl Serialize for SharedText {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for SharedText {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(IdentityVisitor(Self::decoded, PhantomData))
    }
}
