//! The whiteboard: freehand strokes over the game.
//!
//! Strokes are polylines in the canvas element's own coordinates (Rune reports drag
//! positions relative to the element, so no conversion is needed) and are painted as
//! a single vector shape. Deliberately transient: a scratch pad, not a document.

use rune::{Color, Shape};

/// Minimum pointer travel before a new point is recorded. Keeps a slow stroke from
/// storing thousands of near-identical points.
const MIN_STEP: f32 = 2.0;

pub const PALETTE: [(&str, Color); 5] = [
    ("Amber", Color { r: 1.0, g: 0.45, b: 0.15, a: 1.0 }),
    ("Red", Color { r: 0.96, g: 0.28, b: 0.28, a: 1.0 }),
    ("Cyan", Color { r: 0.25, g: 0.85, b: 0.95, a: 1.0 }),
    ("Green", Color { r: 0.35, g: 0.88, b: 0.45, a: 1.0 }),
    ("White", Color { r: 0.96, g: 0.96, b: 0.96, a: 1.0 }),
];

pub const WIDTHS: [(&str, f32); 3] = [
    ("S", 2.0),
    ("M", 3.5),
    ("L", 6.0),
];

#[derive(Debug, Clone, PartialEq)]
pub struct Stroke {
    pub points: Vec<[f32; 2]>,
    pub color: Color,
    pub width: f32,
}

#[derive(Debug)]
pub struct Board {
    strokes: Vec<Stroke>,
    redo: Vec<Stroke>,
    drawing: Option<usize>,
    pub color_index: usize,
    pub width_index: usize,
}

impl Default for Board {
    fn default() -> Self {
        Self {
            strokes: Vec::new(),
            redo: Vec::new(),
            drawing: None,
            color_index: 0,
            width_index: 1,
        }
    }
}

impl Board {
    pub fn current_color(&self) -> Color {
        PALETTE.get(self.color_index).map_or(PALETTE[0].1, |(_, c)| *c)
    }

    pub fn current_width(&self) -> f32 {
        WIDTHS.get(self.width_index).map_or(WIDTHS[1].1, |(_, w)| *w)
    }

    pub fn set_color(&mut self, index: usize) {
        if index < PALETTE.len() {
            self.color_index = index;
        }
    }

    pub fn set_width(&mut self, index: usize) {
        if index < WIDTHS.len() {
            self.width_index = index;
        }
    }

    pub fn begin(&mut self, x: f32, y: f32) {
        self.redo.clear();
        let color = self.current_color();
        let width = self.current_width();
        self.strokes.push(Stroke { points: vec![[x, y]], color, width });
        self.drawing = Some(self.strokes.len() - 1);
    }

    pub fn extend(&mut self, x: f32, y: f32) {
        let Some(index) = self.drawing else { return };
        let Some(stroke) = self.strokes.get_mut(index) else { return };
        match stroke.points.last() {
            Some(last) if (last[0] - x).abs() < MIN_STEP && (last[1] - y).abs() < MIN_STEP => {}
            _ => stroke.points.push([x, y]),
        }
    }

    pub fn end(&mut self) {
        self.drawing = None;
    }

    pub fn undo(&mut self) -> bool {
        self.drawing = None;
        if let Some(stroke) = self.strokes.pop() {
            self.redo.push(stroke);
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        self.drawing = None;
        if let Some(stroke) = self.redo.pop() {
            self.strokes.push(stroke);
            true
        } else {
            false
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.strokes.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn clear(&mut self) {
        self.strokes.clear();
        self.redo.clear();
        self.drawing = None;
    }

    #[allow(dead_code)] // used by tests
    pub fn is_empty(&self) -> bool {
        self.strokes.is_empty()
    }

    #[allow(dead_code)] // used by tests
    pub fn point_count(&self) -> usize {
        self.strokes.iter().map(|s| s.points.len()).sum()
    }

    /// All strokes rendered with each stroke's own colour and brush width.
    pub fn shape_colored(&self) -> Shape {
        let mut shape = Shape::new();
        for stroke in &self.strokes {
            let points: Vec<[f32; 2]> = match stroke.points.as_slice() {
                [] => continue,
                [only] => vec![*only, [only[0] + 0.6, only[1] + 0.6]],
                many => many.to_vec(),
            };
            shape = shape.stroke(points, stroke.width, stroke.color);
        }
        shape
    }

    /// All strokes as one shape. Single-point strokes (a tap) are drawn as a short
    /// segment so a click leaves a visible dot.
    #[allow(dead_code)]
    pub fn shape(&self, color: Color, width: f32) -> Shape {
        let mut shape = Shape::new();
        for stroke in &self.strokes {
            let points: Vec<[f32; 2]> = match stroke.points.as_slice() {
                [] => continue,
                [only] => vec![*only, [only[0] + 0.6, only[1] + 0.6]],
                many => many.to_vec(),
            };
            shape = shape.stroke(points, width, color);
        }
        shape
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_becomes_one_stroke() {
        let mut b = Board::default();
        b.begin(10.0, 10.0);
        b.extend(20.0, 10.0);
        b.extend(30.0, 12.0);
        b.end();
        assert!(!b.is_empty());
        assert_eq!(b.point_count(), 3);
    }

    #[test]
    fn tiny_movements_are_not_recorded() {
        let mut b = Board::default();
        b.begin(10.0, 10.0);
        for i in 0..50 {
            b.extend(10.0 + i as f32 * 0.1, 10.0);
        }
        b.end();
        // 5 points of drift at 0.1 each stays under MIN_STEP most of the time, so the
        // stroke stays short rather than holding every sample.
        assert!(b.point_count() < 10, "got {}", b.point_count());
    }

    #[test]
    fn moves_before_a_press_are_ignored() {
        let mut b = Board::default();
        b.extend(1.0, 1.0);
        assert_eq!(b.point_count(), 0);
        assert!(b.is_empty());
    }

    #[test]
    fn two_drags_are_two_strokes() {
        let mut b = Board::default();
        b.begin(0.0, 0.0);
        b.extend(50.0, 0.0);
        b.end();
        b.begin(0.0, 50.0);
        b.extend(50.0, 50.0);
        b.end();
        assert_eq!(b.strokes.len(), 2);
        assert_eq!(b.point_count(), 4);
    }

    #[test]
    fn clear_empties_everything() {
        let mut b = Board::default();
        b.begin(0.0, 0.0);
        b.end();
        b.clear();
        assert!(b.is_empty());
        assert_eq!(b.point_count(), 0);
        assert!(!b.can_undo());
        assert!(!b.can_redo());
    }

    #[test]
    fn undo_redo_and_per_stroke_styles() {
        let mut b = Board::default();
        b.set_color(2);
        b.set_width(2);
        b.begin(0.0, 0.0);
        b.extend(20.0, 20.0);
        b.end();
        assert!(b.can_undo());
        assert!(!b.can_redo());
        assert_eq!(b.strokes[0].color, PALETTE[2].1);
        assert_eq!(b.strokes[0].width, WIDTHS[2].1);

        assert!(b.undo());
        assert!(b.is_empty());
        assert!(b.can_redo());
        assert!(b.redo());
        assert_eq!(b.strokes.len(), 1);

        // New stroke clears redo history.
        assert!(b.undo());
        b.set_color(1);
        b.begin(5.0, 5.0);
        b.end();
        assert!(!b.can_redo());
    }
}
