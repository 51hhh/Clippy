use crate::engine::open_cpu_session;
use clippy_ocr_protocol::{Rotation, bundle::document_orientation_model};
use image::{GenericImageView, RgbImage, imageops};
use oar_ocr::processors::BoundingBox;
use ort::{session::Session, value::Tensor};
use std::{error::Error, path::PathBuf};

pub(super) struct DocumentOrientation {
    model: PathBuf,
    session: Option<Session>,
}

impl DocumentOrientation {
    pub(super) fn new(model: PathBuf) -> Self {
        Self {
            model,
            session: None,
        }
    }

    pub(super) fn classify(
        &mut self,
        image: &RgbImage,
        boxes: &[BoundingBox],
    ) -> Result<Rotation, Box<dyn Error>> {
        const SIDE: usize = 224;
        const AREA: usize = SIDE * SIDE;
        const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
        const STD: [f32; 3] = [0.229, 0.224, 0.225];
        const CLASSES: [Rotation; 4] = [
            Rotation::Upright,
            Rotation::Ccw90,
            Rotation::Ccw180,
            Rotation::Ccw270,
        ];

        // 让 PaddleX 的中心裁切落在文字区域内。宽截图的几何中心可能只有留白。
        let [x, y, width, height] = text_area(image, boxes);
        let short = width.min(height);
        let center = imageops::crop_imm(
            image,
            x + (width - short) / 2,
            y + (height - short) / 2,
            short,
            short,
        );
        let resized = imageops::resize(&*center, 256, 256, imageops::FilterType::Triangle);
        let crop = imageops::crop_imm(&resized, 16, 16, SIDE as u32, SIDE as u32);
        let mut data = vec![0.0; 3 * AREA];
        for (index, (_, _, pixel)) in crop.pixels().enumerate() {
            for channel in 0..3 {
                data[channel * AREA + index] =
                    (f32::from(pixel.0[channel]) / 255.0 - MEAN[channel]) / STD[channel];
            }
        }

        if self.session.is_none() {
            self.session = Some(open_cpu_session(&document_orientation_model(&self.model)?)?);
        }
        let session = self.session.as_mut().expect("整图方向模型已加载");
        let input = Tensor::from_array(([1, 3, SIDE, SIDE], data.into_boxed_slice()))?;
        let outputs = session.run(ort::inputs![input])?;
        if outputs.len() == 0 {
            return Err("Missing document orientation output".into());
        }
        let (_, scores) = outputs[0].try_extract_tensor::<f32>()?;
        if scores.len() != CLASSES.len() || !scores.iter().all(|p| (0.0..=1.0).contains(p)) {
            return Err("Invalid document orientation scores".into());
        }
        let (class, &score) = scores
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.total_cmp(b))
            .expect("整图方向模型返回四项分类");
        Ok(if score >= 0.8 {
            CLASSES[class]
        } else {
            Rotation::Upright
        })
    }
}

fn text_area(image: &RgbImage, boxes: &[BoundingBox]) -> [u32; 4] {
    let (img_width, img_height) = (image.width(), image.height());
    let mut min = [f32::INFINITY; 2];
    let mut max = [f32::NEG_INFINITY; 2];
    for point in boxes.iter().flat_map(|bounds| &bounds.points) {
        if !point.x.is_finite() || !point.y.is_finite() {
            return [0, 0, img_width, img_height];
        }
        for (axis, coordinate) in [point.x, point.y].into_iter().enumerate() {
            min[axis] = min[axis].min(coordinate);
            max[axis] = max[axis].max(coordinate);
        }
    }
    if !(min[0].is_finite() && min[1].is_finite() && max[0].is_finite() && max[1].is_finite()) {
        return [0, 0, img_width, img_height];
    }
    let margin = ((max[0] - min[0]).min(max[1] - min[1]) / 16.0)
        .floor()
        .max(4.0);
    let x = ((min[0] - margin).floor().max(0.0) as u32).min(img_width);
    let y = ((min[1] - margin).floor().max(0.0) as u32).min(img_height);
    let right = ((max[0] + margin).ceil().max(0.0) as u32).min(img_width);
    let bottom = ((max[1] + margin).ceil().max(0.0) as u32).min(img_height);
    if right <= x || bottom <= y {
        return [0, 0, img_width, img_height];
    }
    [x, y, right - x, bottom - y]
}

#[cfg(test)]
mod tests {
    use super::text_area;
    use image::RgbImage;
    use oar_ocr::processors::{BoundingBox, Point};

    #[test]
    fn text_area_guards_empty_and_degenerate_boxes() {
        let image = RgbImage::new(320, 200);
        assert_eq!(text_area(&image, &[]), [0, 0, 320, 200]);

        let degenerate = BoundingBox {
            points: vec![Point::new(-20.0, -20.0), Point::new(-10.0, -10.0)],
        };
        assert_eq!(text_area(&image, &[degenerate]), [0, 0, 320, 200]);
    }
}
