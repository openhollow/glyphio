//! Picking a region or a window out of a frozen picture of the desktop: the arithmetic, apart
//! from any OS so every host tests it. Coordinates are desktop pixels; displays to the left of
//! or above the main one make them negative.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Area {
    pub fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self { left, top, right, bottom }
    }
    pub fn width(&self) -> i32 {
        self.right - self.left
    }
    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
    pub fn is_empty(&self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }
    pub fn contains(&self, (x, y): (i32, i32)) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
    /// The overlap, empty when there is none.
    pub fn clip(&self, to: &Area) -> Area {
        let clipped = Area {
            left: self.left.max(to.left),
            top: self.top.max(to.top),
            right: self.right.min(to.right),
            bottom: self.bottom.min(to.bottom),
        };
        if clipped.is_empty() {
            Area::default()
        } else {
            clipped
        }
    }
    fn pixels(&self) -> i64 {
        if self.is_empty() {
            0
        } else {
            i64::from(self.width()) * i64::from(self.height())
        }
    }
}

/// One display: where it is, and how many pixels it uses per logical unit (1.5 at 150%).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Display {
    pub area: Area,
    pub scale: f64,
}

/// The smallest area holding every display: what the frozen picture covers.
pub fn desktop(displays: &[Display]) -> Area {
    let mut all = displays.iter().map(|d| d.area);
    let Some(first) = all.next() else {
        return Area::default();
    };
    all.fold(first, |a, b| Area {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    })
}

/// The scale of the display holding most of `area`, for sizing the banner drawn on it.
pub fn scale_of(area: &Area, displays: &[Display]) -> f64 {
    displays
        .iter()
        .max_by_key(|d| area.clip(&d.area).pixels())
        .map_or(1.0, |d| d.scale)
}

/// Less movement than this between press and release is a click, not a region.
const MIN_DRAG: i32 = 4;

/// What the user is pointing at while choosing.
pub struct Selection {
    desktop: Area,
    /// Front to back. Empty when picking a region.
    windows: Vec<Area>,
    region: bool,
    from: Option<(i32, i32)>,
    current: Area,
}

impl Selection {
    pub fn region(desktop: Area) -> Self {
        Self { desktop, windows: Vec::new(), region: true, from: None, current: Area::default() }
    }

    pub fn window(desktop: Area, windows: Vec<Area>) -> Self {
        Self { desktop, windows, region: false, from: None, current: Area::default() }
    }

    /// What is highlighted now; empty for nothing.
    pub fn current(&self) -> Area {
        self.current
    }

    pub fn moved(&mut self, at: (i32, i32)) {
        if self.region {
            if let Some(from) = self.from {
                // The pixel under the pointer is included at both ends.
                self.current = Area {
                    left: from.0.min(at.0),
                    top: from.1.min(at.1),
                    right: from.0.max(at.0) + 1,
                    bottom: from.1.max(at.1) + 1,
                }
                .clip(&self.desktop);
            }
        } else {
            let hit = self.windows.iter().find(|w| w.contains(at));
            self.current = hit.map(|w| w.clip(&self.desktop)).unwrap_or_default();
        }
    }

    pub fn pressed(&mut self, at: (i32, i32)) {
        self.from = Some(at);
        self.moved(at);
    }

    /// The button came up: the chosen area, or `None` to keep choosing.
    pub fn released(&mut self, at: (i32, i32)) -> Option<Area> {
        self.from?;
        self.moved(at);
        self.from = None;
        let picked = self.current;
        let too_small = self.region && picked.width() < MIN_DRAG && picked.height() < MIN_DRAG;
        if picked.is_empty() || too_small {
            self.current = Area::default();
            return None;
        }
        Some(picked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 4K display at 150% with a 1080p one to its left, standing a little higher.
    fn displays() -> Vec<Display> {
        vec![
            Display { area: Area::new(0, 0, 3840, 2160), scale: 1.5 },
            Display { area: Area::new(-1920, -200, 0, 880), scale: 1.0 },
        ]
    }

    #[test]
    fn the_desktop_spans_displays_left_of_and_above_the_main_one() {
        assert_eq!(desktop(&displays()), Area::new(-1920, -200, 3840, 2160));
        assert!(desktop(&[]).is_empty());
    }

    #[test]
    fn a_drag_in_any_direction_across_displays_is_one_region() {
        let mut s = Selection::region(desktop(&displays()));
        s.pressed((100, 300));
        s.moved((-50, 200));
        assert_eq!(s.current(), Area::new(-50, 200, 101, 301));
        assert_eq!(s.released((-100, 100)), Some(Area::new(-100, 100, 101, 301)));
    }

    #[test]
    fn a_drag_past_the_edge_stops_at_the_edge() {
        let mut s = Selection::region(Area::new(0, 0, 100, 100));
        s.pressed((90, 90));
        assert_eq!(s.released((500, 95)), Some(Area::new(90, 90, 100, 96)));
    }

    #[test]
    fn a_click_is_not_a_region_and_leaves_the_picker_open() {
        let mut s = Selection::region(Area::new(0, 0, 100, 100));
        s.pressed((10, 10));
        assert_eq!(s.released((11, 11)), None);
        assert!(s.current().is_empty());
        // Moving with nothing pressed selects nothing.
        s.moved((50, 50));
        assert!(s.current().is_empty());
        assert_eq!(s.released((50, 50)), None);
    }

    #[test]
    fn a_thin_strip_is_a_region() {
        let mut s = Selection::region(Area::new(0, 0, 100, 100));
        s.pressed((10, 10));
        assert_eq!(s.released((90, 10)), Some(Area::new(10, 10, 91, 11)));
    }

    #[test]
    fn the_front_window_under_the_pointer_is_picked_and_clipped_to_the_desktop() {
        let front = Area::new(50, 50, 150, 150);
        let back = Area::new(-20, 0, 400, 300);
        let mut s = Selection::window(Area::new(0, 0, 300, 200), vec![front, back]);
        s.moved((60, 60));
        assert_eq!(s.current(), front);
        s.moved((10, 10));
        assert_eq!(s.current(), Area::new(0, 0, 300, 200));
        s.pressed((60, 60));
        assert_eq!(s.released((60, 60)), Some(front));
    }

    #[test]
    fn a_click_on_no_window_keeps_choosing() {
        let mut s = Selection::window(Area::new(0, 0, 300, 200), vec![Area::new(0, 0, 10, 10)]);
        s.pressed((100, 100));
        assert_eq!(s.released((100, 100)), None);
    }

    #[test]
    fn the_scale_is_that_of_the_display_holding_most_of_the_area() {
        let d = displays();
        assert_eq!(scale_of(&Area::new(-100, 0, 500, 100), &d), 1.5);
        assert_eq!(scale_of(&Area::new(-900, 0, 100, 100), &d), 1.0);
        assert_eq!(scale_of(&Area::new(0, 0, 1, 1), &[]), 1.0);
    }
}
