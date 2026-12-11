//! Pure queue logic for Music Together: bringing Prune's queue in line with the shared list, and
//! recognising a guest's own queue edit so it can be sent to the host as Pear's messages.

use super::protocol::{Permission, Progress, STATE_PAUSED, STATE_PLAYING};

/// One step of bringing the local queue in line with the shared one, in Prune's queue commands.
#[derive(Clone, Debug, PartialEq)]
pub enum QueueOp {
    Remove(usize),
    Append(Vec<String>),
    Move {
        from: usize,
        to: usize,
    },
    /// Replace everything and play from `start` (when the current track isn't in the list).
    Replace {
        ids: Vec<String>,
        start: usize,
    },
    Clear,
}

/// Steps that turn `cur` into `target` while keeping the current track playing when the target
/// still has it. Few steps for the usual edits (an append, a removal, a move).
pub fn reconcile(cur: &[String], cur_idx: Option<usize>, target: &[String], target_idx: Option<usize>) -> Vec<QueueOp> {
    if cur == target {
        return Vec::new();
    }
    if target.is_empty() {
        return vec![QueueOp::Clear];
    }
    let current = cur_idx.and_then(|i| cur.get(i).map(|id| (i, id)));
    let Some((ci, cid)) = current.filter(|(_, id)| target.contains(id)) else {
        let start = target_idx.filter(|&i| i < target.len()).unwrap_or(0);
        return vec![QueueOp::Replace { ids: target.to_vec(), start }];
    };
    let mut ops = Vec::new();
    // 1. Keep as many of each id as the target has (the current entry first), remove the rest.
    let mut need: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for id in target {
        *need.entry(id.as_str()).or_default() += 1;
    }
    let mut keep = vec![false; cur.len()];
    keep[ci] = true;
    *need.get_mut(cid.as_str()).expect("current id is in target") -= 1;
    for (i, id) in cur.iter().enumerate() {
        if i != ci
            && let Some(n) = need.get_mut(id.as_str()).filter(|n| **n > 0)
        {
            *n -= 1;
            keep[i] = true;
        }
    }
    let mut work: Vec<String> = Vec::new();
    for i in (0..cur.len()).rev() {
        if !keep[i] {
            ops.push(QueueOp::Remove(i));
        }
    }
    for (i, id) in cur.iter().enumerate() {
        if keep[i] {
            work.push(id.clone());
        }
    }
    // 2. Append what's missing, in target order.
    let mut missing = Vec::new();
    for id in target {
        if let Some(n) = need.get_mut(id.as_str()).filter(|n| **n > 0) {
            *n -= 1;
            missing.push(id.clone());
        }
    }
    if !missing.is_empty() {
        work.extend(missing.iter().cloned());
        ops.push(QueueOp::Append(missing));
    }
    // 3. Order: a selection pass of moves.
    for j in 0..target.len() {
        if work[j] != target[j] {
            let k = (j + 1..work.len()).find(|&k| work[k] == target[j]).expect("same multiset");
            let t = work.remove(k);
            work.insert(j, t);
            ops.push(QueueOp::Move { from: k, to: j });
        }
    }
    ops
}

/// A guest's own edit of the shared list, as Pear's queue injection would report it.
#[derive(Clone, Debug, PartialEq)]
pub enum UserEdit {
    Add {
        ids: Vec<String>,
        index: Option<usize>,
    },
    /// `count` items removed at `index` (sent as that many `REMOVE_SONG { index }`).
    Remove {
        index: usize,
        count: usize,
    },
    Move {
        from: usize,
        to: usize,
    },
    Clear,
    /// Everything replaced (Pear: `CLEAR` then `ADD_ITEMS`).
    Replace {
        ids: Vec<String>,
    },
}

pub fn user_edit(shared: &[String], local: &[String]) -> Option<UserEdit> {
    if shared == local {
        return None;
    }
    if local.is_empty() {
        return Some(UserEdit::Clear);
    }
    let prefix = shared.iter().zip(local).take_while(|(a, b)| a == b).count();
    if local.len() > shared.len() {
        let k = local.len() - shared.len();
        if local[prefix + k..] == shared[prefix..] {
            let index = (prefix < shared.len()).then_some(prefix);
            return Some(UserEdit::Add { ids: local[prefix..prefix + k].to_vec(), index });
        }
    } else if local.len() < shared.len() {
        let k = shared.len() - local.len();
        if shared[prefix + k..] == local[prefix..] {
            return Some(UserEdit::Remove { index: prefix, count: k });
        }
    } else {
        let i = prefix;
        let j = (0..local.len()).rev().find(|&j| local[j] != shared[j]).unwrap_or(i);
        if shared[i] == local[j] && local[i..j] == shared[i + 1..=j] {
            return Some(UserEdit::Move { from: i, to: j });
        }
        if local[i] == shared[j] && local[i + 1..=j] == shared[i..j] {
            return Some(UserEdit::Move { from: j, to: i });
        }
    }
    Some(UserEdit::Replace { ids: local.to_vec() })
}

/// What a `SYNC_PROGRESS` asks of the local player (index.ts, host and guest listeners).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProgressAction {
    pub seek: Option<f64>,
    pub play: Option<bool>,
    pub jump: Option<usize>,
}

/// `level`: 3 for a guest obeying the host; the host's permission level for a guest's message.
pub fn progress_action(
    p: &Progress,
    level: u8,
    position: f64,
    playing: bool,
    index: Option<usize>,
    queue_len: usize,
) -> ProgressAction {
    let mut a = ProgressAction::default();
    if level >= 2 {
        if let Some(t) = p.progress
            && (t - position).abs() > 3.0
        {
            a.seek = Some(t.max(0.0));
        }
        match p.state {
            Some(STATE_PAUSED) if playing => a.play = Some(false),
            Some(STATE_PLAYING) if !playing => a.play = Some(true),
            _ => {}
        }
    }
    if level >= 1
        && let Some(i) = p.index.filter(|&i| i >= 0).map(|i| i as usize)
        && Some(i) != index
        && i < queue_len
    {
        a.jump = Some(i);
    }
    a
}

/// The host's permission level for a message, as index.ts computes it (3 for the host itself).
pub fn host_level(permission: Permission, from_guest: bool) -> u8 {
    if from_guest { permission.level() } else { 3 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }

    /// Applies ops the way prune-player's queue does, tracking the current index.
    fn apply(mut q: Vec<String>, mut idx: Option<usize>, ops: &[QueueOp]) -> (Vec<String>, Option<usize>) {
        for op in ops {
            match op {
                QueueOp::Remove(i) => {
                    q.remove(*i);
                    idx = match idx {
                        _ if q.is_empty() => None,
                        Some(c) if *i < c => Some(c - 1),
                        o => o,
                    };
                }
                QueueOp::Append(v) => q.extend(v.iter().cloned()),
                QueueOp::Move { from, to } => {
                    let t = q.remove(*from);
                    q.insert(*to, t);
                    idx = idx.map(|c| {
                        if c == *from {
                            *to
                        } else if *from < c && *to >= c {
                            c - 1
                        } else if *from > c && *to <= c {
                            c + 1
                        } else {
                            c
                        }
                    });
                }
                QueueOp::Replace { ids, start } => {
                    q = ids.clone();
                    idx = Some(*start);
                }
                QueueOp::Clear => {
                    q.clear();
                    idx = None;
                }
            }
        }
        (q, idx)
    }

    #[test]
    fn reconcile_reaches_target_and_keeps_current() {
        let cases = [
            ("a b c", 1, "a b c d e"),
            ("a b c d", 2, "a c d"),
            ("a b c d", 0, "d a b c"),
            ("a b c d", 3, "b d a"),
            ("a a b", 1, "b a x a y"),
            ("x y z", 1, "q r y s"),
        ];
        for (cur, ci, target) in cases {
            let (cur, target) = (ids(cur), ids(target));
            let ops = reconcile(&cur, Some(ci), &target, None);
            let (out, idx) = apply(cur.clone(), Some(ci), &ops);
            assert_eq!(out, target, "{cur:?} -> {target:?} via {ops:?}");
            assert_eq!(out[idx.unwrap()], cur[ci], "current kept for {target:?}");
            assert!(!ops.iter().any(|o| matches!(o, QueueOp::Replace { .. })));
        }
        // An append is one op.
        assert_eq!(reconcile(&ids("a b"), Some(0), &ids("a b c"), None), vec![QueueOp::Append(ids("c"))]);
        assert_eq!(reconcile(&ids("a b"), Some(0), &ids("a b"), None), vec![]);
    }

    #[test]
    fn reconcile_replaces_when_current_is_gone() {
        assert_eq!(
            reconcile(&ids("a b"), Some(0), &ids("c d"), Some(1)),
            vec![QueueOp::Replace { ids: ids("c d"), start: 1 }]
        );
        assert_eq!(reconcile(&[], None, &ids("c d"), None), vec![QueueOp::Replace { ids: ids("c d"), start: 0 }]);
        assert_eq!(reconcile(&ids("a"), Some(0), &[], None), vec![QueueOp::Clear]);
    }

    #[test]
    fn recognises_single_edits() {
        let s = ids("a b c d");
        assert_eq!(user_edit(&s, &ids("a b c d e f")), Some(UserEdit::Add { ids: ids("e f"), index: None }));
        assert_eq!(user_edit(&s, &ids("a x b c d")), Some(UserEdit::Add { ids: ids("x"), index: Some(1) }));
        assert_eq!(user_edit(&s, &ids("a d")), Some(UserEdit::Remove { index: 1, count: 2 }));
        assert_eq!(user_edit(&s, &ids("b c a d")), Some(UserEdit::Move { from: 0, to: 2 }));
        assert_eq!(user_edit(&s, &ids("a d b c")), Some(UserEdit::Move { from: 3, to: 1 }));
        assert_eq!(user_edit(&s, &[]), Some(UserEdit::Clear));
        assert_eq!(user_edit(&s, &ids("q r")), Some(UserEdit::Replace { ids: ids("q r") }));
        assert_eq!(user_edit(&s, &s), None);
    }

    #[test]
    fn progress_follows_pear_thresholds_and_levels() {
        let p = Progress { progress: Some(50.0), state: Some(STATE_PAUSED), index: Some(2) };
        // Guest obeying the host: everything.
        assert_eq!(
            progress_action(&p, 3, 10.0, true, Some(1), 5),
            ProgressAction { seek: Some(50.0), play: Some(false), jump: Some(2) }
        );
        // Within 3 s: no seek. Same state: nothing. Same index: no jump.
        let q = Progress { progress: Some(12.0), state: Some(STATE_PLAYING), index: Some(1) };
        assert_eq!(progress_action(&q, 3, 10.0, true, Some(1), 5), ProgressAction::default());
        // Host with "playlist": only the index.
        assert_eq!(
            progress_action(&p, host_level(Permission::Playlist, true), 10.0, true, Some(1), 5),
            ProgressAction { jump: Some(2), ..Default::default() }
        );
        // Host with "host-only": nothing.
        assert_eq!(
            progress_action(&p, host_level(Permission::HostOnly, true), 10.0, true, Some(1), 5),
            ProgressAction::default()
        );
        // Out-of-range index is ignored.
        let r = Progress { index: Some(9), ..Default::default() };
        assert_eq!(progress_action(&r, 3, 0.0, false, Some(0), 5).jump, None);
    }
}
