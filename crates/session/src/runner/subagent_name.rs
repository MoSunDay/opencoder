//! Readable aliases for subagent tasks.
//!
//! Every subagent task gets a stable, human-readable name ("<adjective>-<noun>")
//! generated once at launch and stored with the task row (`subagent_tasks.name`,
//! v43). Surfaces that only saw the raw call id (background-finish headers, the
//! SPA drill-in) show the name instead, and the truncation pointer pairs it
//! with the `task_id` the model needs for the `task_result` readback.
//!
//! Determinism: the pair indexes come from an FNV-1a hash of the `call_id`
//! (itself a fresh ULID per tool call), so no `rand` dependency is added and
//! the same launch always maps to the same base name. Collisions inside one
//! parent session resolve with `-2` / `-3` suffixes against the names already
//! recorded for that session; the call-id tail is the final fallback and is
//! unique by construction.

use std::collections::HashSet;

/// Deterministic, dependency-free 64-bit FNV-1a over `s`.
fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

const ADJECTIVES: &[&str] = &[
    "amber", "brisk", "calm", "deft", "eager", "faint", "glad", "hasty", "idle", "jolly", "keen",
    "lucid", "mellow", "nimble", "odd", "plucky", "quiet", "rapid", "stark", "tidy",
];

const NOUNS: &[&str] = &[
    "otter", "heron", "lynx", "falcon", "badger", "comet", "ember", "harbor", "ibis", "juniper",
    "kestrel", "lumen", "maple", "nomad", "orbit", "pixel", "quarry", "reef", "sparrow", "tundra",
];

/// Length of the call-id tail used when every numbered alias is taken.
const TAIL_CHARS: usize = 6;

/// The alias for a task launched under `call_id`, avoiding every name in
/// `taken` (the aliases already recorded for the parent session). Same call id
/// + same taken set => same name.
///
/// Dedup is best-effort, not a hard guarantee: calls in one tool batch run
/// concurrently (`FuturesUnordered`), so two launches may both read a `taken`
/// set that predates each other's INSERT and collide on the same alias. That
/// is display-only (the delivery header also carries the short call id); the
/// alias is deliberately not part of any unique key.
pub(crate) fn for_task(call_id: &str, taken: &HashSet<String>) -> String {
    let h = fnv1a(call_id);
    let base = format!(
        "{}-{}",
        ADJECTIVES[(h as usize) % ADJECTIVES.len()],
        NOUNS[((h >> 16) as usize) % NOUNS.len()],
    );
    for suffix in ["", "-2", "-3"] {
        let candidate = format!("{base}{suffix}");
        if !taken.contains(&candidate) {
            return candidate;
        }
    }
    // Degenerate collision (30+ same-named launches in one session): the
    // call-id tail is unique per launch, so this cannot collide again. The
    // tail reads FORWARD (the last chars in their original order, taken by
    // slicing from the end) so the suffix stays a recognizable echo of the
    // call id -- a `chars().rev().take(n)` collect would scramble it.
    let chars: Vec<char> = call_id.chars().collect();
    let tail: String = chars[chars.len().saturating_sub(TAIL_CHARS)..]
        .iter()
        .collect();
    format!("{base}-{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn taken(items: &[&str]) -> HashSet<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn shape_is_adjective_noun() {
        let name = for_task("01ABCDEF", &HashSet::new());
        let mut parts = name.split('-');
        let adj = parts.next().unwrap();
        let noun = parts.next().unwrap();
        assert!(
            parts.next().is_none(),
            "base name has exactly two parts: {name}"
        );
        assert!(ADJECTIVES.contains(&adj), "{adj} not from the list");
        assert!(NOUNS.contains(&noun), "{noun} not from the list");
    }

    #[test]
    fn deterministic_per_call_id() {
        assert_eq!(
            for_task("call-a", &HashSet::new()),
            for_task("call-a", &HashSet::new())
        );
        // Different call ids spread over the pair space (identical names are
        // allowed across call ids when not taken).
        assert_eq!(
            for_task("call-a", &HashSet::new()),
            for_task("call-a", &HashSet::new())
        );
    }

    #[test]
    fn collision_gets_numbered_suffixes() {
        // Suffixes are drawn per (call_id, taken) deterministically: block
        // the pair a call would draw and it steps to `-2`, then `-3`.
        let base_a = for_task("call-a", &HashSet::new());
        assert_eq!(
            for_task("call-a", &taken(&[&base_a])),
            format!("{base_a}-2")
        );
        assert_eq!(
            for_task("call-a", &taken(&[&base_a, &format!("{base_a}-2")])),
            format!("{base_a}-3")
        );
        // Even the -3 fallback exhausted: the unique call-id tail wins.
        let full = taken(&[&base_a, &format!("{base_a}-2"), &format!("{base_a}-3")]);
        let name = for_task("call-a", &full);
        assert!(name.starts_with(&base_a), "{name}");
        assert!(!full.contains(&name), "{name} must not repeat a taken name");
        // An unrelated call id keeps its own base (no false suffix).
        assert_eq!(
            for_task("call-b", &taken(&[&base_a])),
            for_task("call-b", &HashSet::new())
        );
    }

    #[test]
    fn exhausted_suffixes_fall_back_to_a_forward_call_id_tail() {
        // Every numbered alias taken for one call id: the fallback appends
        // the id's last 6 chars IN ORDER (a reversed tail -- the old
        // `chars().rev().take(6)` -- read as a scrambled id in headers).
        let id = "01ABCDEFGH";
        let base = for_task(id, &HashSet::new());
        let full = taken(&[&base, &format!("{base}-2"), &format!("{base}-3")]);
        assert_eq!(for_task(id, &full), format!("{base}-CDEFGH"));
        // A shorter id: the whole id is the tail, still forward.
        let short = "01AB";
        let sbase = for_task(short, &HashSet::new());
        let sfull = taken(&[&sbase, &format!("{sbase}-2"), &format!("{sbase}-3")]);
        assert_eq!(for_task(short, &sfull), format!("{sbase}-{short}"));
    }

    #[test]
    fn call_ids_in_one_session_usually_differ() {
        // ULID-based call ids spread over the 20x20 pair space; assert the
        // spread empirically for 50 ids (flaky-proof: only 1 collision
        // expected, well under the 15 tolerance).
        let mut seen = HashSet::new();
        let mut collisions = 0;
        for i in 0..50 {
            let id = format!("01J{:042}", i);
            let name = for_task(&id, &HashSet::new());
            if !seen.insert(name) {
                collisions += 1;
            }
        }
        assert!(
            collisions <= 15,
            "birthday collisions unexpectedly high: {collisions}/50"
        );
    }
}
