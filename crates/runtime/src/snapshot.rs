//! Fast scene snapshots for undo / redo and Play mode on big scenes.
//!
//! A snapshot is the scene's RON text, byte for byte what
//! [`save_scene_to_string`](crate::scene::save_scene_to_string) produces.
//! [`SnapshotCache`] keeps every entity's part of that text and re-serializes
//! only the entities whose saved components changed since the previous
//! snapshot (Bevy change ticks, plus the archetype to catch added or removed
//! components), so an edit in a 20 000-object scene costs one entity's worth of
//! serialization instead of the whole scene.
//!
//! A [`Snapshot`] keeps that text as one shared piece per entity: pieces of
//! entities that did not change are the same allocation as in the snapshot
//! before, so a long undo history costs about what changed per step instead of
//! a copy of the whole scene (2.8 MB per step for 3 700 objects before).
//!
//! [`restore_changed`] goes the other way: it re-applies only the entities whose
//! text differs from the live scene, and reports `None` when a full
//! [`restore_snapshot`](crate::scene::restore_snapshot) is needed (entities that
//! must be re-created, or a changed hierarchy order).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bevy::ecs::archetype::ArchetypeId;
use bevy::ecs::change_detection::Tick;
use bevy::ecs::component::ComponentId;
use bevy::ecs::entity::{EntityHashMap, EntityHashSet};
use bevy::prelude::*;

use crate::scene::{self, SceneComponentRegistry};

/// The text around the entities of a serialized scene.
const HEADER: &str = "(\n  resources: {},\n  entities: {\n";
const FOOTER: &str = "  },\n)";

#[derive(Default)]
pub struct SnapshotCache {
    entries: EntityHashMap<Cached>,
    /// World change tick when the cached texts were taken.
    taken_at: Option<Tick>,
}

struct Cached {
    archetype: ArchetypeId,
    text: Arc<str>,
}

/// A scene snapshot: the scene's RON text as one shared piece per entity (see
/// the module docs). [`Snapshot::text`] gives the text, byte for byte what
/// `save_scene_to_string` writes. Equal snapshots have equal text; comparing
/// shared pieces is a pointer check.
#[derive(Clone, Debug, Default)]
pub struct Snapshot(Repr);

#[derive(Clone, Debug)]
enum Repr {
    /// One piece per entity, between [`HEADER`] and [`FOOTER`].
    Parts(Vec<Arc<str>>),
    /// Text without that layout (an empty scene, or not a scene).
    Text(Arc<str>),
}

impl Default for Repr {
    fn default() -> Self {
        Repr::Text(Arc::from(""))
    }
}

impl Snapshot {
    /// From scene text (split per entity when it has the usual layout).
    pub fn from_text(text: &str) -> Self {
        match split(text) {
            Some(parts) => Snapshot(Repr::Parts(parts.into_iter().map(|(_, p)| Arc::from(p)).collect())),
            None => Snapshot(Repr::Text(Arc::from(text))),
        }
    }

    /// The scene text.
    pub fn text(&self) -> String {
        match &self.0 {
            Repr::Parts(parts) => assemble(parts.iter().map(|p| &**p)),
            Repr::Text(t) => t.to_string(),
        }
    }

    fn pieces(&self) -> &[Arc<str>] {
        match &self.0 {
            Repr::Parts(parts) => parts,
            Repr::Text(t) => std::slice::from_ref(t),
        }
    }
}

/// Bytes of text `snaps` hold together beyond `base`, each shared piece
/// counted once (what an undo history costs on top of the live scene). Pass
/// neighbours in order (newest undo step first): a piece that is the same
/// allocation as the previous snapshot's at the same place is skipped without
/// hashing, so this stays cheap on big histories.
pub fn held_bytes<'a>(snaps: impl IntoIterator<Item = &'a Snapshot>, base: &Snapshot) -> usize {
    let mut seen: HashSet<*const u8> = base.pieces().iter().map(|p| p.as_ptr()).collect();
    let mut prev = base.pieces();
    let mut total = 0;
    for s in snaps {
        let pieces = s.pieces();
        for (i, p) in pieces.iter().enumerate() {
            if prev.get(i).is_some_and(|q| Arc::ptr_eq(p, q)) {
                continue;
            }
            if seen.insert(p.as_ptr()) {
                total += p.len();
            }
        }
        prev = pieces;
    }
    total
}

impl PartialEq for Snapshot {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            // Same split rule on both sides, so equal pieces <=> equal text.
            (Repr::Parts(a), Repr::Parts(b)) => a == b,
            _ => self.text() == other.text(),
        }
    }
}

impl Eq for Snapshot {}

impl SnapshotCache {
    /// Forget everything (the next snapshot serializes the whole scene).
    pub fn clear(&mut self) {
        self.entries.clear();
        self.taken_at = None;
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Split a serialized scene into (entity bits, text) parts, one per entity.
/// `None` if the text doesn't have the expected layout.
pub fn split(text: &str) -> Option<Vec<(u64, &str)>> {
    let body = text.strip_prefix(HEADER)?.strip_suffix(FOOTER)?;
    let mut parts: Vec<(u64, &str)> = Vec::new();
    let mut current: Option<(u64, usize)> = None;
    let mut offset = 0;
    for line in body.split_inclusive('\n') {
        // Entity lines are the only ones indented by exactly four spaces that
        // start with a digit: `    4294966818: (`.
        if let Some(rest) = line.strip_prefix("    ")
            && rest.starts_with(|c: char| c.is_ascii_digit())
            && let Some(id) = rest.trim_end().strip_suffix(": (")
        {
            let id: u64 = id.parse().ok()?;
            if let Some((prev, start)) = current {
                parts.push((prev, &body[start..offset]));
            }
            current = Some((id, offset));
        } else if current.is_none() {
            return None;
        }
        offset += line.len();
    }
    if let Some((prev, start)) = current {
        parts.push((prev, &body[start..]));
    }
    Some(parts)
}

fn assemble<'a>(parts: impl Iterator<Item = &'a str>) -> String {
    let parts: Vec<&str> = parts.collect();
    let mut out = String::with_capacity(HEADER.len() + FOOTER.len() + parts.iter().map(|p| p.len()).sum::<usize>());
    out.push_str(HEADER);
    for p in parts {
        out.push_str(p);
    }
    out.push_str(FOOTER);
    out
}

fn scene_component_ids(world: &World) -> Vec<ComponentId> {
    world
        .resource::<SceneComponentRegistry>()
        .entries
        .iter()
        .filter_map(|e| world.components().get_id(e.type_id))
        .collect()
}

/// The scene's snapshot (its text is what `save_scene_to_string` writes),
/// re-serializing only what changed since the previous call with this cache;
/// unchanged entities share their piece with the previous snapshot.
pub fn snapshot(world: &mut World, cache: &mut SnapshotCache) -> Result<Snapshot, String> {
    let entities = scene::collect_scene_entities(world);
    if entities.is_empty() {
        cache.clear();
        return scene::serialize_entities(world, &entities).map(|t| Snapshot::from_text(&t));
    }
    let ids = scene_component_ids(world);
    let this_run = world.read_change_tick();
    let dirty: Vec<Entity> = entities
        .iter()
        .copied()
        .filter(|&e| {
            let (Some(cached), Some(taken_at)) = (cache.entries.get(&e), cache.taken_at) else { return true };
            let er = world.entity(e);
            er.archetype().id() != cached.archetype
                || ids
                    .iter()
                    .any(|&id| er.get_change_ticks_by_id(id).is_some_and(|t| t.is_changed(taken_at, this_run)))
        })
        .collect();
    if !dirty.is_empty() {
        let text = scene::serialize_entities(world, &dirty)?;
        let parts = split(&text).ok_or("unexpected scene text layout")?;
        if parts.len() != dirty.len() {
            cache.clear();
            return scene::serialize_entities(world, &entities).map(|t| Snapshot::from_text(&t));
        }
        for ((bits, part), &e) in parts.into_iter().zip(&dirty) {
            if bits != e.to_bits() {
                cache.clear();
                return scene::serialize_entities(world, &entities).map(|t| Snapshot::from_text(&t));
            }
            let archetype = world.entity(e).archetype().id();
            // Serialized again but unchanged (a change tick without a real change): keep sharing.
            if let Some(old) = cache.entries.get_mut(&e)
                && &*old.text == part
            {
                old.archetype = archetype;
                continue;
            }
            cache.entries.insert(e, Cached { archetype, text: Arc::from(part) });
        }
    }
    let live: EntityHashSet = entities.iter().copied().collect();
    cache.entries.retain(|e, _| live.contains(e));
    // Writes after this point carry a newer tick than `taken_at`.
    cache.taken_at = Some(world.increment_change_tick());
    Ok(Snapshot(Repr::Parts(entities.iter().map(|e| cache.entries[e].text.clone()).collect())))
}

/// The `ChildOf` line of an entity's text (its parent), if any.
fn parent_line(part: &str) -> Option<&str> {
    part.lines().find(|l| l.contains("::ChildOf\""))
}

/// Does `text` mention the entity id `id` as a whole number?
/// Despawn the scene entities that `want` doesn't have (created since it was
/// taken). False, without despawning anything, when one of `want`'s entities
/// now sits under such an entity (despawning would take it along).
fn despawn_new_entities(world: &mut World, want: &HashSet<u64>) -> bool {
    let live = scene::collect_scene_entities(world);
    let new: EntityHashSet = live.iter().copied().filter(|e| !want.contains(&e.to_bits())).collect();
    if new.is_empty() {
        return true;
    }
    let under_new = live.iter().filter(|e| !new.contains(*e)).any(|&e| {
        let mut parent = world.get::<ChildOf>(e).map(|c| c.parent());
        while let Some(p) = parent {
            if new.contains(&p) {
                return true;
            }
            parent = world.get::<ChildOf>(p).map(|c| c.parent());
        }
        false
    });
    if under_new {
        return false;
    }
    for e in live.iter().rev().filter(|e| new.contains(*e)) {
        if let Ok(ec) = world.get_entity_mut(*e) {
            ec.despawn();
        }
    }
    true
}

fn mentions(text: &str, id: &str) -> bool {
    text.match_indices(id).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + id.len()..].chars().next();
        !before.is_some_and(|c| c.is_ascii_digit()) && !after.is_some_and(|c| c.is_ascii_digit())
    })
}

/// Make the live scene equal to `target` by re-applying only the entities whose
/// text differs, re-creating entities that were deleted (with new ids) and
/// despawning entities `target` doesn't have (first, without serializing them:
/// what a game spawned while playing can be many objects holding run-time
/// asset handles). Returns target ids -> live entities, or `None` when a full
/// restore is needed: an entity that stays would need a new parent, the order
/// of the remaining entities differs, or an unchanged entity refers to a
/// re-created one. (Only the despawning may have happened then; the full
/// restore despawns those entities too.)
pub fn restore_changed(
    world: &mut World,
    target: &str,
    cache: &mut SnapshotCache,
) -> Result<Option<EntityHashMap<Entity>>, String> {
    let Some(want) = split(target) else { return Ok(None) };
    let want_ids: HashSet<u64> = want.iter().map(|(id, _)| *id).collect();
    if !despawn_new_entities(world, &want_ids) {
        return Ok(None);
    }
    let live_text = snapshot(world, cache)?.text();
    let Some(have) = split(&live_text) else { return Ok(None) };
    let have_map: HashMap<u64, &str> = have.iter().copied().collect();
    let missing: Vec<u64> = want.iter().map(|(id, _)| *id).filter(|id| !have_map.contains_key(id)).collect();

    // The entities both have must keep their order.
    let kept: Vec<u64> = have.iter().map(|(id, _)| *id).filter(|id| want_ids.contains(id)).collect();
    if kept.iter().ne(want.iter().map(|(id, _)| id).filter(|id| have_map.contains_key(id))) {
        return Ok(None);
    }
    let missing_text: Vec<String> = missing.iter().map(|id| id.to_string()).collect();
    let mut parts: Vec<&str> = Vec::new();
    for (id, part) in &want {
        let Some(old) = have_map.get(id) else {
            parts.push(part);
            continue;
        };
        if old == part {
            // Untouched entities must not point at re-created ones (their ids change).
            if missing_text.iter().any(|m| mentions(part, m)) {
                return Ok(None);
            }
            continue;
        }
        // A new parent changes `Children` lists: leave that to the full restore.
        if parent_line(part) != parent_line(old) {
            return Ok(None);
        }
        parts.push(part);
    }
    let mut map: EntityHashMap<Entity> = EntityHashMap::default();
    if !parts.is_empty() {
        // Every entity that stays keeps its id, so references to it resolve.
        let known: Vec<Entity> = kept.iter().filter_map(|id| Entity::try_from_bits(*id)).collect();
        map = scene::apply_entities(world, &assemble(parts.into_iter()), &known)?;
    }
    for (id, _) in &want {
        if let Some(e) = Entity::try_from_bits(*id) {
            map.entry(e).or_insert(e);
        }
    }
    // Roots in the target order (re-created ones get their old place back).
    let ordered: Vec<Entity> =
        want.iter().filter_map(|(id, _)| Entity::try_from_bits(*id).and_then(|e| map.get(&e).copied())).collect();
    scene::set_root_order(world, &ordered);
    // Re-created entities: put them (and their siblings) back in the target order.
    if !missing.is_empty() {
        let recreated: EntityHashSet = missing
            .iter()
            .filter_map(|id| Entity::try_from_bits(*id))
            .filter_map(|e| map.get(&e).copied())
            .collect();
        let parents: EntityHashSet =
            recreated.iter().filter_map(|e| world.get::<ChildOf>(*e).map(|c| c.parent())).collect();
        let ordered: Vec<Entity> = want
            .iter()
            .filter_map(|(id, _)| Entity::try_from_bits(*id).and_then(|e| map.get(&e).copied()))
            .filter(|e| recreated.contains(e) || world.get::<ChildOf>(*e).is_some_and(|c| parents.contains(&c.parent())))
            .collect();
        scene::rebuild_children(world, &ordered);
    }
    Ok(Some(map))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "(\n  resources: {},\n  entities: {\n    12: (\n      components: {\n        \"a::Name\": \"x\",\n      },\n    ),\n    34: (\n      components: {\n        \"bevy_ecs::hierarchy::ChildOf\": (12),\n      },\n    ),\n  },\n)";

    #[test]
    fn split_and_assemble_round_trip() {
        let parts = split(TEXT).unwrap();
        assert_eq!(parts.iter().map(|p| p.0).collect::<Vec<_>>(), vec![12, 34]);
        assert!(parts[0].1.starts_with("    12: (\n") && parts[0].1.ends_with("    ),\n"));
        assert_eq!(assemble(parts.iter().map(|p| p.1)), TEXT);
        assert_eq!(parent_line(parts[1].1).map(str::trim), Some("\"bevy_ecs::hierarchy::ChildOf\": (12),"));
    }

    #[test]
    fn snapshots_compare_by_text_and_share_pieces() {
        let a = Snapshot::from_text(TEXT);
        let b = Snapshot::from_text(TEXT);
        assert_eq!(a, b);
        assert_eq!(a.text(), TEXT);
        assert_eq!(held_bytes([&b], &a), TEXT.len() - HEADER.len() - FOOTER.len(), "separate allocations");
        let changed = "    34: (\n    ),\n";
        let shared = Snapshot(Repr::Parts(vec![a.pieces()[0].clone(), Arc::from(changed)]));
        assert_ne!(shared, a);
        assert_eq!(held_bytes([&shared], &a), changed.len(), "only the changed entity");
        assert_eq!(held_bytes([&shared, &shared.clone()], &a), changed.len(), "a shared piece counts once");
        let odd = Snapshot::from_text("(entities: {})");
        assert_eq!(odd.text(), "(entities: {})");
        assert_eq!(odd, Snapshot::from_text("(entities: {})"));
        assert_eq!(Snapshot::default().text(), "");
    }

    #[test]
    fn mentions_whole_numbers_only() {
        assert!(mentions("ChildOf\": (12),", "12"));
        assert!(!mentions("ChildOf\": (123),", "12"));
        assert!(!mentions("4294966818", "966818"));
    }

    #[test]
    fn split_rejects_other_layouts() {
        assert!(split("(entities: {})").is_none());
        assert!(split("(\n  resources: {},\n  entities: {\n      junk\n  },\n)").is_none());
    }
}
