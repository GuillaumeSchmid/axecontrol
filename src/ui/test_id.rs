//! Stable string ids for widgets (`"scene.3"`, `"presets.row.0"`), stored as the AccessKit
//! node's `author_id`. The UI tests (`ui/tests.rs`, egui_kittest) find widgets by them.
//!
//! AccessKit is off in a normal run unless a screen reader asks for it; then
//! `accesskit_node_builder` returns `None` and this does nothing.

use egui::{Response, accesskit};

pub trait TestId: Sized {
    /// Tags the widget with `id`; creates its AccessKit node if the widget has none
    /// (custom-painted widgets that only sense hover).
    fn test_id(self, id: impl Into<String>) -> Self;
}

impl TestId for Response {
    fn test_id(self, id: impl Into<String>) -> Self {
        self.ctx.accesskit_node_builder(self.id, |node| {
            node.set_author_id(id.into());
            if node.bounds().is_none() {
                node.set_bounds(accesskit::Rect {
                    x0: self.rect.min.x.into(),
                    y0: self.rect.min.y.into(),
                    x1: self.rect.max.x.into(),
                    y1: self.rect.max.y.into(),
                });
            }
        });
        self
    }
}
