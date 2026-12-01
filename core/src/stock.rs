//! Which of the stored photo screens have been on the panel at least once.
//!
//! The daily update shows a photo not seen yet; only when every stored photo
//! has been seen (also by browsing with the side buttons) does it download new
//! ones. A sync (also the green button) shows a stored photo not seen yet
//! (a new one only when every one was seen) and replaces only the photos
//! already seen: the others stay to be shown. The set is kept in NVS.

/// Bit `i` set = stored photo `i` was shown. Batches have at most 20 photos.
pub type Seen = u32;

/// Marks stored photo `slot` as seen.
pub fn mark(seen: Seen, slot: u8) -> Seen {
    if slot < 32 {
        seen | 1 << slot
    } else {
        seen
    }
}

/// Stored photos of `count` not seen yet.
pub fn unseen(seen: Seen, count: u8) -> usize {
    (0..count).filter(|&i| !is_seen(seen, i)).count()
}

/// The first photo not seen yet after `current`, wrapping around; `None` when
/// all `count` were seen (time for a new batch).
pub fn next_unseen(seen: Seen, count: u8, current: u8) -> Option<u8> {
    (1..=count).map(|k| (current as usize + k as usize) % count as usize).map(|i| i as u8).find(|&i| !is_seen(seen, i))
}

/// The slots a sync downloads new photos into, in order: the stored ones
/// already shown (and `current`, the one on the panel), then the empty slots
/// up to `batch`. Photos not shown yet stay. `plain` false (stored by an older
/// firmware): every slot. Slots from `batch` on are not kept.
pub fn to_replace(seen: Seen, count: u8, current: u8, batch: u8, plain: bool) -> Vec<u8> {
    let kept = if plain { count.min(batch) } else { 0 };
    (0..kept).filter(|&i| is_seen(seen, i) || i == current).chain(kept..batch).collect()
}

/// The seen set kept by older firmware: photos `0..next` were shown in order.
pub fn from_counter(next: u8) -> Seen {
    (0..next.min(32)).fold(0, mark)
}

fn is_seen(seen: Seen, slot: u8) -> bool {
    slot < 32 && seen & 1 << slot != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_seen_shows_the_one_after_current() {
        assert_eq!(next_unseen(0, 10, 0), Some(1));
        assert_eq!(next_unseen(0, 10, 9), Some(0), "wraps around");
        assert_eq!(unseen(0, 10), 10);
    }

    #[test]
    fn browsed_photos_are_skipped() {
        // a new batch shows photo 0; the right button then showed 1 and 2
        let seen = [0, 1, 2].into_iter().fold(0, mark);
        assert_eq!(next_unseen(seen, 10, 2), Some(3));
        // the left button went back to 9 from 0: green continues after 9 with 3
        let seen = [0, 9].into_iter().fold(0, mark);
        assert_eq!(next_unseen(seen, 10, 9), Some(1));
        assert_eq!(unseen(seen, 10), 8);
    }

    #[test]
    fn all_seen_means_a_new_batch() {
        let all = (0..10).fold(0, mark);
        assert_eq!(next_unseen(all, 10, 4), None);
        assert_eq!(unseen(all, 10), 0);
        assert_eq!(next_unseen(0, 0, 0), None, "nothing stored");
    }

    #[test]
    fn bits_of_a_bigger_old_batch_do_not_count() {
        // seen 0..15 of an old batch of 15, now only 5 stored and all seen
        let seen = (0..15).fold(0, mark);
        assert_eq!(next_unseen(seen, 5, 0), None);
        assert_eq!(unseen(seen, 5), 0);
    }

    #[test]
    fn counter_of_older_firmware_converts() {
        assert_eq!(from_counter(0), 0);
        assert_eq!(next_unseen(from_counter(3), 10, 2), Some(3));
        assert_eq!(next_unseen(from_counter(10), 10, 9), None);
    }

    #[test]
    fn a_sync_replaces_only_shown_photos_and_fills_empty_slots() {
        // 0 and 2 were shown, 3 is on the panel now (seen), 1 and 4 not yet
        let seen = [0, 2, 3].into_iter().fold(0, mark);
        assert_eq!(to_replace(seen, 5, 3, 5, true), vec![0, 2, 3]);
        // only 3 stored of a batch of 5: the empty slots 3 and 4 too
        assert_eq!(to_replace(mark(0, 1), 3, 1, 5, true), vec![1, 3, 4]);
        // the photo on the panel counts as shown even without its bit
        assert_eq!(to_replace(0, 3, 2, 3, true), vec![2]);
        // nothing stored: a whole batch
        assert_eq!(to_replace(0, 0, 0, 3, true), vec![0, 1, 2]);
    }

    #[test]
    fn a_sync_replaces_everything_stored_the_old_way_and_beyond_a_smaller_batch() {
        assert_eq!(to_replace(0, 3, 0, 3, false), vec![0, 1, 2], "lightened by an older firmware");
        // the batch setting went down from 5 to 3: slots 3 and 4 are dropped
        assert_eq!(to_replace(mark(0, 0), 5, 0, 3, true), vec![0]);
    }

    #[test]
    fn out_of_range_slots_are_ignored() {
        assert_eq!(mark(0, 40), 0);
    }
}
