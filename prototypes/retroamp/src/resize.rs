//! Drags a window larger or smaller by its edges and corners, in whole steps.
//! The windows draw their own frame, so the system has no edges to offer.
use crate::{
    art,
    player::{place, Area},
};
use gpui::{
    canvas, prelude::*, App, Bounds, CursorStyle, DispatchPhase, Div, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, Size, Stateful, Window,
};

/// Which way an edge or a corner goes. -1 is left or up, 1 is right or down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pull {
    pub x: f32,
    pub y: f32,
}

const NONE: Pull = Pull { x: 0., y: 0. };
/// How far into the window an edge can be held.
const EDGE: f32 = 3.;
const CORNER: f32 = 5.;
const GRIP: f32 = 9.;

impl Pull {
    /// Without the edges that have to stay where they are.
    pub fn except(self, fixed: &[Self]) -> Self {
        fixed.iter().fold(self, |pull, fixed| Self {
            x: if pull.x == fixed.x { 0. } else { pull.x },
            y: if pull.y == fixed.y { 0. } else { pull.y },
        })
    }

    fn cursor(self) -> CursorStyle {
        match (self.x * self.y, self.x) {
            (0., 0.) => CursorStyle::ResizeUpDown,
            (0., _) => CursorStyle::ResizeLeftRight,
            (1., _) => CursorStyle::ResizeUpLeftDownRight,
            _ => CursorStyle::ResizeUpRightDownLeft,
        }
    }
}

/// A window that is being resized.
#[derive(Clone, Copy)]
pub struct Stretch {
    pub from: Bounds<Pixels>,
    pub mouse: Point<Pixels>,
    pub pull: Pull,
}

impl Stretch {
    /// The window now that the mouse is there. The other edges stay.
    pub fn to(
        &self,
        mouse: Point<Pixels>,
        least: Size<Pixels>,
        step: Size<Pixels>,
    ) -> Bounds<Pixels> {
        let moved = mouse - self.mouse;
        let length = |from: Pixels, moved: Pixels, least: Pixels, step: Pixels| {
            least + step * ((from + moved - least) / step).round().max(0.)
        };
        let (from, pull) = (self.from, self.pull);
        let mut to = from;
        if pull.x != 0. {
            let wide = moved.x * pull.x;
            to.size.width = length(from.size.width, wide, least.width, step.width);
        }
        if pull.y != 0. {
            let high = moved.y * pull.y;
            to.size.height = length(from.size.height, high, least.height, step.height);
        }
        if pull.x < 0. {
            to.origin.x = from.right() - to.size.width;
        }
        if pull.y < 0. {
            to.origin.y = from.bottom() - to.size.height;
        }
        to
    }
}

/// The corner with the grip: the lower right one, unless only another pulls both
/// ways.
fn grip(fixed: &[Pull]) -> Pull {
    let free = |x, y| Pull { x, y }.except(fixed) != NONE;
    let end = |last: bool, first: bool| if !last && first { -1. } else { 1. };
    Pull {
        x: end(free(1., 0.), free(-1., 0.)),
        y: end(free(0., 1.), free(0., -1.)),
    }
}

/// The edges and corners of a window that large, one of them with a grip. Goes
/// on top of everything else in the window.
pub fn edges(
    (width, height): (f32, f32),
    fixed: &[Pull],
    pressed: impl Fn(Pull, &MouseDownEvent, &mut Window, &mut App) + Clone + 'static,
) -> Vec<Stateful<Div>> {
    let grip = grip(fixed);
    let along = |pull: f32, length: f32, corner: f32| match pull {
        -1. => (0., corner),
        1. => (length - corner, corner),
        _ => (0., length),
    };
    let area = |pull: Pull| -> Area {
        let corner = pull.x != 0. && pull.y != 0.;
        let deep = match corner {
            false => EDGE,
            true if pull == grip && pull.y == 1. => GRIP,
            true => CORNER,
        };
        let (x, w) = along(pull.x, width, deep);
        let (y, h) = along(pull.y, height, deep);
        (x, y, w, h)
    };
    // The corners cover the ends of the edges.
    let edges = [(-1., 0.), (1., 0.), (0., -1.), (0., 1.)];
    let corners = [(-1., -1.), (1., -1.), (-1., 1.), (1., 1.)];
    let all = edges.into_iter().chain(corners).enumerate();
    all.map(|(at, (x, y))| (at, Pull { x, y }))
        .filter(|(_, edge)| edge.except(fixed) != NONE)
        .map(|(at, edge)| {
            let pull = edge.except(fixed);
            let pressed = pressed.clone();
            place(area(edge))
                .id(("edge", at))
                .cursor(pull.cursor())
                .when(edge == grip, |corner| {
                    // Off the frame of the window.
                    let (lines, inside) = match (grip.x, grip.y) {
                        (_, -1.) => (art::GRIP_ABOVE, (-1., 1., 5., 5.)),
                        (-1., _) => (art::GRIP_LEFT, (1., 0., GRIP - 1., GRIP - 1.)),
                        _ => (art::GRIP, (0., 0., GRIP - 1., GRIP - 1.)),
                    };
                    corner.child(place(inside).child(art::icon(lines, art::BRIGHT)))
                })
                .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                    // Not for the title bar or a list below it.
                    cx.stop_propagation();
                    pressed(pull, event, window, cx);
                })
        })
        .collect()
}

/// Hears of the mouse while it is held, also outside of the window.
pub fn follow(
    moved: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static,
    done: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let let_go = done.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                match event.pressed_button {
                    Some(MouseButton::Left) => moved(event.position, window, cx),
                    _ => let_go(window, cx),
                }
            });
            window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    done(window, cx);
                }
            });
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, size};

    fn pulled(x: f32, y: f32, by: (f32, f32)) -> (f32, f32, f32, f32) {
        let stretch = Stretch {
            from: Bounds::new(point(px(-900.), px(300.)), size(px(820.), px(560.))),
            mouse: point(px(5.), px(5.)),
            pull: Pull { x, y },
        };
        let mouse = point(px(5. + by.0), px(5. + by.1));
        let to = stretch.to(mouse, size(px(800.), px(524.)), size(px(2.), px(18.)));
        let (at, area) = (to.origin, to.size);
        (
            at.x.into(),
            at.y.into(),
            area.width.into(),
            area.height.into(),
        )
    }

    #[test]
    fn it_grows_in_steps_and_the_other_edges_stay() {
        // To the lower right, the upper left, and along one edge only.
        assert_eq!(pulled(1., 1., (31., 30.)), (-900., 300., 852., 596.));
        assert_eq!(pulled(-1., -1., (-30., -30.)), (-930., 264., 850., 596.));
        assert_eq!(pulled(1., 0., (30., 500.)), (-900., 300., 850., 560.));
        assert_eq!(pulled(0., 1., (500., 5.)), (-900., 300., 820., 560.));
    }

    #[test]
    fn it_stops_at_the_smallest_size() {
        assert_eq!(pulled(1., 1., (-500., -500.)), (-900., 300., 800., 524.));
        // The right and the lower edge do not move along.
        assert_eq!(pulled(-1., -1., (500., 500.)), (-880., 336., 800., 524.));
    }

    #[test]
    fn an_edge_that_must_stay_leaves_its_corners_the_other_way() {
        let right = Pull { x: 1., y: 0. };
        assert_eq!(
            Pull { x: 1., y: 1. }.except(&[right]),
            Pull { x: 0., y: 1. }
        );
        assert_eq!(right.except(&[right]), NONE);
        assert_eq!(right.except(&[Pull { x: -1., y: 0. }]), right);
    }

    #[test]
    fn the_grip_can_pull_both_ways_wherever_the_library_is_attached() {
        // Not attached, then to the left and the right of the player, below and above.
        let corner = |x, y| {
            let grip = grip(&[Pull { x, y }]);
            assert_eq!(grip.except(&[Pull { x, y }]), grip);
            (grip.x, grip.y)
        };
        assert_eq!(corner(0., 0.), (1., 1.));
        assert_eq!(corner(1., 0.), (-1., 1.));
        assert_eq!(corner(-1., 0.), (1., 1.));
        assert_eq!(corner(0., -1.), (1., 1.));
        assert_eq!(corner(0., 1.), (1., -1.));
        // The player only gets higher, and its grip is where everyone looks for it.
        let player = [(-1., 0.), (1., 0.), (0., -1.)].map(|(x, y)| Pull { x, y });
        assert_eq!(grip(&player), Pull { x: 1., y: 1. });
    }
}
