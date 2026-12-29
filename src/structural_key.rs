//! Shared structural-key erasure for command and subscription lifecycle IDs.
//!
//! This implements the private helper described in RFC 0005 section 8.1 while
//! letting each ID apply the namespace rules required by its lifecycle model.

use std::any::{Any, TypeId, type_name};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// An owned, type-erased key with structural equality and hashing.
///
/// The default [`Eq`] and [`Hash`] implementations include the concrete key
/// type. Owners that already provide a type namespace may use the value-only
/// operations to avoid hashing the same type distinction twice.
#[derive(Clone)]
pub struct StructuralKey {
    inner: Arc<dyn ErasedStructuralKey>,
}

impl fmt::Debug for StructuralKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StructuralKey")
            .field("type", &self.type_name())
            .finish_non_exhaustive()
    }
}

impl StructuralKey {
    pub fn new<T>(value: T) -> Self
    where
        T: Eq + Hash + Send + Sync + 'static,
    {
        Self {
            inner: Arc::new(TypedStructuralKey(value)),
        }
    }

    pub fn type_name(&self) -> &'static str {
        self.inner.type_name()
    }

    /// Compares only the erased structural value.
    ///
    /// The erased implementation still downcasts safely before comparing. This
    /// operation is intended for an owner whose own namespace guarantees the
    /// concrete key type, such as a subscription source type and its associated
    /// `Key`.
    pub fn value_eq(&self, other: &Self) -> bool {
        self.inner.eq_erased(other.inner.as_ref())
    }

    /// Hashes only the erased structural value.
    ///
    /// The caller must provide the namespace that fixes the concrete key type.
    pub fn hash_value<H: Hasher>(&self, state: &mut H) {
        self.inner.hash_erased(state);
    }

    /// Whether this key is the one [`new`](Self::new) would erase `value`
    /// into, without erasing it.
    pub fn is<T>(&self, value: &T) -> bool
    where
        T: Eq + Hash + Send + Sync + 'static,
    {
        self.inner
            .as_any()
            .downcast_ref::<TypedStructuralKey<T>>()
            .is_some_and(|key| key.0 == *value)
    }

    fn type_id(&self) -> TypeId {
        self.inner.erased_type_id()
    }
}

impl PartialEq for StructuralKey {
    fn eq(&self, other: &Self) -> bool {
        self.type_id() == other.type_id() && self.value_eq(other)
    }
}

impl Eq for StructuralKey {}

impl Hash for StructuralKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.type_id().hash(state);
        self.hash_value(state);
    }
}

/// An ordered sequence of structural composition-boundary segments.
///
/// This implements the scope path described in RFC 0005 section 2.3.
/// Segments are stored **root-first**: index 0 is the outermost
/// composition boundary and the last element the innermost. A `scoped()`
/// call therefore *prepends* its segment, because scope boundaries apply
/// from the inside out — the innermost boundary qualifies an identity
/// first, and each enclosing boundary re-anchors the result one level
/// closer to the root.
///
/// Root-first order is what makes prefix selection read from the root:
/// [`starts_with`](Self::starts_with) compares leading segments, so a
/// teardown of an outer boundary selects everything beneath it (RFC 0013
/// section 3.1) and section 3.2's "`scoped(s)` prepends `s` to the
/// teardown prefix" is literal rather than reversed.
///
/// Path equality compares segment count and each segment in order, so
/// reversing two unequal segments changes identity while reversing two
/// equal segments preserves it. Hash values are an internal detail:
/// comparing two paths only needs to agree with itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ScopePath(Vec<StructuralKey>);

impl ScopePath {
    pub const fn empty() -> Self {
        Self(Vec::new())
    }

    /// Returns a new path with `scope` prepended before this path's
    /// existing segments, erasing it into a fresh [`StructuralKey`].
    pub fn prefixed<Scope>(&self, scope: Scope) -> Self
    where
        Scope: Eq + Hash + Send + Sync + 'static,
    {
        self.prefixed_key(StructuralKey::new(scope))
    }

    /// Returns a new path with an already-erased `segment` prepended.
    ///
    /// Lets a caller erase one scope value once and apply it to several ids
    /// sharing one composition boundary (for example a command's spawn key
    /// and every explicit cancel id), without requiring the scope type
    /// itself to be `Clone`.
    pub fn prefixed_key(&self, segment: StructuralKey) -> Self {
        let mut segments = Vec::with_capacity(self.0.len() + 1);
        segments.push(segment);
        segments.extend(self.0.iter().cloned());
        Self(segments)
    }

    /// Returns a new path with `segment` appended after this path's
    /// existing segments — one boundary further from the root.
    ///
    /// The live-instance report descends from the root and extends the path
    /// at each boundary it enters; the result is the path `prefixed` would
    /// build from the innermost segment outward.
    pub fn child(&self, segment: StructuralKey) -> Self {
        let mut segments = Vec::with_capacity(self.0.len() + 1);
        segments.extend(self.0.iter().cloned());
        segments.push(segment);
        Self(segments)
    }

    /// The segments, root first.
    pub fn segments(&self) -> &[StructuralKey] {
        &self.0
    }

    /// Whether this path lies under `prefix`, comparing leading segments
    /// from the root.
    ///
    /// This is the structural selection test RFC 0013 section 3.1 states:
    /// a teardown of `prefix` selects exactly the paths for which this
    /// returns `true`. A path is its own prefix, the empty path is a
    /// prefix of every path, and shorter, reordered, subset, and
    /// deeper-position paths are not selected.
    pub fn starts_with(&self, prefix: &Self) -> bool {
        self.0.len() >= prefix.0.len() && self.0[..prefix.0.len()] == prefix.0[..]
    }
}

trait ErasedStructuralKey: Send + Sync {
    fn as_any(&self) -> &dyn Any;
    fn erased_type_id(&self) -> TypeId;
    fn type_name(&self) -> &'static str;
    fn eq_erased(&self, other: &dyn ErasedStructuralKey) -> bool;
    fn hash_erased(&self, state: &mut dyn Hasher);
}

struct TypedStructuralKey<T>(T);

impl<T> ErasedStructuralKey for TypedStructuralKey<T>
where
    T: Eq + Hash + Send + Sync + 'static,
{
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn erased_type_id(&self) -> TypeId {
        TypeId::of::<T>()
    }

    fn type_name(&self) -> &'static str {
        type_name::<T>()
    }

    fn eq_erased(&self, other: &dyn ErasedStructuralKey) -> bool {
        other
            .as_any()
            .downcast_ref::<Self>()
            .is_some_and(|other| self.0 == other.0)
    }

    fn hash_erased(&self, mut state: &mut dyn Hasher) {
        self.0.hash(&mut state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::hash_map::DefaultHasher;

    fn hash(key: &StructuralKey) -> u64 {
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        hasher.finish()
    }

    fn hash_value(key: &StructuralKey) -> u64 {
        let mut hasher = DefaultHasher::new();
        key.hash_value(&mut hasher);
        hasher.finish()
    }

    #[test]
    fn equality_is_structural_and_type_sensitive() {
        assert_eq!(StructuralKey::new(7_u64), StructuralKey::new(7_u64));
        assert_ne!(StructuralKey::new(7_u64), StructuralKey::new(8_u64));
        assert_ne!(StructuralKey::new(7_u64), StructuralKey::new(7_i64));
        assert!(!StructuralKey::new(7_u64).value_eq(&StructuralKey::new(7_i64)));
    }

    #[test]
    fn a_key_is_the_value_it_was_erased_from_and_of_its_type() {
        assert!(StructuralKey::new(7_u64).is(&7_u64));
        assert!(!StructuralKey::new(7_u64).is(&8_u64));
        assert!(!StructuralKey::new(7_u64).is(&7_i64));
    }

    #[test]
    fn hash_collisions_do_not_make_distinct_values_equal() {
        #[derive(Eq, PartialEq)]
        struct Collision(u8);

        impl Hash for Collision {
            fn hash<H: Hasher>(&self, state: &mut H) {
                0_u8.hash(state);
            }
        }

        let first = StructuralKey::new(Collision(1));
        let second = StructuralKey::new(Collision(2));

        assert_eq!(hash(&first), hash(&second));
        assert_ne!(first, second);
    }

    #[test]
    fn value_only_hash_does_not_add_the_key_type_namespace() {
        #[derive(Eq, PartialEq)]
        struct First;

        #[derive(Eq, PartialEq)]
        struct Second;

        impl Hash for First {
            fn hash<H: Hasher>(&self, state: &mut H) {
                0_u8.hash(state);
            }
        }

        impl Hash for Second {
            fn hash<H: Hasher>(&self, state: &mut H) {
                0_u8.hash(state);
            }
        }

        assert_eq!(
            hash_value(&StructuralKey::new(First)),
            hash_value(&StructuralKey::new(Second))
        );
    }

    fn hash_path(path: &ScopePath) -> u64 {
        let mut hasher = DefaultHasher::new();
        path.hash(&mut hasher);
        hasher.finish()
    }

    #[test]
    fn empty_path_is_distinct_from_a_one_segment_path() {
        let empty = ScopePath::empty();
        let one = ScopePath::empty().prefixed(1_u64);

        assert_ne!(empty, one);
    }

    #[test]
    fn equal_segments_in_equal_order_are_equal() {
        let first = ScopePath::empty().prefixed(1_u64).prefixed(2_u64);
        let second = ScopePath::empty().prefixed(1_u64).prefixed(2_u64);

        assert_eq!(first, second);
        assert_eq!(hash_path(&first), hash_path(&second));
    }

    #[test]
    fn reversing_two_unequal_segments_changes_identity() {
        let forward = ScopePath::empty().prefixed(1_u64).prefixed(2_u64);
        let backward = ScopePath::empty().prefixed(2_u64).prefixed(1_u64);

        assert_ne!(forward, backward);
    }

    #[test]
    fn reversing_two_equal_segments_preserves_identity() {
        let forward = ScopePath::empty().prefixed(1_u64).prefixed(1_u64);
        let backward = ScopePath::empty().prefixed(1_u64).prefixed(1_u64);

        assert_eq!(forward, backward);
    }

    #[test]
    fn segment_type_differences_affect_equality() {
        let as_u64 = ScopePath::empty().prefixed(1_u64);
        let as_i64 = ScopePath::empty().prefixed(1_i64);

        assert_ne!(as_u64, as_i64);
    }

    #[test]
    fn hash_collisions_do_not_make_unequal_paths_equal() {
        #[derive(Eq, PartialEq)]
        struct Collision(u8);

        impl Hash for Collision {
            fn hash<H: Hasher>(&self, state: &mut H) {
                0_u8.hash(state);
            }
        }

        let first = ScopePath::empty().prefixed(Collision(1));
        let second = ScopePath::empty().prefixed(Collision(2));

        assert_eq!(hash_path(&first), hash_path(&second));
        assert_ne!(first, second);
    }

    #[test]
    fn prefixed_key_shares_one_erasure_across_paths() {
        let segment = StructuralKey::new(7_u64);
        let first = ScopePath::empty().prefixed_key(segment.clone());
        let second = ScopePath::empty().prefixed_key(segment);

        assert_eq!(first, second);
    }

    // Root-first storage: the *last* `prefixed` call names the outermost
    // boundary, so it lands at the head of the path and prefix selection
    // reads from there (RFC 0013 §3.1, §3.2).
    #[test]
    fn the_last_prefix_applied_becomes_the_selection_prefix() {
        let inner = ScopePath::empty().prefixed("field");
        let path = inner.prefixed("pane-1");
        let outer = ScopePath::empty().prefixed("pane-1");

        assert!(path.starts_with(&outer));
        assert!(!path.starts_with(&inner));
    }

    #[test]
    fn every_path_starts_with_the_empty_path_and_with_itself() {
        let path = ScopePath::empty().prefixed("field").prefixed("pane-1");

        assert!(path.starts_with(&ScopePath::empty()));
        assert!(path.starts_with(&path));
        assert!(ScopePath::empty().starts_with(&ScopePath::empty()));
    }

    #[test]
    fn a_shorter_or_reordered_path_is_not_selected_by_a_prefix() {
        let prefix = ScopePath::empty().prefixed("b").prefixed("a");
        let shorter = ScopePath::empty().prefixed("a");
        let reordered = ScopePath::empty().prefixed("a").prefixed("b");

        assert!(!shorter.starts_with(&prefix));
        assert!(!reordered.starts_with(&prefix));
    }

    #[test]
    fn a_prefix_match_is_positional_not_a_subset_test() {
        // "a" sits at a deeper position than the prefix requires.
        let deeper = ScopePath::empty().prefixed("a").prefixed("outer");
        let prefix = ScopePath::empty().prefixed("a");

        assert!(!deeper.starts_with(&prefix));
    }

    #[test]
    fn segment_type_differences_affect_prefix_selection() {
        let path = ScopePath::empty().prefixed(1_u64);
        let same_value_other_type = ScopePath::empty().prefixed(1_i64);

        assert!(!path.starts_with(&same_value_other_type));
    }
}
