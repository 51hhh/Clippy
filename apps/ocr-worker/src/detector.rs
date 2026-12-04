use image::{DynamicImage, RgbImage};
use oar_ocr::{
    core::{OCRError, config::OrtSessionConfig},
    models::detection::db::{DBModel, DBModelBuilder, DBPostprocessConfig, DBPreprocessConfig},
    processors::{
        BoundingBox, ColorOrder, DetResizeForTest, LimitType, NormalizeImage, TensorLayout,
    },
};

const DEFAULT_SIDE_LIMIT: u32 = 1280;
const LARGE_SIDE_LIMIT: u32 = 1600;
const LARGE_IMAGE_EDGE: u32 = 1920;
const MAX_SIDE_LIMIT: u32 = 4000;
const SCORE_THRESHOLD: f32 = 0.2;
const BOX_THRESHOLD: f32 = 0.45;
const UNCLIP_RATIO: f32 = 1.4;

pub(super) struct Detector {
    model: DBModel,
    large_resize: DetResizeForTest,
    normalizer: NormalizeImage,
}

impl Detector {
    pub(super) fn open(model: Vec<u8>, session: OrtSessionConfig) -> Result<Self, OCRError> {
        let model = DBModelBuilder::new()
            .with_ort_config(session)
            .preprocess_config(DBPreprocessConfig {
                limit_side_len: Some(DEFAULT_SIDE_LIMIT),
                limit_type: Some(LimitType::Max),
                max_side_limit: Some(MAX_SIDE_LIMIT),
                resize_long: None,
            })
            .postprocess_config(DBPostprocessConfig {
                score_threshold: SCORE_THRESHOLD,
                box_threshold: BOX_THRESHOLD,
                unclip_ratio: UNCLIP_RATIO,
                max_candidates: 3000,
                ..Default::default()
            })
            .build(model)?;
        let large_resize = DetResizeForTest::new(
            None,
            None,
            None,
            Some(LARGE_SIDE_LIMIT),
            Some(LimitType::Max),
            None,
            Some(MAX_SIDE_LIMIT),
        );
        // 大图只改检测分辨率，沿用 DB 模型的 BGR 归一化并复用同一个会话。
        let normalizer = NormalizeImage::with_color_order(
            Some(1.0 / 255.0),
            Some(vec![0.485, 0.456, 0.406]),
            Some(vec![0.229, 0.224, 0.225]),
            Some(TensorLayout::CHW),
            Some(ColorOrder::BGR),
        )?;
        Ok(Self {
            model,
            large_resize,
            normalizer,
        })
    }

    pub(super) fn boxes(&self, image: &RgbImage) -> Result<Vec<BoundingBox>, OCRError> {
        let output = if uses_large_limit(image.width(), image.height()) {
            let (images, shapes) = self.large_resize.apply(
                vec![DynamicImage::ImageRgb8(image.clone())],
                None,
                None,
                None,
            );
            let tensor = self.normalizer.normalize_batch_to(images)?;
            let heatmap = self.model.infer(&tensor)?;
            self.model.postprocess(
                &heatmap,
                shapes,
                SCORE_THRESHOLD,
                BOX_THRESHOLD,
                UNCLIP_RATIO,
            )
        } else {
            self.model.forward(
                vec![image.clone()],
                SCORE_THRESHOLD,
                BOX_THRESHOLD,
                UNCLIP_RATIO,
            )?
        };
        let [boxes]: [_; 1] = output.boxes.try_into().expect("单图请求只返回一项检测结果");
        Ok(boxes)
    }
}

fn uses_large_limit(width: u32, height: u32) -> bool {
    width.max(height) >= LARGE_IMAGE_EDGE
}

#[cfg(test)]
mod tests {
    use super::uses_large_limit;

    #[test]
    fn large_limit_starts_at_1920_on_either_axis() {
        assert!(!uses_large_limit(1919, 1080));
        assert!(!uses_large_limit(1080, 1919));
        assert!(uses_large_limit(1920, 1080));
        assert!(uses_large_limit(1080, 1920));
    }
}
