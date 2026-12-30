//! Where the recording frame and its panel are, in points of one display.

/// Left, top, width and height.
pub type Rect = [f32; 4];

/// The part of the frame that the mouse holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grip {
    Edge,
    NorthWest,
    NorthEast,
    SouthWest,
    SouthEast,
}

const LEAST: [f32; 2] = [200.0, 120.0];

/// The frame after the mouse moved by `dx` and `dy` since it took `grip` of the frame `from`.
pub fn drag(from: Rect, grip: Grip, dx: f32, dy: f32, screen: [f32; 2]) -> Rect {
    let [x, y, w, h] = from;
    let (mut left, mut top, mut right, mut bottom) = (x, y, x + w, y + h);
    if grip == Grip::Edge {
        let left = (x + dx).clamp(0.0, (screen[0] - w).max(0.0));
        let top = (y + dy).clamp(0.0, (screen[1] - h).max(0.0));
        return [left.round(), top.round(), w, h];
    }
    if matches!(grip, Grip::NorthWest | Grip::SouthWest) {
        left = (left + dx).clamp(0.0, right - LEAST[0]);
    } else {
        right = (right + dx).clamp(left + LEAST[0], screen[0].max(left + LEAST[0]));
    }
    if matches!(grip, Grip::NorthWest | Grip::NorthEast) {
        top = (top + dy).clamp(0.0, bottom - LEAST[1]);
    } else {
        bottom = (bottom + dy).clamp(top + LEAST[1], screen[1].max(top + LEAST[1]));
    }
    [left.round(), top.round(), (right - left).round(), (bottom - top).round()]
}

/// A saved frame on a display that may be smaller than the one it was saved on.
pub fn fit(area: Rect, screen: [f32; 2]) -> Rect {
    let w = area[2].clamp(LEAST[0], screen[0].max(LEAST[0]));
    let h = area[3].clamp(LEAST[1], screen[1].max(LEAST[1]));
    [area[0].clamp(0.0, (screen[0] - w).max(0.0)), area[1].clamp(0.0, (screen[1] - h).max(0.0)), w, h]
}

/// A frame to start with: most of the middle of the display, 16 to 9.
pub fn first(screen: [f32; 2]) -> Rect {
    let h = (screen[1] * 0.5).round();
    let w = (h * 16.0 / 9.0).min(screen[0] * 0.8).round();
    [((screen[0] - w) / 2.0).round(), ((screen[1] - h) / 2.2).round(), w, h]
}

/// The middle and the top of the panel: under the frame, or inside it when there is no room.
pub fn panel(area: Rect, screen: [f32; 2], size: [f32; 2]) -> [f32; 2] {
    let middle = (area[0] + area[2] / 2.0).clamp(size[0] / 2.0 + 8.0, (screen[0] - size[0] / 2.0 - 8.0).max(size[0] / 2.0 + 8.0));
    let under = area[1] + area[3] + 14.0;
    let top = if under + size[1] + 8.0 <= screen[1] {
        under
    } else if area[1] >= size[1] + 14.0 + 8.0 {
        area[1] - size[1] - 14.0
    } else {
        area[1] + area[3] - size[1] - 24.0
    };
    [middle.round(), top.round()]
}

/// The same while the mouse moves the frame that was at `from`. The panel stays on its side of
/// the frame, so that it does not jump away from the mouse that holds it.
pub fn panel_on_the_move(from: Rect, area: Rect, screen: [f32; 2], size: [f32; 2]) -> [f32; 2] {
    let ([middle, _], [_, top]) = (panel(area, screen, size), panel(from, screen, size));
    [middle, (top + area[1] - from[1]).clamp(8.0, (screen[1] - size[1] - 8.0).max(8.0)).round()]
}

/// The frame in the desktop's real pixels.
pub fn pixels(area: Rect, origin: (i32, i32), scale: f32) -> recordy_engine::Area {
    let px = |v: f32| (v * scale).round() as i32;
    let (x, y) = (px(area[0]), px(area[1]));
    recordy_engine::Area {
        x: origin.0 + x,
        y: origin.1 + y,
        width: (px(area[0] + area[2]) - x) as u32,
        height: (px(area[1] + area[3]) - y) as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_moving_panel_keeps_its_side_of_the_frame() {
        let (screen, size) = ([1440.0, 900.0], [620.0, 56.0]);
        let from = [240.0, 150.0, 960.0, 540.0];
        // Where nothing is in the way, it is the usual place.
        let near = [200.0, 180.0, 960.0, 540.0];
        assert_eq!(panel_on_the_move(from, near, screen, size), panel(near, screen, size));
        // At the bottom the usual place is over the frame. A held panel waits at the edge.
        let low = [240.0, 360.0, 960.0, 540.0];
        assert!(panel(low, screen, size)[1] < low[1]);
        assert_eq!(panel_on_the_move(from, low, screen, size)[1], 900.0 - 56.0 - 8.0);
    }

    const SCREEN: [f32; 2] = [1920.0, 1080.0];

    #[test]
    fn a_corner_moves_two_sides_and_an_edge_moves_all() {
        let from = [100.0, 100.0, 400.0, 300.0];
        assert_eq!(drag(from, Grip::SouthEast, 50.0, 20.0, SCREEN), [100.0, 100.0, 450.0, 320.0]);
        assert_eq!(drag(from, Grip::NorthWest, 50.0, 20.0, SCREEN), [150.0, 120.0, 350.0, 280.0]);
        assert_eq!(drag(from, Grip::Edge, -500.0, 20.0, SCREEN), [0.0, 120.0, 400.0, 300.0]);
    }

    #[test]
    fn a_frame_never_gets_too_small_or_leaves_the_display() {
        let from = [100.0, 100.0, 400.0, 300.0];
        assert_eq!(drag(from, Grip::NorthWest, 900.0, 900.0, SCREEN), [300.0, 280.0, 200.0, 120.0]);
        assert_eq!(drag(from, Grip::SouthEast, 9000.0, 9000.0, SCREEN), [100.0, 100.0, 1820.0, 980.0]);
        assert_eq!(fit([3000.0, 1200.0, 2500.0, 600.0], SCREEN), [0.0, 480.0, 1920.0, 600.0]);
    }

    #[test]
    fn the_panel_finds_room() {
        let size = [460.0, 56.0];
        assert_eq!(panel([500.0, 100.0, 800.0, 400.0], SCREEN, size), [900.0, 514.0]);
        // At the bottom of the display it goes above the frame.
        assert_eq!(panel([500.0, 600.0, 800.0, 470.0], SCREEN, size), [900.0, 530.0]);
        // Around a full display it goes inside.
        assert_eq!(panel([0.0, 0.0, 1920.0, 1080.0], SCREEN, size), [960.0, 1000.0]);
        // Next to the side of the display it stays whole.
        assert_eq!(panel([0.0, 100.0, 200.0, 200.0], SCREEN, size)[0], 238.0);
    }

    #[test]
    fn points_become_pixels_of_the_right_display() {
        let area = pixels([10.0, 20.0, 100.5, 50.0], (-2560, 0), 1.5);
        assert_eq!((area.x, area.y, area.width, area.height), (-2545, 30, 151, 75));
    }
}
