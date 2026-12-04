use crate::{detector::Detector, document_orientation::DocumentOrientation, edge::EdgeModel};
use clippy_ocr_protocol::{
    Line, MAX_LINES, Recognition, Rotation,
    bundle::{
        DETECTOR, DICTIONARY, DOCUMENT_ORIENTATION, LINE_ORIENTATION, RECOGNIZER, RUNTIME,
        verified_model_bytes, verify_model,
    },
};
use image::{RgbImage, imageops};
use oar_ocr::{
    core::{
        OCRError,
        config::OrtSessionConfig,
        traits::{
            OrtConfigurable,
            adapter::{AdapterBuilder, ModelAdapter},
            task::ImageTaskInput,
        },
    },
    domain::adapters::{
        TextLineOrientationAdapter, TextLineOrientationAdapterBuilder, TextRecognitionAdapter,
        TextRecognitionAdapterBuilder,
    },
    oarocr::{CtcDecoding, RecognitionPreprocessing},
    processors::{BoundingBox, quad_box_order},
    utils::get_rotate_crop_image,
};
use ort::session::Session;
use std::{error::Error, path::Path, sync::Arc};

pub(super) struct Engine {
    detector: Detector,
    orientation: TextLineOrientationAdapter,
    recognizer: TextRecognitionAdapter,
    document_orientation: DocumentOrientation,
    edge: Option<EdgeModel>,
}

const INTRA_THREADS: usize = 2;
const INTER_THREADS: usize = 1;
const SPIN_OPTIONS: [&str; 2] = [
    "session.intra_op.allow_spinning",
    "session.inter_op.allow_spinning",
];

pub(super) fn open_cpu_session(model: &[u8]) -> Result<Session, Box<dyn Error>> {
    let environment = oar_ocr::core::inference::initialize_ort_environment()?;
    Ok(Session::builder(&environment)?
        .with_intra_threads(INTRA_THREADS)?
        .with_inter_threads(INTER_THREADS)?
        .with_parallel_execution(false)?
        .with_config_entry(SPIN_OPTIONS[0], "0")?
        .with_config_entry(SPIN_OPTIONS[1], "0")?
        .commit_from_memory(model)?)
}

impl Engine {
    pub(super) fn open(
        bundle: &Path,
        edge_manifest: Option<&Path>,
    ) -> Result<Self, Box<dyn Error>> {
        let models = bundle.join("models");
        // 先校验随包按需加载的整图方向模型；其余 Eager 资源直接从已校验字节构建会话以消除 TOCTOU。
        verify_model(&models, DOCUMENT_ORIENTATION)?;
        // 截图尺寸交替时也让 CPU 会话归还临时缓冲区。
        let environment = ort::init_from(bundle.join(RUNTIME))?
            .with_execution_providers([ort::ep::CPU::default()
                .with_arena_allocator(false)
                .build()
                .error_on_failure()])
            .build()?;
        oar_ocr::core::inference::set_ort_environment(environment)?;
        let session = OrtSessionConfig::default()
            .with_intra_threads(INTRA_THREADS)
            .with_inter_threads(INTER_THREADS)
            .with_parallel_execution(false)
            .add_config_entry(SPIN_OPTIONS[0], "0")
            .add_config_entry(SPIN_OPTIONS[1], "0");
        let detector = Detector::open(verified_model_bytes(&models, DETECTOR)?, session.clone())?;
        let orientation = TextLineOrientationAdapterBuilder::new()
            .with_ort_config(session.clone())
            .build(verified_model_bytes(&models, LINE_ORIENTATION)?)?;
        let dictionary = String::from_utf8(verified_model_bytes(&models, DICTIONARY)?)?;
        let recognizer = TextRecognitionAdapterBuilder::new()
            .with_ort_config(session)
            .character_dict(dictionary.lines().map(str::to_owned).collect())
            .build(verified_model_bytes(&models, RECOGNIZER)?)?;
        Ok(Self {
            detector,
            orientation,
            recognizer,
            document_orientation: DocumentOrientation::new(models.join(DOCUMENT_ORIENTATION)),
            edge: edge_manifest.map(|manifest| EdgeModel::new(manifest.to_path_buf())),
        })
    }

    pub(super) fn recognize(&mut self, image: RgbImage) -> Result<Recognition, Box<dyn Error>> {
        let (image, mut result) = self.read_page(image, None)?;
        if result.lines.len() > MAX_LINES {
            return Err("OCR reply exceeds the line limit".into());
        }
        if let Some(edge) = &mut self.edge
            && result.lines.len() > 1
        {
            match edge.partition(&image, &result.lines) {
                Ok(labels) => result.edge_labels = labels,
                Err(error) => result.edge_warning = Some(error.to_string()),
            }
        }
        Ok(result)
    }

    fn read_page(
        &mut self,
        image: RgbImage,
        mut document_orientation: Option<Rotation>,
    ) -> Result<(RgbImage, Recognition), Box<dyn Error>> {
        const CROP_BATCH: usize = 32;
        const RECOGNITION_BATCH: usize = 2;
        const FLIP_CONFIDENCE: f32 = 0.8;
        let boxes = self.detector.boxes(&image)?;
        let mut lines = Vec::new();
        let mut checked_document_orientation = false;
        // 长图按组持有裁切像素。几何校正只改变送往识别器的裁片。
        for indices in quad_box_order(&boxes).chunks(CROP_BATCH) {
            let mut valid_indices = Vec::with_capacity(indices.len());
            let mut crops = Vec::with_capacity(indices.len());
            for &index in indices {
                match get_rotate_crop_image(&image, &boxes[index].points) {
                    Ok(crop) => {
                        valid_indices.push(index);
                        crops.push(Arc::new(crop));
                    }
                    Err(OCRError::InvalidInput { .. }) => continue,
                    Err(error) => return Err(error.into()),
                }
            }
            if crops.is_empty() {
                continue;
            }
            let orientations = self
                .orientation
                .execute(ImageTaskInput::from_arc_images(crops.clone()), None)?;
            let mut inverted = 0;
            for (crop, classes) in crops.iter_mut().zip(orientations.classifications) {
                let class = classes.first().expect("行方向模型返回至少一项分类");
                if class.class_id == 1 && class.score >= FLIP_CONFIDENCE {
                    inverted += 1;
                    imageops::rotate180_in_place(
                        Arc::get_mut(crop).expect("方向分类已释放裁片引用"),
                    );
                }
            }
            if !checked_document_orientation && document_orientation.is_none() {
                checked_document_orientation = true;
                if valid_indices.len() >= 2 {
                    let tall = valid_indices
                        .iter()
                        .filter(|&&index| is_tall(&boxes[index]))
                        .count();
                    let quarter_turn = tall * 2 > valid_indices.len();
                    let half_turn = inverted * 2 > valid_indices.len();
                    if quarter_turn || half_turn {
                        let rotation = self.document_orientation.classify(&image, &boxes)?;
                        match rotation {
                            Rotation::Ccw90 if quarter_turn => {
                                drop(crops);
                                let corrected = imageops::rotate270(&image);
                                drop(image);
                                return self.read_page(corrected, Some(rotation));
                            }
                            Rotation::Ccw180 if half_turn => {
                                drop(crops);
                                let mut corrected = image;
                                imageops::rotate180_in_place(&mut corrected);
                                return self.read_page(corrected, Some(rotation));
                            }
                            Rotation::Ccw270 if quarter_turn => {
                                drop(crops);
                                let corrected = imageops::rotate90(&image);
                                drop(image);
                                return self.read_page(corrected, Some(rotation));
                            }
                            _ => {}
                        }
                        document_orientation = Some(Rotation::Upright);
                    }
                }
            }
            let readings = self.recognizer.read_lines(
                &crops,
                RecognitionPreprocessing::Standard,
                CtcDecoding::Standard,
                RECOGNITION_BATCH,
            )?;
            for (&index, reading) in valid_indices.iter().zip(readings) {
                if reading.text.is_empty() {
                    continue;
                }
                let quad: [_; 4] = boxes[index]
                    .points
                    .as_slice()
                    .try_into()
                    .map_err(|_| "OCR region does not have four source points")?;
                lines.push(Line {
                    text: reading.text,
                    confidence: reading.confidence,
                    quad: quad.map(|point| [f64::from(point.x), f64::from(point.y)]),
                });
                if lines.len() > MAX_LINES {
                    return Err("OCR reply exceeds the line limit".into());
                }
            }
        }
        Ok((
            image,
            Recognition {
                lines,
                document_orientation,
                edge_labels: None,
                edge_warning: None,
            },
        ))
    }
}

fn is_tall(bounds: &BoundingBox) -> bool {
    let (mut left, mut top) = (f32::INFINITY, f32::INFINITY);
    let (mut right, mut bottom) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    for point in &bounds.points {
        left = left.min(point.x);
        top = top.min(point.y);
        right = right.max(point.x);
        bottom = bottom.max(point.y);
    }
    bottom - top >= 1.5 * (right - left)
}
