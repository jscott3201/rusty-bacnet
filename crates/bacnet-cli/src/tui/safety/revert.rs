//! Revert-all takes the tier of what it sends (#2968): each entry's revert
//! is the write that puts its old value back, at that write's tier
//! ([`plan::undo_gate`]). A person's own entries whose reverts are all T1
//! keep the ledger's one light confirmation (`y`, armed or not), which
//! lists each entry's target, the value it wrote and the value its revert
//! sends (#3021); otherwise
//! the session must be armed and each device's entries are confirmed
//! together, at the tier of the strongest (`Enter`, `y`, or the device
//! instance typed), before anything is sent. The worker reverts only the
//! entries confirmed, as they were shown, and checks the arming again.

use bacnet_ops::DeviceAddress;
use bacnet_tool::safety::plan;

use super::ledger::Entry;
use super::{Gate, Tier};

/// The tier of `entry`'s revert, and why when above T1; `None` when there
/// is nothing to put back, so nothing is sent. One the planner would block
/// is T3 here: the device instance is typed.
pub(crate) fn tier(entry: &Entry) -> Option<(Tier, Option<&'static str>)> {
    let (gate, why) = plan::undo_gate(entry)?;
    Some(match gate {
        Gate::Allowed(tier) => (tier, why),
        Gate::Blocked(_) => (Tier::T3, why),
    })
}

/// An entry the ledger's `y` reverts with no armed session: the person's
/// here, exactly (a TUI origin with a principal, which a load refuses, is
/// nobody's, #2988), whose revert is T1, or one with nothing to put back.
pub(crate) fn light(entry: &Entry) -> bool {
    tier(entry).is_none_or(|(tier, _)| tier == Tier::T1 && entry.origin.is_tui())
}

/// One device's entries in a revert-all, confirmed together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Group {
    /// The device's instance, typed to confirm at T3.
    pub(crate) device: u32,
    /// Where its entries' writes went, when the ledger kept it.
    pub(crate) address: Option<DeviceAddress>,
    /// Its entries, newest first.
    pub(crate) entries: Vec<Entry>,
    /// The tier of the strongest entry's revert, and why above T1.
    pub(crate) tier: (Tier, Option<&'static str>),
}

/// A revert-all waiting for its confirmations: this device's group, the
/// groups after it, and the entries confirmed so far, sent once the last
/// group is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Revert {
    /// The group the dialog shows.
    pub(crate) group: Group,
    /// The groups still to confirm.
    pub(crate) rest: Vec<Group>,
    /// The entries confirmed, and those with nothing to put back.
    pub(crate) confirmed: Vec<Entry>,
}

/// What a revert-all asks for next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    /// A device's group to confirm.
    Confirm(Box<Revert>),
    /// Nothing more: revert these entries.
    Send(Vec<Entry>),
}

impl Revert {
    /// The revert of every entry in `ledger`: [`Step::Send`] when each one
    /// is [`light`] (the ledger's `y` confirms them), else the first
    /// device's group to confirm, the one with the newest entry first.
    pub(crate) fn of(ledger: &[Entry]) -> Step {
        if ledger.iter().all(light) {
            return Step::Send(ledger.to_vec());
        }
        let mut newest: Vec<&Entry> = ledger.iter().collect();
        newest.sort_by_key(|e| std::cmp::Reverse((e.seq, e.id)));
        let mut confirmed = Vec::new();
        let mut groups: Vec<Group> = Vec::new();
        for entry in newest {
            let Some(tier) = tier(entry) else {
                confirmed.push(entry.clone());
                continue;
            };
            let mine = |g: &&mut Group| g.device == entry.device && g.address == entry.address;
            match groups.iter_mut().find(mine) {
                Some(group) => {
                    group.entries.push(entry.clone());
                    if tier.0 > group.tier.0 {
                        group.tier = tier;
                    }
                }
                None => groups.push(Group {
                    device: entry.device,
                    address: entry.address.clone(),
                    entries: vec![entry.clone()],
                    tier,
                }),
            }
        }
        Self::after(groups, confirmed)
    }

    /// This group confirmed: the next one, or every entry confirmed.
    pub(crate) fn next(self) -> Step {
        let Self {
            group,
            rest,
            mut confirmed,
        } = self;
        confirmed.extend(group.entries);
        Self::after(rest, confirmed)
    }

    fn after(groups: Vec<Group>, confirmed: Vec<Entry>) -> Step {
        let mut groups = groups.into_iter();
        match groups.next() {
            Some(group) => Step::Confirm(Box::new(Self {
                group,
                rest: groups.collect(),
                confirmed,
            })),
            None => Step::Send(confirmed),
        }
    }

    /// Its tier, as the confirmation dialog takes it.
    pub(crate) fn gate(&self) -> Gate {
        Gate::Allowed(self.group.tier.0)
    }
}

#[cfg(test)]
mod tests {
    use bacnet_types::enums::ObjectType;
    use serde_json::json;

    use super::*;

    /// AO:1's Present_Value at `priority` on `device`, written over an
    /// empty slot by `front_end` (an agent's with a principal), as the
    /// `seq`th write.
    fn entry(id: u64, (device, priority): (u32, u8), front_end: &str) -> Entry {
        serde_json::from_value(json!({
            "id": id, "run": "r", "at": "t", "device": device, "address": "10.0.0.2:47808",
            "object_type": 1, "instance": 1, "property": 85, "priority": priority,
            "commandable": true, "before": null,
            "written": { "bytes": "4440a00000", "text": "5" }, "state": "applied",
            "seq": id, "front_end": front_end,
            "principal": (front_end != "tui").then_some("someone"),
        }))
        .unwrap()
    }

    /// A person's own T1 entries are light; an agent's T1, or any T2 or
    /// T3, isn't, and one with nothing to put back is. A TUI entry with a
    /// principal is nobody's, so not the person's (#2988).
    #[test]
    fn only_a_persons_own_t1_reverts_are_light() {
        assert!(light(&entry(1, (5, 12), "tui")));
        assert!(!light(&entry(1, (5, 12), "mcp")));
        assert!(!light(&entry(1, (5, 8), "tui")));
        assert!(!light(&entry(1, (5, 1), "tui")));
        let mut unknown = entry(1, (5, 12), "mcp");
        unknown.commandable = false;
        unknown.priority = None;
        assert!(light(&unknown), "nothing to put back");
        let mut named = entry(1, (5, 12), "tui");
        named.origin.principal = Some("someone".into());
        assert!(!light(&named), "a TUI origin with a principal");
    }

    /// One device instance at two addresses is two groups, each confirmed
    /// at its own address, the newest's first.
    #[test]
    fn one_instance_at_two_addresses_is_two_groups() {
        let mut moved = entry(2, (5, 8), "tui");
        moved.address = Some("10.0.0.3:47808".parse().unwrap());
        let ledger = [entry(1, (5, 8), "tui"), moved.clone()];
        let Step::Confirm(first) = Revert::of(&ledger) else {
            panic!("a group to confirm");
        };
        assert_eq!(first.group.address, moved.address);
        assert_eq!(first.group.entries, [moved]);
        let Step::Confirm(second) = first.next() else {
            panic!("the other address");
        };
        assert_eq!(second.group.address, ledger[0].address);
        assert!(matches!(second.next(), Step::Send(all) if all.len() == 2));
    }

    /// Two entries of one tier with different reasons: the group gives the
    /// newest's reason.
    #[test]
    fn a_tie_keeps_the_newest_entrys_reason() {
        let safety = entry(2, (5, 1), "tui");
        let mut door = entry(1, (5, 12), "tui");
        door.object_type = ObjectType::ACCESS_DOOR.to_raw();
        let (newest, older) = (tier(&safety).unwrap(), tier(&door).unwrap());
        assert_eq!((newest.0, older.0), (Tier::T3, Tier::T3));
        assert_ne!(newest.1, older.1, "two reasons");
        let Step::Confirm(revert) = Revert::of(&[door, safety]) else {
            panic!("a group to confirm");
        };
        assert_eq!(revert.group.tier, newest);
    }

    /// Every entry light: sent at once. Otherwise one group per device,
    /// the newest's first, each at its strongest entry's tier (an older
    /// one's here), and the entries confirmed group by group.
    #[test]
    fn a_revert_all_is_confirmed_device_by_device() {
        let mine = [entry(1, (5, 12), "tui"), entry(2, (5, 13), "tui")];
        assert_eq!(Revert::of(&mine), Step::Send(mine.to_vec()));
        let ledger = [
            entry(1, (5, 8), "tui"),
            entry(2, (7, 1), "tui"),
            entry(3, (5, 12), "mcp"),
        ];
        let Step::Confirm(first) = Revert::of(&ledger) else {
            panic!("a group to confirm");
        };
        let ids = |g: &Group| g.entries.iter().map(|e| e.id).collect::<Vec<_>>();
        assert_eq!((first.group.device, ids(&first.group)), (5, vec![3, 1]));
        assert_eq!(first.gate(), Gate::Allowed(Tier::T2));
        let Step::Confirm(second) = first.next() else {
            panic!("the second device");
        };
        assert_eq!((second.group.device, ids(&second.group)), (7, vec![2]));
        assert_eq!(second.gate(), Gate::Allowed(Tier::T3));
        let Step::Send(all) = second.next() else {
            panic!("all confirmed");
        };
        let sent: Vec<u64> = all.iter().map(|e| e.id).collect();
        assert_eq!(sent, [3, 1, 2]);
    }
}
