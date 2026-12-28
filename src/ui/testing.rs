//! Test-only: runs a tab without a window and clicks on it by label.

use super::{Icons, Live, Toasts};
use crate::app::{Cx, Nav};
use crate::sampler::{Shared, Snapshot};
use eframe::egui::{self, Event, FullOutput, PointerButton, Pos2, RawInput, Rect, Shape, Ui, pos2, vec2};
use std::sync::Arc;

type Draw<V> = fn(&mut V, &mut Ui, &mut Cx);

pub struct Screen<V> {
    pub view: V,
    pub nav: Option<Nav>,
    draw: Draw<V>,
    ctx: egui::Context,
    snap: Arc<Snapshot>,
    shared: Arc<Shared>,
    live: Live,
    icons: Icons,
    toasts: Toasts,
    time: f64,
}

impl<V> Screen<V> {
    pub fn new(view: V, snap: Snapshot, draw: Draw<V>) -> Self {
        let mut s = Self {
            view,
            nav: None,
            draw,
            ctx: Default::default(),
            snap: Arc::new(snap),
            shared: Default::default(),
            live: Default::default(),
            icons: Default::default(),
            toasts: Default::default(),
            time: 0.0,
        };
        // Tables need a few frames to settle their column widths.
        for _ in 0..3 {
            s.frame(vec![]);
        }
        s
    }

    fn frame(&mut self, events: Vec<Event>) -> FullOutput {
        self.time += 0.05;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1300.0, 800.0))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let Self { view, nav, draw, ctx, snap, shared, live, icons, toasts, .. } = self;
        let mut out = ctx.clone().run_ui(input, |ui| draw(view, ui, &mut Cx { snap, shared, live, icons, toasts, nav, search: "" }));
        out.textures_delta.clear(); // no screen to upload them to
        out
    }

    /// Centre of the topmost piece of text starting with `label`.
    pub fn find(&mut self, label: &str) -> Option<Pos2> {
        self.frame(vec![]).shapes.iter().rev().find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text().starts_with(label) => Some(t.visual_bounding_rect().center()),
            _ => None,
        })
    }

    pub fn click(&mut self, label: &str, button: PointerButton, times: usize) {
        let pos = self.find(label).unwrap_or_else(|| panic!("{label:?} is not on screen"));
        self.time += 5.0; // not a double-click with the previous one
        self.frame(vec![Event::PointerMoved(pos)]);
        for _ in 0..times {
            for pressed in [true, false] {
                self.frame(vec![Event::PointerButton { pos, button, pressed, modifiers: Default::default() }]);
            }
        }
        self.frame(vec![]);
        self.frame(vec![]);
    }
}
