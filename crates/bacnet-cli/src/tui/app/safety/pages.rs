//! A confirmation covers only what was shown (#3021, #3050): every
//! confirming dialog (a write's preview, an attached agent's included, a
//! device management request, the ledger's light `y`, and each device's
//! group in a revert-all) pages through every entry it will send, and
//! takes its confirming key only once each entry has been on screen. The
//! view lays the pages out for the terminal it draws on, then says whether
//! the page went on screen whole; the app turns the pages, and asks here
//! before it acts on a confirm.
//!
//! The layout is kept until the dialog, its entries or the room for them
//! change, so a long ledger isn't laid out again on every frame.

use std::cell::RefCell;

/// Which confirming dialog, and for a paged one which entries it shows.
/// Another value starts its pages over, with nothing seen, and its key
/// guard over (`App::drawing`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Dialog {
    /// None laid out yet.
    #[default]
    None,
    /// The ledger's light `y`, by its
    /// [number](super::SafetyState::light): asked again, or over a ledger
    /// reported since, it is a new dialog.
    Light(u64),
    /// A confirmation, by its request: a write's preview, a device
    /// management request or a device's group in a revert-all, whose
    /// entries never change while it is open (a new one takes a new
    /// request).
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
pub(crate) struct Page {
    /// Its entries, as positions in the dialog's own list, in order.
    pub(crate) entries: Vec<usize>,
    /// Where its first entry is in the order shown, from 0.
    pub(crate) first: usize,
    /// Which page, from 0.
    pub(crate) page: usize,
    /// How many there are.
    pub(crate) pages: usize,
}

/// What has been shown, once a page has been drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Seen {
    /// The page went on screen whole.
    pub(crate) whole: bool,
    /// How many pages have been shown whole.
    pub(crate) pages: usize,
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
    /// taking `rows(i)` rows, and say which page to draw. Each page holds
    /// at least one entry, so one taller than the rows has a page to
    /// itself. Nothing counts as seen until [`drawn`](Self::drawn) says so.
    pub(crate) fn lay_out(
        &self,
        dialog: Dialog,
        size: (u16, usize),
        order: impl FnOnce() -> Vec<usize>,
        rows: impl Fn(usize) -> usize,
    ) -> Page {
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
        let (first, end) = (laid.starts[laid.page], laid.end(laid.page));
        Page {
            entries: laid.order[first..end].to_vec(),
            first,
            page: laid.page,
            pages: laid.starts.len(),
        }
    }

    /// The page last laid out has been drawn: `whole` when every row of
    /// its entries, and of the lines pinned around them, was on screen.
    /// Only then does it count as seen, and only after every page before
    /// it.
    pub(crate) fn drawn(&self, whole: bool) -> Seen {
        let mut laid = self.0.borrow_mut();
        let (start, end) = (laid.starts[laid.page], laid.end(laid.page));
        if whole && start <= laid.seen {
            laid.seen = laid.seen.max(end);
        }
        let pages = laid.starts.len();
        Seen {
            whole,
            pages: (0..pages).filter(|&p| laid.end(p) <= laid.seen).count(),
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
    /// not, and it is the dialog laid out, its page line says so.
    pub(crate) fn confirmable(&self, dialog: Dialog) -> bool {
        let mut laid = self.0.borrow_mut();
        if laid.dialog != dialog {
            return false;
        }
        let shown = laid.seen >= laid.order.len();
        laid.early = !shown;
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draw the page `pages` lays out at `rows`, `whole` or not.
    fn draw(pages: &Pages, rows: usize, whole: bool) -> (Page, Seen) {
        let ten = || (0..10).rev().collect::<Vec<_>>();
        let page = pages.lay_out(Dialog::Confirm(1), (60, rows), ten, |_| 1);
        (page, pages.drawn(whole))
    }

    /// Ten entries of one row each, three to a page: four pages, and a
    /// confirm only once the last has been drawn; a resize or a new dialog
    /// keeps nothing it didn't show.
    #[test]
    fn every_entry_is_shown_before_a_confirm() {
        let pages = Pages::default();
        let (first, _) = draw(&pages, 3, true);
        assert_eq!((first.entries, first.pages), (vec![9, 8, 7], 4));
        assert!(!pages.confirmable(Dialog::Confirm(1)));
        assert!(draw(&pages, 3, true).1.early, "the page line says why");
        for _ in 0..3 {
            pages.turn(true);
            assert!(!draw(&pages, 3, true).1.early, "a turn clears it");
        }
        pages.turn(true);
        let (last, seen) = draw(&pages, 3, true);
        assert_eq!((last.entries, last.page, seen.pages), (vec![0], 3, 4));
        assert!(seen.complete);
        assert!(pages.confirmable(Dialog::Confirm(1)));
        assert!(!pages.confirmable(Dialog::Confirm(2)), "another dialog");
        assert!(!draw(&pages, 3, true).1.early, "only its own dialog's");

        // Taller pages after the first: the second now starts past what
        // was seen, so the entries skipped wait for a page back.
        let pages = Pages::default();
        draw(&pages, 3, true);
        pages.turn(true);
        let (resized, seen) = draw(&pages, 5, true);
        assert_eq!(resized.entries, vec![4, 3, 2, 1, 0]);
        assert_eq!(seen.pages, 0);
        assert!(!pages.confirmable(Dialog::Confirm(1)));
        pages.turn(false);
        draw(&pages, 5, true);
        pages.turn(true);
        assert!(draw(&pages, 5, true).1.complete);
    }

    /// A page that didn't go on screen whole (an entry taller than the
    /// rows for it, or the lines around it cut) counts for nothing, nor
    /// does any page after it, until it is drawn whole.
    #[test]
    fn a_page_cut_short_is_not_seen() {
        let pages = Pages::default();
        let tall = |at| if at == 8 { 4 } else { 1 };
        let ten = || (0..10).rev().collect::<Vec<_>>();
        let lay = |pages: &Pages, rows| pages.lay_out(Dialog::Light(1), (60, rows), ten, tall);
        // Three rows: [9], [8] alone (four rows), [7 6 5], [4 3 2], [1 0].
        let page = lay(&pages, 3);
        assert_eq!((page.entries.clone(), page.pages), (vec![9], 5));
        assert!(pages.drawn(true).whole);
        pages.turn(true);
        let page = lay(&pages, 3);
        assert_eq!((page.entries.clone(), page.first), (vec![8], 1));
        assert_eq!(pages.drawn(false).pages, 1, "entry 2 was cut");
        for _ in 0..3 {
            pages.turn(true);
            lay(&pages, 3);
            assert!(!pages.drawn(true).complete);
        }
        assert!(!pages.confirmable(Dialog::Light(1)));
        // Enlarged: entry 2 fits, and paging through counts each page.
        for _ in 0..4 {
            pages.turn(false);
        }
        for _ in 0..3 {
            lay(&pages, 4);
            pages.drawn(true);
            pages.turn(true);
        }
        lay(&pages, 4);
        assert!(pages.drawn(true).complete);
        assert!(pages.confirmable(Dialog::Light(1)));
    }
}
