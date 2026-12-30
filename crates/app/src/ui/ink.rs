//! The drawing over the frame. Unlike the frame itself, it appears in the video.

use super::Ui;
use crate::model::{Stroke, Tool};
use rune::{Cursor, Cx, El, LineCap, Phase, Shape, canvas, el};

const WIDTH: f32 = 5.0;

pub fn view(ui: &Ui, _: &mut Cx<Ui>) -> El {
    let m = ui.0.borrow();
    let [x, y, w, h] = m.area;
    let shape = m.ink.strokes().fold(Shape::new(), add);
    let mut paper = canvas(shape).key("paper").absolute(x, y).size(w, h).clip_rounded(0.0).instant_changes();
    if m.ink.on {
        paper = paper.hit().cursor(Cursor::Crosshair).on_drag(|ui: &mut Ui, d, tx| {
            tx.instant();
            let at = [d.x.clamp(0.0, d.w), d.y.clamp(0.0, d.h)];
            let mut m = ui.0.borrow_mut();
            match d.phase {
                Phase::Down => m.ink.start(at),
                Phase::Move => m.ink.draw(at),
                Phase::Up => {
                    m.ink.draw(at);
                    m.ink.finish();
                }
            }
        });
    }
    el().w_full().h_full().child(paper)
}

fn add(shape: Shape, stroke: &Stroke) -> Shape {
    let (p, color) = (&stroke.points, stroke.color);
    let (Some(&a), Some(&z)) = (p.first(), p.last()) else { return shape };
    let line = |shape: Shape, a, b| shape.line(a, b, WIDTH, LineCap::Round, color);
    match stroke.tool {
        Tool::Pen if p.len() == 1 => line(shape, a, a),
        Tool::Pen => shape.stroke(p.clone(), WIDTH, color),
        Tool::Arrow => {
            let shape = line(shape, a, z);
            if a == z {
                return shape;
            }
            head(a, z).into_iter().fold(shape, |shape, end| line(shape, end, z))
        }
        Tool::Box => {
            let corners = [a, [z[0], a[1]], z, [a[0], z[1]], a];
            corners.windows(2).fold(shape, |shape, side| line(shape, side[0], side[1]))
        }
    }
}

/// The two ends of an arrow's head that points from `a` to `z`.
fn head(a: [f32; 2], z: [f32; 2]) -> [[f32; 2]; 2] {
    let way = (z[1] - a[1]).atan2(z[0] - a[0]);
    [0.5f32, -0.5].map(|turn| [z[0] - 20.0 * (way + turn).cos(), z[1] - 20.0 * (way + turn).sin()])
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_arrow_head_points_back_along_the_line() {
        let [up, down] = super::head([0.0, 0.0], [100.0, 0.0]);
        assert!(up[0] < 100.0 && down[0] < 100.0);
        assert!((up[1] + down[1]).abs() < 1e-4);
    }
}
