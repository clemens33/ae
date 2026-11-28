//! One chat column's replaced layouts: the frames a press made before a newer
//! frame replaced the layout is resolved against. The main column's live in
//! the [`App`](super::App), the panel's in its column; both are bound by the
//! one [`HISTORY`].

use std::time::Instant;

use super::{HISTORY, draw};

/// Each layout a frame replaced, with the instant it did, oldest first, and
/// the instant of the newest one the bound dropped.
#[derive(Default)]
pub(super) struct Frames {
    /// Kept until no held key or queued ask can refer to the frame it was on
    /// screen in, and never more than [`HISTORY`] of them.
    history: Vec<(Instant, draw::Layout)>,
    /// The instant of the newest layout the bound dropped.
    lost: Option<Instant>,
}

impl Frames {
    /// A frame replaced `replaced` at `at`: keep it, and drop the oldest past
    /// the bound, whose instant becomes the lost one.
    pub(super) fn push(&mut self, replaced: draw::Layout, at: Instant) {
        self.history.push((at, replaced));
        if self.history.len() > HISTORY {
            self.lost = Some(self.history.remove(0).0);
        }
    }

    /// A press read at `origin` was made on a frame the bound dropped.
    pub(super) fn gone(&self, origin: Instant) -> bool {
        self.lost.is_some_and(|lost| origin <= lost)
    }

    /// The layout on screen when input read at `origin` was made: the first
    /// kept one replaced at or after it, else `current`.
    pub(super) fn at<'a>(&'a self, current: &'a draw::Layout, origin: Instant) -> &'a draw::Layout {
        (self.history.iter())
            .find(|(replaced, _)| origin <= *replaced)
            .map_or(current, |(_, layout)| layout)
    }

    /// Where the layout on screen at `origin` is kept, `None` for the current.
    pub(super) fn seen(&self, origin: Instant) -> Option<usize> {
        (self.history.iter()).position(|(replaced, _)| origin <= *replaced)
    }

    /// Lend the layout kept at `at` to stand in for the current one; it comes
    /// back with [`Frames::put`].
    pub(super) fn take(&mut self, at: usize) -> draw::Layout {
        (self.history.get_mut(at))
            .map_or_else(draw::Layout::default, |(_, layout)| std::mem::take(layout))
    }

    /// Put the layout lent from `at` back in its place.
    pub(super) fn put(&mut self, at: usize, layout: draw::Layout) {
        if let Some(entry) = self.history.get_mut(at) {
            entry.1 = layout;
        }
    }

    /// Keep only the layouts replaced at or after `floor`, none without one.
    pub(super) fn forget(&mut self, floor: Option<Instant>) {
        self.history
            .retain(|(replaced, _)| floor.is_some_and(|floor| *replaced >= floor));
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.history.len()
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.history.is_empty()
    }

    /// The instant the newest kept layout was replaced.
    #[cfg(test)]
    pub(super) fn newest(&self) -> Option<Instant> {
        self.history.last().map(|(replaced, _)| *replaced)
    }

    #[cfg(test)]
    pub(super) fn lost(&self) -> Option<Instant> {
        self.lost
    }

    /// As if the bound had dropped a layout replaced at `at`.
    #[cfg(test)]
    pub(super) fn lose(&mut self, at: Instant) {
        self.lost = Some(at);
    }
}
