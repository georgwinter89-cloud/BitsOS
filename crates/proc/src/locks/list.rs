//! An inode's lock lists as Linux keeps them (linux-7.3.1/fs/locks.c): the POSIX list (`flc_posix`, POSIX and
//! OFD locks) grouped by owner, a new owner's first lock at the end, an owner's locks sorted by start
//! (`posix_lock_inode` :1205, ported step by step, so F_GETLK finds the same lock first as Linux); the flock list
//! (`flc_flock`) in the order the locks were set (`flock_lock_inode` :1133). Pure: no lock, no kernel.

use super::{Alive, LockType, OwnerId};
use alloc::sync::Weak;
use alloc::vec::Vec;
use vfs::OpenFile;

/// One lock (`struct file_lock`). `id` orders the global list (`file_lock_list`): it is taken when the lock is
/// inserted, as Linux puts a lock on that list at insertion; a lock that is only widened or cut keeps it.
#[derive(Clone)]
pub(super) struct Lock {
    pub(super) id: u64,
    pub(super) owner: OwnerId,
    pub(super) alive: Alive,
    /// `flc_file`: the open file the lock was set through (fdinfo shows a lock under that file only).
    pub(super) file: Weak<OpenFile>,
    pub(super) typ: LockType,
    pub(super) start: i64,
    pub(super) end: i64,
    /// The setter's process id in the initial namespace; -1 for an OFD lock.
    pub(super) pid: i32,
}

pub(super) fn overlap(a: (i64, i64), b: (i64, i64)) -> bool {
    a.0 <= b.1 && b.0 <= a.1
}

/// `locks_conflict` of two types.
pub(super) fn conflicts(a: LockType, b: LockType) -> bool {
    a == LockType::Write || b == LockType::Write
}

/// `posix_locks_conflict`: another owner, overlapping, one of them a writer.
pub(super) fn posix_conflict(l: &Lock, owner: OwnerId, typ: LockType, range: (i64, i64)) -> bool {
    l.owner != owner && overlap((l.start, l.end), range) && conflicts(l.typ, typ)
}

/// `posix_lock_inode`'s walk for conflicts: the first lock in the list that stands in the request's way.
pub(super) fn first_conflict(list: &[Lock], owner: OwnerId, typ: LockType, range: (i64, i64)) -> Option<&Lock> {
    list.iter().find(|l| posix_conflict(l, owner, typ, range))
}

/// `posix_test_locks_conflict` (F_GETLK): an unlock request finds the caller's own overlapping lock (only
/// F_OFD_GETLK accepts F_UNLCK), any other request the first conflicting lock.
pub(super) fn test_conflict(list: &[Lock], owner: OwnerId, typ: LockType, range: (i64, i64)) -> Option<&Lock> {
    if typ == LockType::Unlock {
        return list.iter().find(|l| l.owner == owner && overlap((l.start, l.end), range));
    }
    first_conflict(list, owner, typ, range)
}

/// `apply` had to insert a lock and the list could not grow.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct NoRoom;

/// What `apply` did.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Applied {
    /// Something in the list changed.
    pub(super) changed: bool,
    /// The id of the new lock the request became (Linux moves the request's waiters onto it,
    /// `locks_move_blocks`); None when it merged into one of the owner's locks or was an unlock.
    pub(super) became: Option<u64>,
    /// Locks inserted minus locks removed.
    pub(super) delta: isize,
}

/// `posix_lock_inode` after the conflict walk found none: puts `req` (type, range, owner) into `list` the way
/// Linux does: merges with the owner's same-type neighbours, replaces or cuts the owner's other-type locks,
/// splits one in two. `ids` gives each inserted lock its number; `wake(id)` is called for every lock that is
/// deleted or shrunk (`locks_wake_up_blocks`: its waiters look again). NoRoom (ENOLCK) only when a lock has to be
/// inserted and the list cannot grow, with nothing changed then: an unlock of the whole file, a merge, a cut or
/// an in-place replace never fails, as Linux allocates only for an insertion.
pub(super) fn apply(list: &mut Vec<Lock>, req: &Lock, ids: &mut dyn FnMut() -> u64, wake: &mut dyn FnMut(u64)) -> Result<Applied, NoRoom> {
    let mut out = Applied::default();
    let unlock = req.typ == LockType::Unlock;
    // The request's range: its own while it is not in the list, else the list entry's (`request = fl`).
    let (mut rs, mut re) = (req.start, req.end);
    let mut at: Option<usize> = None;
    let mut added = false;
    let (mut left, mut right) = (None, None);
    let mut i = list.iter().position(|l| l.owner == req.owner).unwrap_or(list.len());
    while i < list.len() && list[i].owner == req.owner {
        let (fs, fe) = (list[i].start, list[i].end);
        if list[i].typ == req.typ {
            // "start - 1" rather than "end + 1": end may be OFFSET_MAX.
            if fe < rs - 1 {
                i += 1;
                continue;
            }
            if fs - 1 > re {
                break;
            }
            let (ns, ne) = (fs.min(rs), fe.max(re));
            list[i].start = ns;
            list[i].end = ne;
            (rs, re) = (ns, ne);
            if let Some(a) = at {
                list[a].start = ns;
                list[a].end = ne;
            }
            out.changed = true;
            if added {
                wake(list.remove(i).id);
                out.delta -= 1;
                continue;
            }
            at = Some(i);
            added = true;
            i += 1;
        } else {
            if fe < rs {
                i += 1;
                continue;
            }
            if fs > re {
                break;
            }
            if unlock {
                added = true;
            }
            if fs < rs {
                left = Some(i);
            }
            if fe > re {
                right = Some(i);
                break;
            }
            if fs >= rs {
                out.changed = true;
                if added {
                    wake(list.remove(i).id);
                    out.delta -= 1;
                    continue;
                }
                // The old lock is replaced in place by a new one with the request's values.
                let new = Lock { id: ids(), start: rs, end: re, ..req.clone() };
                out.became = Some(new.id);
                let old = core::mem::replace(&mut list[i], new);
                wake(old.id);
                at = Some(i);
                added = true;
            }
            i += 1;
        }
    }
    // Linux's "no luck" point: the walk above only merged, cut or replaced in place, and an insertion follows
    // only below (a new lock, and the copy of a lock the request cuts in two).
    let split = right.is_some() && left == right;
    let need = usize::from(!added && !unlock) + usize::from(split);
    if need > 0 && list.try_reserve(need).is_err() {
        return Err(NoRoom);
    }
    // `fl`: where the walk stopped, or the new lock the request became.
    let mut fl = i;
    if !added {
        if unlock {
            return Ok(out);
        }
        let new = Lock { id: ids(), start: rs, end: re, ..req.clone() };
        out.became = Some(new.id);
        list.insert(i, new);
        out.delta += 1;
        out.changed = true;
        for x in [&mut left, &mut right].into_iter().flatten() {
            if *x >= i {
                *x += 1;
            }
        }
        fl = i;
    }
    if let Some(r) = right {
        let r = if left == Some(r) {
            // The request cuts one lock in two: a copy of it, put before `fl`, becomes the left part.
            let copy = Lock { id: ids(), ..list[r].clone() };
            list.insert(fl, copy);
            out.delta += 1;
            left = Some(fl);
            if r >= fl { r + 1 } else { r }
        } else {
            r
        };
        list[r].start = re + 1;
        wake(list[r].id);
        out.changed = true;
    }
    if let Some(l) = left {
        list[l].end = rs - 1;
        wake(list[l].id);
        out.changed = true;
    }
    Ok(out)
}
