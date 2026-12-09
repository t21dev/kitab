// SPDX-License-Identifier: AGPL-3.0-or-later

//! A scroll bar for a panel that scrolls with a [`ScrollHandle`] (Settings,
//! the Shortcuts list), in the reader's look: a thin thumb that widens under
//! the pointer and while held. Drag it, or click beside it to jump there.
//! The thumb shows only when the content is taller than the panel.
//!
//! Put it next to the scrolling element, in a `relative()` parent:
//!
//! ```ignore
//! div().relative().child(scrolling.track_scroll(&handle)).child(bar("x", &handle, &state, st))
//! ```

use crate::style::Style;
use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Bounds, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, ScrollHandle, StatefulInteractiveElement,
    Styled, canvas, div, point, px,
};
use std::cell::Cell;
use std::rc::Rc;

/// The thumb is never shorter than this, in pixels.
const MIN_THUMB: f32 = 28.0;

/// What a bar keeps between frames. Clone it into the view that owns the
/// scroll handle; one per bar.
#[derive(Clone, Default)]
pub struct BarState {
    /// The track, as last laid out.
    track: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Held: where on the thumb it was grabbed, in pixels from its top.
    grab: Rc<Cell<Option<f32>>>,
    /// The pointer is over the bar.
    hover: Rc<Cell<bool>>,
    /// (how far down, how much shows, track height) as last drawn: when
    /// layout finds otherwise (the panel's first frame, a jump from code),
    /// one more frame draws the bar where it belongs.
    drawn: Rc<Cell<(f32, f32, f32)>>,
}

/// (how far down, 0–1; how much shows, 0–1].
fn fraction(handle: &ScrollHandle) -> (f32, f32) {
    let max = f32::from(handle.max_offset().height);
    let view = f32::from(handle.bounds().size.height).max(1.0);
    if max <= 0.5 {
        return (0.0, 1.0);
    }
    let at = -f32::from(handle.offset().y);
    (
        (at / max).clamp(0.0, 1.0),
        (view / (max + view)).clamp(0.0, 1.0),
    )
}

/// The thumb's height and top on a track `h` pixels high.
fn thumb(h: f32, shown: f32, at: f32) -> (f32, f32) {
    let th = (h * shown).clamp(MIN_THUMB.min(h), h);
    (th, (h - th) * at)
}

/// Scroll so the thumb, held `grab` pixels from its top, sits under `y`.
fn drag_to(handle: &ScrollHandle, track: Bounds<Pixels>, grab: f32, y: Pixels) {
    let h = f32::from(track.size.height);
    let (_, shown) = fraction(handle);
    let (th, _) = thumb(h, shown, 0.0);
    let f = ((f32::from(y - track.origin.y) - grab) / (h - th).max(1.0)).clamp(0.0, 1.0);
    let max = f32::from(handle.max_offset().height);
    handle.set_offset(point(px(0.0), px(-f * max)));
}

/// The bar for `handle`. Always there, so it can tell when the content
/// grows past the panel; empty and inert while everything fits.
pub fn bar(id: &'static str, handle: &ScrollHandle, state: &BarState, st: &Style) -> AnyElement {
    let (at, shown) = fraction(handle);
    let h = state.track.get().map_or(0.0, |b| f32::from(b.size.height));
    state.drawn.set((at, shown, h));
    let visible = shown < 0.999 && h > 0.0;
    if !visible {
        state.grab.set(None);
    }
    let (th, top) = thumb(h, shown, at);
    let held = state.grab.get().is_some();
    let wide = held || state.hover.get();
    let idle = st.ca(|c| c.text, if held { 0.45 } else { 0.22 });
    let lit = st.ca(|c| c.text, 0.38);
    let (track, grab, hover) = (state.track.clone(), state.grab.clone(), state.hover.clone());
    let down = (handle.clone(), state.clone());
    let paint = (handle.clone(), state.clone());
    let layout = (handle.clone(), state.drawn.clone());
    div()
        .id(id)
        .absolute()
        .top(px(4.0))
        .bottom(px(4.0))
        .right(px(2.0))
        .w(px(12.0))
        .group(id)
        .when(visible, |d| {
            d.on_hover(move |over: &bool, window, _| {
                hover.set(*over);
                window.refresh();
            })
            .on_mouse_down(
                MouseButton::Left,
                move |e: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let (handle, state) = &down;
                    let Some(b) = state.track.get() else { return };
                    let (at, shown) = fraction(handle);
                    let (th, top) = thumb(f32::from(b.size.height), shown, at);
                    let y = f32::from(e.position.y - b.origin.y);
                    // On the thumb: keep the grab point under the pointer.
                    // Beside it: the thumb's middle jumps to the pointer.
                    let g = if y >= top && y <= top + th {
                        y - top
                    } else {
                        th / 2.0
                    };
                    state.grab.set(Some(g));
                    drag_to(handle, b, g, e.position.y);
                    window.refresh();
                },
            )
        })
        .child(
            // Lays out the track, and while held follows the pointer
            // anywhere in the window until the button comes up.
            canvas(
                move |bounds, window, _| {
                    track.set(Some(bounds));
                    let (handle, drawn) = &layout;
                    let (at, shown) = fraction(handle);
                    let (a, s, h) = drawn.get();
                    let moved = (at - a).abs() > 1e-3 || (shown - s).abs() > 1e-3;
                    // Mid-draw, so ask for the next frame (a refresh here
                    // would be dropped).
                    if moved || (f32::from(bounds.size.height) - h).abs() > 0.5 {
                        window.request_animation_frame();
                    }
                },
                move |_, _, window, _| {
                    if grab.get().is_none() {
                        return;
                    }
                    let (handle, state) = paint.clone();
                    window.on_mouse_event(move |e: &MouseMoveEvent, _, window, _| {
                        let (Some(g), Some(b)) = (state.grab.get(), state.track.get()) else {
                            return;
                        };
                        if e.pressed_button == Some(MouseButton::Left) {
                            drag_to(&handle, b, g, e.position.y);
                        } else {
                            state.grab.set(None);
                        }
                        window.refresh();
                    });
                    let state = paint.1.clone();
                    window.on_mouse_event(move |_: &MouseUpEvent, _, window, _| {
                        if state.grab.take().is_some() {
                            window.refresh();
                        }
                    });
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .when(visible, |d| {
            d.child(
                div()
                    .absolute()
                    .top(px(top))
                    .h(px(th))
                    .right(px(if wide { 0.0 } else { 2.0 }))
                    .w(px(if wide { 10.0 } else { 6.0 }))
                    .rounded_full()
                    .bg(idle)
                    .when(!held, |d| d.group_hover(id, move |d| d.bg(lit))),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thumb_shows_the_part_in_view() {
        // A third in view, halfway down a 300 px track.
        let (th, top) = thumb(300.0, 1.0 / 3.0, 0.5);
        assert!((th - 100.0).abs() < 0.01);
        assert!((top - 100.0).abs() < 0.01);
        // Very long content: never thinner than the minimum.
        assert_eq!(thumb(300.0, 0.01, 0.0).0, MIN_THUMB);
        // At the end, the thumb's bottom meets the track's.
        let (th, top) = thumb(300.0, 0.25, 1.0);
        assert!((top + th - 300.0).abs() < 0.01);
    }
}
