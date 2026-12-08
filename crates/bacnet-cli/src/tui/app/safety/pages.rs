//! A confirmation covers only what was shown (#3021): a revert's dialog
//! (the ledger's light `y`, and each device's group in a revert-all) pages
//! through every entry it will send, and takes its confirming key only
//! once each entry has been on screen. The view lays the pages out for the
//! terminal it draws on and records here what it showed; the app turns the
//! pages, and asks here before it acts on a confirm.
//!
//! The layout is kept until the dialog, its entries or the room for them
//! change, so a long ledger isn't laid out again on every frame.

use std::cell::RefCell;

/// Which paged dialog, and which entries it shows. Another value starts
/// its pages over, with nothing seen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Dialog {
    /// None laid out yet.
    #[default]
    None,
    /// The ledger's light `y`, by its
    /// [number](super::SafetyState::light): asked again, or over a ledger
    /// reported since, it is a new dialog.
    Light(u64),
    /// A device's group in a revert-all: its confirmation's request, whose
    /// entries never change.
    Confirm(u64),
}

/// A paged dialog's layout, and how much of it has been shown.
#[derive(Debug, Default)]
pub(crate) struct Pages(RefCell<Laid>);

#[derive(Debug, Default)]
struct Laid {
    dialog: Dialog,
    /// The entries in the order shown: positions in the dialog's own list.
    order: Vec<usize>,
    /// The text width and the rows the pages were laid out for.
    size: (u16, usize),
    /// Where each page starts in `order`; the first at 0.
    starts: Vec<usize>,
    /// The page asked for, at most the last.
    page: usize,
    /// Every entry before this place in `order` has been on screen.
    seen: usize,
    /// A confirm came before every entry had been shown.
    early: bool,
}

/// The page to draw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Shown {
    /// Its entries, as positions in the dialog's own list, in order.
    pub(crate) entries: Vec<usize>,
    /// Which page, from 0.
    pub(crate) page: usize,
    /// How many there are.
    pub(crate) pages: usize,
    /// How many have been shown whole.
    pub(crate) seen: usize,
    /// Whether every entry has been shown.
    pub(crate) complete: bool,
    /// A confirm came too early, so the page line says what is missing.
    pub(crate) early: bool,
}

impl Laid {
    fn end(&self, page: usize) -> usize {
        self.starts
            .get(page + 1)
            .copied()
            .unwrap_or(self.order.len())
    }
}

impl Pages {
    /// Lay `dialog` out at `size` (text width, rows for entries), its
    /// entries shown in `order` (asked only for a new dialog), entry `i`
    /// taking `rows(i)` rows; and record the page about to be drawn as
    /// seen. Each page holds at least one entry.
    pub(crate) fn lay_out(
        &self,
        dialog: Dialog,
        size: (u16, usize),
        order: impl FnOnce() -> Vec<usize>,
        rows: impl Fn(usize) -> usize,
    ) -> Shown {
        let mut laid = self.0.borrow_mut();
        if laid.dialog != dialog {
            *laid = Laid {
                dialog,
                order: order(),
                ..Laid::default()
            };
        }
        if laid.starts.is_empty() || laid.size != size {
            let mut starts = vec![0];
            let mut used = 0;
            for (at, &entry) in laid.order.iter().enumerate() {
                let height = rows(entry);
                if used > 0 && used + height > size.1 {
                    starts.push(at);
                    used = 0;
                }
                used += height;
            }
            laid.starts = starts;
            laid.size = size;
        }
        laid.page = laid.page.min(laid.starts.len() - 1);
        let (start, end) = (laid.starts[laid.page], laid.end(laid.page));
        if start <= laid.seen {
            laid.seen = laid.seen.max(end);
        }
        let pages = laid.starts.len();
        Shown {
            entries: laid.order[start..end].to_vec(),
            page: laid.page,
            pages,
            seen: (0..pages).filter(|&p| laid.end(p) <= laid.seen).count(),
            complete: laid.seen >= laid.order.len(),
            early: laid.early,
        }
    }

    /// The next page, or the one before.
    pub(crate) fn turn(&self, forward: bool) {
        let mut laid = self.0.borrow_mut();
        let last = laid.starts.len().saturating_sub(1);
        laid.page = match forward {
            true => (laid.page + 1).min(last),
            false => laid.page.saturating_sub(1),
        };
        laid.early = false;
    }

    /// Whether `dialog` has shown every entry, so a confirm may act; if
    /// not, its page line says so.
    pub(crate) fn confirmable(&self, dialog: Dialog) -> bool {
        let mut laid = self.0.borrow_mut();
        let shown = laid.dialog == dialog && laid.seen >= laid.order.len();
        laid.early = !shown;
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ten entries of one row each, three to a page: four pages, and a
    /// confirm only once the last has been drawn; a resize or a new dialog
    /// keeps nothing it didn't show.
    #[test]
    fn every_entry_is_shown_before_a_confirm() {
        let pages = Pages::default();
        let ten = || (0..10).rev().collect::<Vec<_>>();
        let draw = |pages: &Pages, rows| pages.lay_out(Dialog::Confirm(1), (60, rows), ten, |_| 1);
        let first = draw(&pages, 3);
        assert_eq!((first.entries, first.pages), (vec![9, 8, 7], 4));
        assert!(!pages.confirmable(Dialog::Confirm(1)));
        assert!(draw(&pages, 3).early, "the page line says why");
        for _ in 0..3 {
            pages.turn(true);
            assert!(!draw(&pages, 3).early, "a turn clears it");
        }
        pages.turn(true);
        let last = draw(&pages, 3);
        assert_eq!((last.entries, last.page, last.seen), (vec![0], 3, 4));
        assert!(last.complete);
        assert!(pages.confirmable(Dialog::Confirm(1)));
        assert!(!pages.confirmable(Dialog::Confirm(2)), "another dialog");

        // Taller pages after the first: the second now starts past what
        // was seen, so the entries skipped wait for a page back.
        let pages = Pages::default();
        draw(&pages, 3);
        pages.turn(true);
        let resized = draw(&pages, 5);
        assert_eq!(resized.entries, vec![4, 3, 2, 1, 0]);
        assert_eq!(resized.seen, 0);
        assert!(!pages.confirmable(Dialog::Confirm(1)));
        pages.turn(false);
        draw(&pages, 5);
        pages.turn(true);
        assert!(draw(&pages, 5).complete);
    }
}
