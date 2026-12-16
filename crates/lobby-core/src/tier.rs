//! Pure roster tier lifecycle (PR2). No Tauri or COM types: the host
//! adapter applies the transitions this state machine decides.
//!
//! Invariants (Spike 01 measurements, DESIGN.md section 6):
//! - at most 1 Active and at most 2 Warm characters;
//! - Discarded is the default idle tier (profile stays on disk);
//! - Suspended is only a short grace tier before Discard;
//! - a Warm-cap demotion is always reported, never silent.

use std::collections::HashMap;

/// Maximum simultaneously Warm characters.
const MAX_WARM: usize = 2;

/// P1-1 invariant for the Proton slot-kick confirmation: the
/// Character holding the slot and the Character taking it must
/// be different, non-empty ids. A destructive confirmation is
/// never ambiguous about who loses the tunnel.
pub fn slot_kick_is_coherent(holder_id: &str, target_id: &str) -> bool {
    !holder_id.is_empty() && !target_id.is_empty() && holder_id != target_id
}
/// How long a Suspended character may stay suspended before it is
/// discarded. Suspended measured close to Normal RAM in Spike 01,
/// so the grace stays short.
pub const SUSPEND_GRACE_MS: u64 = 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tier {
    Active,
    Warm,
    Suspended,
    Discarded,
}

impl Tier {
    /// Text label shown in the roster; tier is never color-only.
    pub fn label(self) -> &'static str {
        match self {
            Tier::Active => "Active",
            Tier::Warm => "Warm",
            Tier::Suspended => "Suspended",
            Tier::Discarded => "Discarded",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub tier: Tier,
    /// Monotonic use counter; higher is more recently used.
    pub last_used: u64,
    /// Wall-clock ms when the entry entered Suspended, if it is.
    pub suspended_since_ms: Option<u64>,
}

/// A tier change the host must apply and the UI must surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transition {
    pub id: String,
    pub from: Tier,
    pub to: Tier,
    /// True when the cap forced this demotion; the UI notifies.
    pub demoted_by_cap: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RosterError {
    UnknownId(String),
    DuplicateId(String),
}

#[derive(Debug, Clone, Default)]
pub struct Roster {
    entries: Vec<Entry>,
    seq: u64,
}

impl Roster {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn tier_of(&self, id: &str) -> Option<Tier> {
        self.entries.iter().find(|e| e.id == id).map(|e| e.tier)
    }

    pub fn active_id(&self) -> Option<&str> {
        self.entries
            .iter()
            .find(|e| e.tier == Tier::Active)
            .map(|e| e.id.as_str())
    }

    fn warm_count(&self) -> usize {
        self.entries.iter().filter(|e| e.tier == Tier::Warm).count()
    }

    fn touch(&mut self, index: usize) {
        self.seq += 1;
        self.entries[index].last_used = self.seq;
    }

    fn index_of(&self, id: &str) -> Result<usize, RosterError> {
        self.entries
            .iter()
            .position(|e| e.id == id)
            .ok_or_else(|| RosterError::UnknownId(id.to_string()))
    }

    fn set_tier(
        &mut self,
        index: usize,
        to: Tier,
        now_ms: u64,
        demoted_by_cap: bool,
        out: &mut Vec<Transition>,
    ) {
        let entry = &mut self.entries[index];
        if entry.tier == to {
            return;
        }
        let from = entry.tier;
        entry.tier = to;
        entry.suspended_since_ms = if to == Tier::Suspended {
            Some(now_ms)
        } else {
            None
        };
        out.push(Transition {
            id: entry.id.clone(),
            from,
            to,
            demoted_by_cap,
        });
    }

    /// If Warm exceeds the cap, discard the least recently used Warm
    /// entry (never `protect`, the entry that just became Warm or
    /// Active) and report it as a cap demotion.
    fn enforce_warm_cap(&mut self, protect: &str, now_ms: u64, out: &mut Vec<Transition>) {
        while self.warm_count() > MAX_WARM {
            let lru = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| e.tier == Tier::Warm && e.id != protect)
                .min_by_key(|(_, e)| e.last_used)
                .map(|(i, _)| i);
            match lru {
                Some(i) => self.set_tier(i, Tier::Discarded, now_ms, true, out),
                None => break,
            }
        }
    }

    /// Add a character. New characters start Discarded; the caller
    /// selects one explicitly to activate it.
    pub fn add(&mut self, id: &str) -> Result<(), RosterError> {
        if self.entries.iter().any(|e| e.id == id) {
            return Err(RosterError::DuplicateId(id.to_string()));
        }
        self.seq += 1;
        self.entries.push(Entry {
            id: id.to_string(),
            tier: Tier::Discarded,
            last_used: self.seq,
            suspended_since_ms: None,
        });
        Ok(())
    }

    /// Select a character as the single Active one. A Discarded or
    /// Suspended character is recreated/resumed by the host. The
    /// previous Active becomes Warm; if that breaches the Warm cap
    /// the least recently used Warm character is discarded and the
    /// demotion is reported in the returned transitions.
    pub fn select(&mut self, id: &str, now_ms: u64) -> Result<Vec<Transition>, RosterError> {
        let index = self.index_of(id)?;
        let mut out = Vec::new();
        if self.entries[index].tier == Tier::Active {
            self.touch(index);
            return Ok(out);
        }
        if let Some(prev) = self.entries.iter().position(|e| e.tier == Tier::Active) {
            self.set_tier(prev, Tier::Warm, now_ms, false, &mut out);
        }
        self.set_tier(index, Tier::Active, now_ms, false, &mut out);
        self.touch(index);
        self.enforce_warm_cap(id, now_ms, &mut out);
        Ok(out)
    }

    /// Keep a character Warm without activating it. Enforces the
    /// Warm cap the same way `select` does.
    pub fn warm(&mut self, id: &str, now_ms: u64) -> Result<Vec<Transition>, RosterError> {
        let index = self.index_of(id)?;
        let mut out = Vec::new();
        if self.entries[index].tier == Tier::Active {
            return Ok(out);
        }
        self.set_tier(index, Tier::Warm, now_ms, false, &mut out);
        self.touch(index);
        self.enforce_warm_cap(id, now_ms, &mut out);
        Ok(out)
    }

    /// Move a Warm character to the Suspended grace tier. Active
    /// characters are not suspended directly; select another first.
    pub fn suspend(&mut self, id: &str, now_ms: u64) -> Result<Vec<Transition>, RosterError> {
        let index = self.index_of(id)?;
        let mut out = Vec::new();
        if self.entries[index].tier == Tier::Warm {
            self.set_tier(index, Tier::Suspended, now_ms, false, &mut out);
        }
        Ok(out)
    }

    /// Discard a character: the host closes its controller, the
    /// profile stays on disk. Discarding the Active character
    /// promotes the most recently used Warm/Suspended character, if
    /// any, so the shell never points at a closed controller.
    pub fn discard(&mut self, id: &str, now_ms: u64) -> Result<Vec<Transition>, RosterError> {
        let index = self.index_of(id)?;
        let was_active = self.entries[index].tier == Tier::Active;
        let mut out = Vec::new();
        self.set_tier(index, Tier::Discarded, now_ms, false, &mut out);
        if was_active {
            self.promote_next(now_ms, &mut out);
        }
        Ok(out)
    }

    /// Remove a character from the roster. Removing the Active
    /// character promotes the most recently used Warm/Suspended one.
    pub fn remove(&mut self, id: &str, now_ms: u64) -> Result<Vec<Transition>, RosterError> {
        let index = self.index_of(id)?;
        let removed = self.entries.remove(index);
        let mut out = vec![Transition {
            id: removed.id,
            from: removed.tier,
            to: Tier::Discarded,
            demoted_by_cap: false,
        }];
        if removed.tier == Tier::Active {
            self.promote_next(now_ms, &mut out);
        }
        Ok(out)
    }

    fn promote_next(&mut self, now_ms: u64, out: &mut Vec<Transition>) {
        let next = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| matches!(e.tier, Tier::Warm | Tier::Suspended))
            .max_by_key(|(_, e)| e.last_used)
            .map(|(i, _)| i);
        if let Some(i) = next {
            self.set_tier(i, Tier::Active, now_ms, false, out);
            self.touch(i);
        }
    }

    /// Discard every Suspended character whose grace has expired.
    /// Called from the telemetry tick; returns the transitions to
    /// apply and surface.
    pub fn expire_suspended(&mut self, now_ms: u64) -> Vec<Transition> {
        let mut out = Vec::new();
        for i in 0..self.entries.len() {
            let expired = matches!(
                self.entries[i].suspended_since_ms,
                Some(since) if now_ms.saturating_sub(since) >= SUSPEND_GRACE_MS
            );
            if expired && self.entries[i].tier == Tier::Suspended {
                self.set_tier(i, Tier::Discarded, now_ms, false, &mut out);
            }
        }
        out
    }

    /// Structural invariant check, used by tests and debug builds.
    pub fn validate(&self) -> Result<(), String> {
        let active = self
            .entries
            .iter()
            .filter(|e| e.tier == Tier::Active)
            .count();
        if active > 1 {
            return Err(format!("{active} Active characters, cap is 1"));
        }
        if self.warm_count() > MAX_WARM {
            return Err(format!(
                "{} Warm characters, cap is {MAX_WARM}",
                self.warm_count()
            ));
        }
        for e in &self.entries {
            if (e.tier == Tier::Suspended) != e.suspended_since_ms.is_some() {
                return Err(format!("{} suspended timestamp mismatch", e.id));
            }
        }
        Ok(())
    }
}

/// Every pid in the process trees rooted at `roots` (roots
/// included), from one Toolhelp snapshot. The host opens only
/// these pids for memory counters; opening every process on the
/// OS each telemetry poll was Gate B item 11. Cycle-safe.
pub fn descendant_pids(
    roots: &[u32],
    parent_of: &HashMap<u32, u32>,
) -> std::collections::HashSet<u32> {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for (pid, parent) in parent_of {
        children.entry(*parent).or_default().push(*pid);
    }
    let mut seen = std::collections::HashSet::new();
    let mut stack: Vec<u32> = roots.to_vec();
    while let Some(pid) = stack.pop() {
        if !seen.insert(pid) {
            continue;
        }
        if let Some(kids) = children.get(&pid) {
            stack.extend(kids.iter().copied());
        }
    }
    seen
}

/// Sum `PrivateUsage` over a process tree rooted at `root_pid`.
/// `parent_of` maps pid -> parent pid from one Toolhelp snapshot;
/// `private_usage` maps pid -> bytes for processes that could be
/// opened. Processes missing from `private_usage` contribute 0.
/// Pure so the tree walk is unit-testable off Windows.
pub fn sum_private_usage(
    root_pid: u32,
    parent_of: &HashMap<u32, u32>,
    private_usage: &HashMap<u32, u64>,
) -> u64 {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for (pid, parent) in parent_of {
        children.entry(*parent).or_default().push(*pid);
    }
    let mut total = 0u64;
    let mut stack = vec![root_pid];
    let mut seen = std::collections::HashSet::new();
    while let Some(pid) = stack.pop() {
        if !seen.insert(pid) {
            continue;
        }
        total = total.saturating_add(private_usage.get(&pid).copied().unwrap_or(0));
        if let Some(kids) = children.get(&pid) {
            stack.extend(kids.iter().copied());
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roster(ids: &[&str]) -> Roster {
        let mut r = Roster::new();
        for id in ids {
            r.add(id).unwrap();
        }
        r
    }

    #[test]
    fn new_characters_start_discarded() {
        let r = roster(&["a", "b"]);
        assert_eq!(r.tier_of("a"), Some(Tier::Discarded));
        assert_eq!(r.active_id(), None);
        r.validate().unwrap();
    }

    #[test]
    fn duplicate_and_unknown_ids_are_errors() {
        let mut r = roster(&["a"]);
        assert_eq!(r.add("a"), Err(RosterError::DuplicateId("a".into())));
        assert_eq!(
            r.select("nope", 0),
            Err(RosterError::UnknownId("nope".into()))
        );
    }

    #[test]
    fn select_makes_one_active_and_previous_warm() {
        let mut r = roster(&["a", "b", "c"]);
        r.select("a", 0).unwrap();
        let t = r.select("b", 1).unwrap();
        assert_eq!(r.active_id(), Some("b"));
        assert_eq!(r.tier_of("a"), Some(Tier::Warm));
        assert!(t.iter().all(|x| !x.demoted_by_cap));
        r.validate().unwrap();
    }

    #[test]
    fn selecting_discarded_demotes_lru_warm_with_notice() {
        let mut r = roster(&["a", "b", "c", "d"]);
        r.select("a", 0).unwrap();
        r.select("b", 1).unwrap(); // a Warm (LRU)
        r.select("c", 2).unwrap(); // b Warm, a Warm -> cap full
        assert_eq!(r.tier_of("a"), Some(Tier::Warm));
        assert_eq!(r.tier_of("b"), Some(Tier::Warm));
        // Selecting discarded d: c becomes Warm (3 Warm), LRU a is
        // discarded and the demotion is reported, not silent.
        let t = r.select("d", 3).unwrap();
        assert_eq!(r.active_id(), Some("d"));
        assert_eq!(r.tier_of("c"), Some(Tier::Warm));
        assert_eq!(r.tier_of("b"), Some(Tier::Warm));
        assert_eq!(r.tier_of("a"), Some(Tier::Discarded));
        let demoted: Vec<_> = t.iter().filter(|x| x.demoted_by_cap).collect();
        assert_eq!(demoted.len(), 1);
        assert_eq!(demoted[0].id, "a");
        assert_eq!(demoted[0].to, Tier::Discarded);
        r.validate().unwrap();
    }

    #[test]
    fn warm_cap_enforced_on_explicit_warm() {
        let mut r = roster(&["a", "b", "c", "d"]);
        r.select("a", 0).unwrap();
        r.warm("b", 1).unwrap();
        r.warm("c", 2).unwrap();
        let t = r.warm("d", 3).unwrap();
        assert_eq!(r.tier_of("d"), Some(Tier::Warm));
        assert_eq!(r.tier_of("b"), Some(Tier::Discarded));
        assert!(t.iter().any(|x| x.demoted_by_cap && x.id == "b"));
        r.validate().unwrap();
    }

    #[test]
    fn suspended_is_grace_only_then_discarded() {
        let mut r = roster(&["a", "b"]);
        r.select("a", 0).unwrap();
        r.select("b", 1).unwrap(); // a Warm
        r.suspend("a", 1_000).unwrap();
        assert_eq!(r.tier_of("a"), Some(Tier::Suspended));
        // Inside the grace window nothing expires.
        assert!(r.expire_suspended(1_000 + SUSPEND_GRACE_MS - 1).is_empty());
        assert_eq!(r.tier_of("a"), Some(Tier::Suspended));
        // At the boundary it is discarded.
        let t = r.expire_suspended(1_000 + SUSPEND_GRACE_MS);
        assert_eq!(t.len(), 1);
        assert_eq!(r.tier_of("a"), Some(Tier::Discarded));
        r.validate().unwrap();
    }

    #[test]
    fn selecting_suspended_resumes_and_clears_grace() {
        let mut r = roster(&["a", "b"]);
        r.select("a", 0).unwrap();
        r.select("b", 1).unwrap();
        r.suspend("a", 1_000).unwrap();
        r.select("a", 2_000).unwrap();
        assert_eq!(r.tier_of("a"), Some(Tier::Active));
        assert!(r.expire_suspended(1_000 + SUSPEND_GRACE_MS + 1).is_empty());
        r.validate().unwrap();
    }

    #[test]
    fn suspend_active_is_a_no_op() {
        let mut r = roster(&["a"]);
        r.select("a", 0).unwrap();
        assert!(r.suspend("a", 1).unwrap().is_empty());
        assert_eq!(r.tier_of("a"), Some(Tier::Active));
    }

    #[test]
    fn discarding_active_promotes_mru_warm() {
        let mut r = roster(&["a", "b", "c"]);
        r.select("a", 0).unwrap();
        r.select("b", 1).unwrap();
        r.select("c", 2).unwrap(); // Warm: a (LRU), b (MRU)
        r.discard("c", 3).unwrap();
        assert_eq!(r.active_id(), Some("b"));
        assert_eq!(r.tier_of("c"), Some(Tier::Discarded));
        r.validate().unwrap();
    }

    #[test]
    fn removing_active_promotes_and_removing_last_leaves_none() {
        let mut r = roster(&["a", "b"]);
        r.select("a", 0).unwrap();
        r.select("b", 1).unwrap();
        r.remove("b", 2).unwrap();
        assert_eq!(r.active_id(), Some("a"));
        r.remove("a", 3).unwrap();
        assert_eq!(r.active_id(), None);
        assert!(r.entries().is_empty());
        r.validate().unwrap();
    }

    #[test]
    fn cap_holds_across_long_switch_sequence() {
        let mut r = roster(&["a", "b", "c", "d", "e", "f"]);
        for (i, id) in ["a", "b", "c", "d", "e", "f", "a", "c", "f", "b"]
            .iter()
            .enumerate()
        {
            r.select(id, i as u64).unwrap();
            r.validate().unwrap();
        }
        assert_eq!(r.active_id(), Some("b"));
    }

    #[test]
    fn private_usage_sums_whole_tree_once() {
        // root 10 -> children 11, 12 -> grandchild 13; 99 unrelated.
        let parent_of: HashMap<u32, u32> = [(10, 1), (11, 10), (12, 10), (13, 11), (99, 1)].into();
        let usage: HashMap<u32, u64> = [(10, 100), (11, 50), (12, 25), (13, 10), (99, 999)].into();
        assert_eq!(sum_private_usage(10, &parent_of, &usage), 185);
        // Missing usage entries contribute 0, cycles cannot loop.
        let cyclic: HashMap<u32, u32> = [(10, 11), (11, 10)].into();
        assert_eq!(sum_private_usage(10, &cyclic, &usage), 150);
    }
    #[test]
    fn descendant_pids_only_roots_and_their_trees() {
        // 10 -> 11 -> 12, unrelated 99 -> 100, cycle 20 <-> 21.
        let parents: HashMap<u32, u32> = [(11, 10), (12, 11), (100, 99), (21, 20), (20, 21)].into();
        let got = descendant_pids(&[10, 20], &parents);
        assert_eq!(got, [10, 11, 12, 20, 21].into_iter().collect());
        assert!(descendant_pids(&[], &parents).is_empty());
    }
    #[test]
    fn slot_kick_holder_must_differ_from_target() {
        assert!(slot_kick_is_coherent("c-2", "c-1"));
        assert!(!slot_kick_is_coherent("c-1", "c-1"));
        assert!(!slot_kick_is_coherent("", "c-1"));
        assert!(!slot_kick_is_coherent("c-2", ""));
    }
}
