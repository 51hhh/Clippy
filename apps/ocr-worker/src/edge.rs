mod color;
mod features;

use crate::engine::open_cpu_session;
use clippy_ocr_protocol::{Line, bundle::edge_model};
use features::Graph;
use image::RgbImage;
use ort::{session::Session, value::TensorRef};
use std::{collections::BTreeMap, error::Error, path::PathBuf};

pub(super) struct EdgeModel {
    manifest: PathBuf,
    session: Option<Session>,
}

impl EdgeModel {
    pub(super) fn new(manifest: PathBuf) -> Self {
        Self {
            manifest,
            session: None,
        }
    }

    pub(super) fn partition(
        &mut self,
        image: &RgbImage,
        lines: &[Line],
    ) -> Result<Option<Vec<usize>>, Box<dyn Error>> {
        if self.session.is_none() {
            let Some(model) = edge_model(&self.manifest)? else {
                return Ok(None);
            };
            self.session = Some(
                open_cpu_session(&model).map_err(|e| format!("Cannot initialize EdgeGNN: {e}"))?,
            );
        }
        let session = self.session.as_mut().expect("EdgeGNN 已加载");
        let graph = Graph::from_lines(image, lines)?;
        let n = graph.nodes.len();
        let e = graph.edges.len();
        let outputs = session.run(ort::inputs! {
            "node_features" => TensorRef::from_array_view(([n, 3], graph.nodes.as_flattened()))?,
            "edge_index" => TensorRef::from_array_view(([e, 2], graph.edges.as_flattened()))?,
            "base_edge_features" => TensorRef::from_array_view(([e, 2], graph.base.as_flattened()))?,
            "adv_edge_features" => TensorRef::from_array_view(([e, 17], graph.advanced.as_flattened()))?,
        }).map_err(|e| format!("EdgeGNN inference failed: {e}"))?;
        let (shape, logits) = outputs
            .get("edge_logits")
            .ok_or("Missing EdgeGNN output edge_logits")?
            .try_extract_tensor::<f32>()?;
        if **shape != [e as i64] || !logits.iter().all(|value| value.is_finite()) {
            return Err("Invalid EdgeGNN logits".into());
        }
        let mut labels = components(&graph, logits);
        preserve_visual_runs(&graph, &mut labels);
        Ok(Some(labels))
    }
}

struct Link {
    ends: [usize; 2],
    mean: f64,
    min: f64,
    max: f64,
    reciprocal: bool,
    compatible: bool,
}

fn components(graph: &Graph, logits: &[f32]) -> Vec<usize> {
    let mut pairs = BTreeMap::<_, Vec<_>>::new();
    for (index, &[a, b]) in graph.edges.iter().enumerate() {
        pairs
            .entry([a.min(b) as usize, a.max(b) as usize])
            .or_default()
            .push(index);
    }
    let mut links: Vec<_> = pairs
        .into_iter()
        .map(|(ends, indices)| {
            let scores = indices.iter().map(|&i| sigmoid(logits[i]));
            let count = indices.len() as f64;
            let overlap = indices
                .iter()
                .map(|&i| f64::from(graph.base[i][1]))
                .sum::<f64>()
                / count;
            let feature = |column| {
                indices
                    .iter()
                    .map(|&i| f64::from(graph.advanced[i][column]).abs())
                    .sum::<f64>()
                    / count
            };
            Link {
                ends,
                mean: scores.clone().sum::<f64>() / count,
                min: scores.clone().fold(f64::INFINITY, f64::min),
                max: scores.fold(f64::NEG_INFINITY, f64::max),
                reciprocal: indices.len() == 2,
                compatible: indices.iter().any(|&i| graph.advanced[i][8] >= 0.5)
                    || overlap >= 0.35
                    || (overlap >= 0.15
                        && feature(14) <= 0.7884574
                        && feature(2) <= 1.60
                        && feature(3) <= 1.50
                        && feature(5) <= 1.75
                        && feature(7) <= 2.50),
            }
        })
        .collect();
    links.sort_unstable_by(|a, b| {
        b.mean
            .total_cmp(&a.mean)
            .then(b.max.total_cmp(&a.max))
            .then(a.ends.cmp(&b.ends))
    });

    let mut parents: Vec<_> = (0..graph.nodes.len()).collect();
    let mut sizes = vec![1; parents.len()];
    for link in &links {
        let [a, b] = link.ends.map(|i| root(&parents, i));
        let accept = if link.reciprocal {
            link.mean >= 0.52 && link.min >= 0.49
        } else {
            link.mean >= 0.60 && link.compatible
        };
        if a == b || !accept {
            continue;
        }
        if sizes[a] >= 2 && sizes[b] >= 2 {
            // 两个已成形的段落需要多条边支持，避免一条高分边跨段串联。
            let mut cross = 0;
            let mut supported = false;
            for other in &links {
                let [left, right] = other.ends.map(|i| root(&parents, i));
                if (left == a && right == b) || (left == b && right == a) {
                    cross += 1;
                    supported |= (other.mean >= 0.52 && other.compatible) || other.max >= 0.62;
                }
            }
            if link.mean < if link.reciprocal { 0.60 } else { 0.64 } || cross < 3 || !supported {
                continue;
            }
        }
        join_roots(&mut parents, &mut sizes, a, b);
    }
    (0..parents.len()).map(|i| root(&parents, i)).collect()
}

fn preserve_visual_runs(graph: &Graph, labels: &mut [usize]) {
    let mut sizes = vec![0; labels.len()];
    for &label in labels.iter() {
        sizes[label] += 1;
    }
    let singleton: Vec<_> = labels.iter().map(|&label| sizes[label] == 1).collect();
    for (i, &[above, below]) in graph.edges.iter().enumerate() {
        let (above, below) = (above as usize, below as usize);
        let feature = &graph.advanced[i];
        // 模型常把同一列的正文标成若干单行。只在对齐、字号和行距都连续时接回这些断开的行。
        let consecutive = feature[0] > 0.0
            && (-0.15..=1.0).contains(&feature[1])
            && feature[4] <= 0.35
            && feature[14] <= 1.7_f32.ln()
            && graph.base[i][1] >= 0.8;
        if consecutive && (singleton[above] || singleton[below]) {
            let (a, b) = (root(labels, above), root(labels, below));
            if a != b {
                join_roots(labels, &mut sizes, a, b);
            }
        }
    }
    for i in 0..labels.len() {
        labels[i] = root(labels, i);
    }
}

fn join_roots(parents: &mut [usize], sizes: &mut [usize], mut a: usize, mut b: usize) {
    if sizes[a] < sizes[b] {
        std::mem::swap(&mut a, &mut b);
    }
    parents[b] = a;
    sizes[a] += sizes[b];
}

fn root(parents: &[usize], mut index: usize) -> usize {
    while parents[index] != index {
        index = parents[index];
    }
    index
}

fn sigmoid(logit: f32) -> f64 {
    let value = f64::from(logit);
    if value >= 0.0 {
        1.0 / (1.0 + (-value).exp())
    } else {
        let exponential = value.exp();
        exponential / (1.0 + exponential)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_features_and_logits_connect_the_reciprocal_pair() {
        let line = |y| Line {
            text: "line".into(),
            quad: [[0.0, y], [20.0, y], [20.0, y + 5.0], [0.0, y + 5.0]],
            confidence: 1.0,
        };
        let image = RgbImage::from_pixel(30, 30, image::Rgb([255, 255, 255]));
        let graph = Graph::from_lines(&image, &[line(0.0), line(8.0)]).unwrap();
        assert_eq!(graph.edges, [[0, 1], [1, 0]]);
        assert_eq!(graph.nodes[0][1], 0.25);
        assert_eq!(graph.base, [[0.0, 1.0]; 2]);
        assert_eq!(graph.advanced[0][..4], [1.6, 0.6, 0.0, 0.6]);
        assert_eq!(graph.advanced[1][..4], [-1.6, -0.6, 0.0, 0.6]);
        assert_eq!(components(&graph, &[1.0, 1.0]), [0, 0]);
        let mut disconnected = components(&graph, &[8.0, -1.0]);
        assert_eq!(disconnected, [0, 1]);
        preserve_visual_runs(&graph, &mut disconnected);
        assert_eq!(disconnected, [0, 0]);

        let separated = Graph::from_lines(&image, &[line(0.0), line(13.0)]).unwrap();
        let mut disconnected = components(&separated, &[8.0, -1.0]);
        preserve_visual_runs(&separated, &mut disconnected);
        assert_eq!(disconnected, [0, 1]);
    }
}
