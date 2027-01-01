//! How the crate's drained `u32` counts grow: each saturates at `u32::MAX`
//! between takes (rule 10 of `docs/design/sans-io-cores.md`), and the host
//! adds each take to its own totals.

/// Count one.
pub(crate) fn bump(count: &mut u32) {
    add(count, 1);
}

/// Count `more`.
pub(crate) fn add(count: &mut u32, more: u32) {
    *count = count.saturating_add(more);
}

/// Count `len` items or octets.
pub(crate) fn add_len(count: &mut u32, len: usize) {
    add(count, u32::try_from(len).unwrap_or(u32::MAX));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_count_grows_by_what_is_counted() {
        let mut count = 0;
        bump(&mut count);
        add(&mut count, 2);
        add_len(&mut count, 3);
        assert_eq!(count, 6);
    }

    #[test]
    fn a_count_stays_at_the_maximum() {
        for count_more in [
            (|count| bump(count)) as fn(&mut u32),
            |count| add(count, 2),
            |count| add_len(count, 2),
        ] {
            let mut count = u32::MAX - 1;
            count_more(&mut count);
            assert_eq!(count, u32::MAX);
            count_more(&mut count);
            assert_eq!(count, u32::MAX);
        }
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn a_length_past_the_maximum_counts_as_the_maximum() {
        let mut count = 0;
        add_len(&mut count, u32::MAX as usize + 2);
        assert_eq!(count, u32::MAX);
    }
}
