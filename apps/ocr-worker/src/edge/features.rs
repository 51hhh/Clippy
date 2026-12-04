use super::color;
use clippy_ocr_protocol::Line;
use image::RgbImage;
use std::{cmp::Ordering, f64::consts::PI};

const EPSILON: f64 = 1e-6;

pub(super) struct Graph {
    pub nodes: Vec<[f32; 3]>,
    pub edges: Vec<[i64; 2]>,
    pub base: Vec<[f32; 2]>,
    pub advanced: Vec<[f32; 17]>,
}

struct Shape {
    longest: f64,
    shortest: f64,
    angle: f64,
}

impl Shape {
    fn from_line(line: &Line) -> Result<Self, &'static str> {
        let quad = line.quad;
        if !quad.iter().flatten().all(|value| value.is_finite()) {
            return Err("EdgeGNN received a non-finite text box");
        }
        let vectors: [[f64; 2]; 4] = std::array::from_fn(|i| {
            let [ax, ay] = quad[i];
            let [bx, by] = quad[(i + 1) % 4];
            [bx - ax, by - ay]
        });
        let lengths = vectors.map(|[x, y]| x.hypot(y));
        let index = (0..4)
            .max_by(|&a, &b| lengths[a].total_cmp(&lengths[b]).then(b.cmp(&a)))
            .unwrap();
        let shortest = lengths.into_iter().fold(f64::INFINITY, f64::min);
        if shortest <= EPSILON {
            return Err("EdgeGNN received a degenerate text box");
        }
        let [x, y] = vectors[index];
        Ok(Self {
            longest: lengths[index],
            shortest,
            angle: (y.atan2(x) + PI / 2.0).rem_euclid(PI) - PI / 2.0,
        })
    }
}

struct Node {
    min: [f64; 2],
    max: [f64; 2],
    center: [f64; 2],
    width: f64,
    height: f64,
    length: f64,
    color: [[f64; 3]; 2],
}

struct Pair {
    dx: f64,
    dy: f64,
    distance: f64,
    overlap: f64,
    height: f64,
    gap: f64,
}

impl Pair {
    fn new(from: &Node, to: &Node) -> Self {
        let dx = to.center[0] - from.center[0];
        let dy = to.center[1] - from.center[1];
        let overlap = from.max[0].min(to.max[0]) - from.min[0].max(to.min[0]);
        Self {
            dx,
            dy,
            distance: dx.hypot(dy),
            overlap: overlap.max(0.0) / from.width.min(to.width).max(EPSILON),
            height: (from.height + to.height) / 2.0,
            gap: if dy >= 0.0 {
                to.min[1] - from.max[1]
            } else {
                to.max[1] - from.min[1]
            },
        }
    }

    fn gap_in_line_heights(&self) -> f64 {
        self.gap.abs() / self.height
    }
}

impl Graph {
    pub(super) fn from_lines(image: &RgbImage, lines: &[Line]) -> Result<Self, &'static str> {
        if lines.len() < 2 {
            return Err("EdgeGNN requires at least two text lines");
        }
        let shapes = lines
            .iter()
            .map(Shape::from_line)
            .collect::<Result<Vec<_>, _>>()?;
        let angle = lower_median(shapes.iter().map(|shape| shape.angle), 0.0);
        let (sin, cos) = angle.sin_cos();
        let scale = 32.0 / lower_median(shapes.iter().map(|shape| shape.shortest), 1.0);
        // 复用旧版特征规范，尺度和方向以全图文字框的下中位数为准。
        let nodes: Vec<_> = lines
            .iter()
            .zip(&shapes)
            .map(|(line, shape)| {
                let mut min = [f64::INFINITY; 2];
                let mut max = [f64::NEG_INFINITY; 2];
                for [x, y] in line.quad {
                    let point = [(x * cos + y * sin) * scale, (-x * sin + y * cos) * scale];
                    for axis in 0..2 {
                        min[axis] = min[axis].min(point[axis]);
                        max[axis] = max[axis].max(point[axis]);
                    }
                }
                Node {
                    min,
                    max,
                    center: [(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0],
                    width: max[0] - min[0],
                    height: (shape.shortest * scale).max(EPSILON),
                    length: ((shape.longest * scale).max(EPSILON) / 32.0).ln_1p(),
                    color: color::features(image, line.quad),
                }
            })
            .collect();
        let pairs: Vec<Vec<_>> = nodes
            .iter()
            .map(|from| nodes.iter().map(|to| Pair::new(from, to)).collect())
            .collect();
        let nearest: Vec<_> = pairs
            .iter()
            .enumerate()
            .map(|(i, row)| {
                closest(others(i, nodes.len()), |j| {
                    let pair = &row[j];
                    [
                        f64::from(u8::from(pair.overlap <= 0.1)),
                        pair.dy.abs(),
                        pair.dx.abs(),
                    ]
                })
                .expect("图分组至少有两行")
            })
            .collect();
        let gaps: Vec<_> = nearest
            .iter()
            .enumerate()
            .map(|(i, &j)| pairs[i][j].gap.abs())
            .filter(|&gap| gap > EPSILON)
            .collect();
        let median_gap = lower_median(gaps.iter().copied(), 32.0);
        let deviation = lower_median(gaps.iter().map(|gap| (gap - median_gap).abs()), 0.0).max(8.0);
        let neighborhoods: Vec<_> = nodes
            .iter()
            .enumerate()
            .map(|(i, node)| neighborhood(i, node, &nodes, &pairs[i], median_gap, deviation))
            .collect();

        let mut graph = Self {
            nodes: nodes
                .iter()
                .zip(shapes)
                .map(|(node, shape)| {
                    [
                        node.length as f32,
                        (shape.shortest / shape.longest) as f32,
                        node.color[0][2] as f32,
                    ]
                })
                .collect(),
            edges: Vec::new(),
            base: Vec::new(),
            advanced: Vec::new(),
        };
        for (i, from) in nodes.iter().enumerate() {
            let row = &pairs[i];
            let (src, rest) = (neighborhoods[i], others(i, nodes.len()));
            let mut neighbors: Vec<_> = rest.clone().collect();
            let by_distance = |&a: &usize, &b: &usize| {
                row[a].distance.total_cmp(&row[b].distance).then(a.cmp(&b))
            };
            neighbors.sort_unstable_by(by_distance);
            neighbors.truncate(11);
            for sign in [-1.0, 1.0] {
                neighbors.extend(closest(
                    rest.clone().filter(|&j| sign * row[j].dy > 0.0),
                    |j| [row[j].dy.abs(), row[j].distance],
                ));
            }
            neighbors.extend(closest(
                rest.clone().filter(|&j| row[j].overlap > 0.0),
                |j| [-row[j].overlap, row[j].distance],
            ));
            neighbors.extend(closest(rest, |j| {
                [
                    (from.min[0] - nodes[j].min[0]).abs(),
                    row[j].dy.abs(),
                    row[j].distance,
                ]
            }));
            neighbors.sort_unstable_by(by_distance);
            neighbors.dedup();

            for j in neighbors {
                let to = &nodes[j];
                let pair = &row[j];
                let h = pair.height;
                let dst = neighborhoods[j];
                graph.edges.push([i as i64, j as i64]);
                graph
                    .base
                    .push([(from.length - to.length).abs() as f32, pair.overlap as f32]);
                graph.advanced.push(
                    [
                        pair.dy / h,
                        pair.gap / h,
                        pair.dx / h,
                        pair.gap_in_line_heights(),
                        (from.min[0] - to.min[0]).abs() / h,
                        pair.dx.abs() / h,
                        (from.max[0] - to.max[0]).abs() / h,
                        (pair.gap.abs() - median_gap).abs() / deviation,
                        f64::from(u8::from(nearest[i] == j && nearest[j] == i)),
                        (src[0] - dst[0]).abs(),
                        (src[1] - dst[1]).abs(),
                        (src[2] - dst[2]).abs(),
                        src[3].min(dst[3]) / src[3].max(dst[3]).max(EPSILON),
                        (src[4] - dst[4]).abs(),
                        (from.height.max(to.height) / from.height.min(to.height)).ln(),
                        color_distance(from.color[0], to.color[0]),
                        color_distance(from.color[1], to.color[1]),
                    ]
                    .map(|value| value as f32),
                );
            }
        }
        Ok(graph)
    }
}

fn neighborhood(
    i: usize,
    node: &Node,
    nodes: &[Node],
    pairs: &[Pair],
    median_gap: f64,
    deviation: f64,
) -> [f64; 5] {
    let neighbors: Vec<_> = others(i, nodes.len())
        .filter(|&j| pairs[j].overlap >= 0.15 && pairs[j].dy.abs() <= 7.0 * pairs[j].height)
        .collect();
    let width_rank = if neighbors.len() < 2 {
        0.5
    } else {
        let smaller = neighbors
            .iter()
            .filter(|&&j| nodes[j].width < node.width)
            .count();
        let equal = neighbors
            .iter()
            .filter(|&&j| nodes[j].width == node.width)
            .count();
        (2 * smaller + equal.saturating_sub(1)) as f64 / (2 * (neighbors.len() - 1)) as f64
    };
    let dense = neighbors
        .iter()
        .filter(|&&j| {
            (pairs[j].gap.abs() - median_gap).abs() / deviation <= 2.5
                && pairs[j].gap_in_line_heights() <= 1.75
        })
        .count();
    let vertical = |sign: f64| {
        neighbors
            .iter()
            .filter(|&&j| pairs[j].dy * sign > 0.0)
            .map(|&j| pairs[j].gap_in_line_heights())
            .min_by(f64::total_cmp)
            .unwrap_or(median_gap / node.height)
    };
    [
        (node.min[0] - lower_median(neighbors.iter().map(|&j| nodes[j].min[0]), node.min[0]))
            / node.height,
        (node.max[0] - lower_median(neighbors.iter().map(|&j| nodes[j].max[0]), node.max[0]))
            / node.height,
        width_rank,
        dense as f64,
        vertical(1.0) - vertical(-1.0),
    ]
}

fn color_distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    a.into_iter()
        .zip(b)
        .map(|(x, y)| (x - y).powi(2))
        .sum::<f64>()
        .sqrt()
}

fn others(index: usize, count: usize) -> impl Iterator<Item = usize> + Clone {
    (0..count).filter(move |&j| j != index)
}

fn closest<const N: usize>(
    indices: impl Iterator<Item = usize>,
    key: impl Fn(usize) -> [f64; N],
) -> Option<usize> {
    indices.min_by(|&a, &b| {
        key(a)
            .into_iter()
            .zip(key(b))
            .map(|(left, right)| left.total_cmp(&right))
            .find(|&order| order != Ordering::Equal)
            .unwrap_or_else(|| a.cmp(&b))
    })
}

fn lower_median(values: impl Iterator<Item = f64>, default: f64) -> f64 {
    let mut values: Vec<_> = values.collect();
    if values.is_empty() {
        return default;
    }
    let center = (values.len() - 1) / 2;
    *values.select_nth_unstable_by(center, f64::total_cmp).1
}
