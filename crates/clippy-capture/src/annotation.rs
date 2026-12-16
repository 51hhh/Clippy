//! 标注对象的源像素命中规则和可逆操作记录。

pub type Point = [f64; 2];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bounds {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl Bounds {
    pub fn between([x0, y0]: Point, [x1, y1]: Point) -> Self {
        Self {
            left: x0.min(x1),
            top: y0.min(y1),
            right: x0.max(x1),
            bottom: y0.max(y1),
        }
    }

    pub fn translated(self, [x, y]: Point) -> Self {
        Self {
            left: self.left + x,
            top: self.top + y,
            right: self.right + x,
            bottom: self.bottom + y,
        }
    }

    pub fn normalized(self, [width, height]: Point) -> Self {
        Self {
            left: self.left / width,
            top: self.top / height,
            right: self.right / width,
            bottom: self.bottom / height,
        }
    }

    fn limit_shift(self, [x, y]: Point, canvas: Self) -> Point {
        [
            x.clamp(
                (canvas.left - self.left).min(0.0),
                (canvas.right - self.right).max(0.0),
            ),
            y.clamp(
                (canvas.top - self.top).min(0.0),
                (canvas.bottom - self.bottom).max(0.0),
            ),
        ]
    }

    fn contains(self, [x, y]: Point, padding: f64) -> bool {
        x >= self.left - padding
            && x <= self.right + padding
            && y >= self.top - padding
            && y <= self.bottom + padding
    }
}

#[derive(Clone, Copy)]
pub struct ObjectDrag {
    pub index: usize,
    pub bounds: Bounds,
    origin: Point,
}

impl ObjectDrag {
    pub fn new(index: usize, bounds: Bounds, origin: Point) -> Self {
        Self {
            index,
            bounds,
            origin,
        }
    }

    pub fn offset(self, [x, y]: Point) -> Point {
        self.bounds.limit_shift(
            [x - self.origin[0], y - self.origin[1]],
            Bounds::between([0.0, 0.0], [1.0, 1.0]),
        )
    }
}

pub enum Shape {
    Area(Bounds),
    Rectangle(Bounds),
    Ellipse(Bounds),
    Line([Point; 2]),
    Arrow([Point; 2], f64),
    Stroke(Vec<Point>),
}

impl Shape {
    pub fn text([x, y]: Point, size: f64, text: &str) -> Self {
        let height = (size * 4.0).max(14.0);
        let ems: f64 = text
            .chars()
            .map(|character| {
                if character.is_whitespace() || character.is_control() {
                    0.33
                } else if character <= '\u{024f}' {
                    0.62
                } else {
                    1.0
                }
            })
            .sum();
        Self::Area(Bounds::between(
            [x, y],
            [x + height * ems.max(1.0), y + height * 1.15],
        ))
    }

    pub fn bounds(&self) -> Bounds {
        match *self {
            Self::Area(bounds) | Self::Rectangle(bounds) | Self::Ellipse(bounds) => bounds,
            Self::Line([from, to]) => Bounds::between(from, to),
            Self::Arrow([from, to], size) => {
                let [left, right] = arrow_wings(from, to, size);
                point_bounds(&[from, to, left, right])
            }
            Self::Stroke(ref points) => point_bounds(points),
        }
    }

    pub fn hit(&self, point: Point, reach: f64) -> bool {
        let bounds = self.bounds();
        if !bounds.contains(point, reach) {
            return false;
        }
        let [x, y] = point;
        match *self {
            Self::Area(_) => true,
            Self::Rectangle(_) => {
                (x - bounds.left).abs().min((x - bounds.right).abs()) <= reach
                    || (y - bounds.top).abs().min((y - bounds.bottom).abs()) <= reach
            }
            Self::Ellipse(_) => {
                let rx = ((bounds.right - bounds.left) / 2.0).max(0.001);
                let ry = ((bounds.bottom - bounds.top) / 2.0).max(0.001);
                let dx = (x - bounds.left - rx) / rx;
                let dy = (y - bounds.top - ry) / ry;
                (dx.hypot(dy) - 1.0).abs() * rx.min(ry) <= reach
            }
            Self::Line([from, to]) => segment_distance(point, from, to) <= reach,
            Self::Arrow([from, to], size) => {
                let [left, right] = arrow_wings(from, to, size);
                [[from, to], [to, left], [to, right]]
                    .into_iter()
                    .any(|[start, end]| segment_distance(point, start, end) <= reach)
            }
            Self::Stroke(ref points) => points
                .windows(2)
                .any(|pair| segment_distance(point, pair[0], pair[1]) <= reach),
        }
    }
}

pub fn arrow_wings([x0, y0]: Point, [x1, y1]: Point, size: f64) -> [Point; 2] {
    let angle = (y1 - y0).atan2(x1 - x0);
    let length = (size * 4.0).max(10.0);
    let offset = std::f64::consts::PI / 7.0;
    [angle - offset, angle + offset]
        .map(|direction| [x1 - length * direction.cos(), y1 - length * direction.sin()])
}

fn point_bounds(points: &[Point]) -> Bounds {
    let Some(&first) = points.first() else {
        return Bounds::default();
    };
    points
        .iter()
        .fold(Bounds::between(first, first), |bounds, &[x, y]| Bounds {
            left: bounds.left.min(x),
            top: bounds.top.min(y),
            right: bounds.right.max(x),
            bottom: bounds.bottom.max(y),
        })
}

fn segment_distance([x, y]: Point, [x0, y0]: Point, [x1, y1]: Point) -> f64 {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let length_squared = dx * dx + dy * dy;
    let along = if length_squared == 0.0 {
        0.0
    } else {
        (((x - x0) * dx + (y - y0) * dy) / length_squared).clamp(0.0, 1.0)
    };
    (x - x0 - along * dx).hypot(y - y0 - along * dy)
}

enum Edit<T> {
    Insert(usize, T),
    Remove(usize),
    Replace(usize, T),
    InsertBatch(usize, Vec<T>),
    RemoveBatch(usize, usize),
}

impl<T> Edit<T> {
    fn apply(self, entries: &mut Vec<T>) -> Self {
        match self {
            Self::Insert(index, value) => {
                entries.insert(index, value);
                Self::Remove(index)
            }
            Self::Remove(index) => Self::Insert(index, entries.remove(index)),
            Self::Replace(index, value) => {
                Self::Replace(index, std::mem::replace(&mut entries[index], value))
            }
            Self::InsertBatch(index, values) => {
                let count = values.len();
                entries.splice(index..index, values);
                Self::RemoveBatch(index, count)
            }
            Self::RemoveBatch(index, count) => {
                let removed = entries.drain(index..index + count).collect();
                Self::InsertBatch(index, removed)
            }
        }
    }
}

pub struct History<T> {
    entries: Vec<T>,
    undo: Vec<Edit<T>>,
    redo: Vec<Edit<T>>,
}

impl<T> History<T> {
    pub fn from_annotations(entries: Vec<T>) -> Self {
        // 重开后仍可逐条撤销已加载的标注。
        let undo = (0..entries.len()).map(Edit::Remove).collect();
        Self {
            entries,
            undo,
            redo: Vec::new(),
        }
    }

    pub fn entries(&self) -> &[T] {
        &self.entries
    }

    fn commit(&mut self, edit: Edit<T>) {
        self.undo.push(edit.apply(&mut self.entries));
        self.redo.clear();
    }

    pub fn push(&mut self, value: T) {
        self.commit(Edit::Insert(self.entries.len(), value));
    }

    pub fn push_batch(&mut self, values: Vec<T>) {
        if values.is_empty() {
            return;
        }
        self.commit(Edit::InsertBatch(self.entries.len(), values));
    }

    pub fn remove(&mut self, index: usize) {
        self.commit(Edit::Remove(index));
    }

    pub fn replace(&mut self, index: usize, value: T) {
        self.commit(Edit::Replace(index, value));
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.undo.clear();
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(edit) = self.undo.pop() else {
            return false;
        };
        self.redo.push(edit.apply(&mut self.entries));
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(edit) = self.redo.pop() else {
            return false;
        };
        self.undo.push(edit.apply(&mut self.entries));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outline_hit_leaves_the_interior_and_polyline_gaps_available() {
        let bounds = Bounds::between([12.0, 13.0], [82.0, 73.0]);
        assert!(Shape::Rectangle(bounds).hit([11.0, 40.0], 2.0));
        assert!(!Shape::Rectangle(bounds).hit([47.0, 40.0], 2.0));
        assert!(Shape::Ellipse(bounds).hit([47.0, 12.0], 2.0));
        assert!(!Shape::Ellipse(bounds).hit([47.0, 43.0], 2.0));
        let shape = Shape::Stroke(vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0]]);
        assert!(shape.hit([19.0, 10.0], 2.0));
        assert!(!shape.hit([10.0, 10.0], 2.0));
    }

    #[test]
    fn undo_removal_restores_the_original_order_and_a_new_edit_discards_redo() {
        let mut history = History::from_annotations(vec![1, 2, 3]);
        history.replace(1, 4);
        history.remove(1);
        assert_eq!(history.entries(), [1, 3]);
        assert!(history.undo());
        assert_eq!(history.entries(), [1, 4, 3]);
        assert!(history.undo());
        assert_eq!(history.entries(), [1, 2, 3]);
        assert!(history.redo());
        assert_eq!(history.entries(), [1, 4, 3]);
        history.push(5);
        assert!(!history.can_redo());
    }

    #[test]
    fn push_batch_is_single_atomic_undo_and_redo() {
        let mut history = History::from_annotations(vec![10]);
        history.push_batch(vec![20, 30, 40]);
        assert_eq!(history.entries(), [10, 20, 30, 40]);
        assert!(history.undo());
        assert_eq!(history.entries(), [10]);
        assert!(history.redo());
        assert_eq!(history.entries(), [10, 20, 30, 40]);
    }
}
