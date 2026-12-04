use serde::{Deserialize, Serialize};

pub mod bundle;

pub const WORKER_NAME: &str = if cfg!(windows) {
    "clippy-ocr-worker.exe"
} else {
    "clippy-ocr-worker"
};
pub const ENGINE_ID: &str = "ppocrv6-small-rust-v3";
pub const EDGE_FEATURE_SCHEMA: &str = "clippy-edge-features-v1";
pub const REQUEST_SIZE: usize = 20;
pub const MAX_REPLY_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_LINES: usize = 512;
pub const MAX_LINE_BYTES: usize = 64 * 1024;
pub const MAX_TEXT_BYTES: usize = 1024 * 1024;
pub const MAX_PIXELS: u64 = 32 * 1024 * 1024;
pub const MAX_IMAGE_EDGE: u32 = 16_384;

pub fn rgba_bytes(width: u32, height: u32) -> Result<usize, &'static str> {
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 || pixels > MAX_PIXELS || width > MAX_IMAGE_EDGE || height > MAX_IMAGE_EDGE {
        return Err("OCR image exceeds the pixel budget");
    }
    Ok(pixels as usize * 4)
}

#[derive(Clone, Copy)]
pub struct Request {
    pub id: u64,
    pub width: u32,
    pub height: u32,
}

impl Request {
    pub fn encode(self) -> [u8; REQUEST_SIZE] {
        let mut bytes = [0; REQUEST_SIZE];
        bytes[..4].copy_from_slice(b"OCR1");
        bytes[4..12].copy_from_slice(&self.id.to_le_bytes());
        bytes[12..16].copy_from_slice(&self.width.to_le_bytes());
        bytes[16..].copy_from_slice(&self.height.to_le_bytes());
        bytes
    }

    pub fn decode(bytes: [u8; REQUEST_SIZE]) -> Result<Self, &'static str> {
        if &bytes[..4] != b"OCR1" {
            return Err("Invalid OCR request header");
        }
        Ok(Self {
            id: u64::from_le_bytes(bytes[4..12].try_into().unwrap()),
            width: u32::from_le_bytes(bytes[12..16].try_into().unwrap()),
            height: u32::from_le_bytes(bytes[16..].try_into().unwrap()),
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub id: u64,
    pub result: Result<Recognition, String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recognition {
    /// 文字框位于整图方向校正后的坐标系。
    pub lines: Vec<Line>,
    /// None 表示没有启动整图分类，Upright 表示分类后保留原方向。
    pub document_orientation: Option<Rotation>,
    pub edge_labels: Option<Vec<usize>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edge_warning: Option<String>,
}

/// 输入图像需要逆时针旋转的角度。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rotation {
    #[serde(rename = "0")]
    Upright,
    #[serde(rename = "90")]
    Ccw90,
    #[serde(rename = "180")]
    Ccw180,
    #[serde(rename = "270")]
    Ccw270,
}

impl Rotation {
    pub fn to_source(self, point: [f64; 2], request: Request) -> [f64; 2] {
        let [x, y] = point;
        let (width, height) = (f64::from(request.width), f64::from(request.height));
        match self {
            Self::Upright => point,
            Self::Ccw90 => [width - y, x],
            Self::Ccw180 => [width - x, height - y],
            Self::Ccw270 => [y, height - x],
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Line {
    pub text: String,
    pub quad: [[f64; 2]; 4],
    pub confidence: f64,
}

pub fn validate_recognition(result: &Recognition, request: Request) -> Result<(), &'static str> {
    let lines = &result.lines;
    let mut text_bytes = 0;
    if lines.len() > MAX_LINES {
        return Err("OCR reply exceeds the line limit");
    }
    if result.edge_labels.as_ref().is_some_and(|labels| {
        lines.len() < 2 || labels.len() != lines.len() || labels.iter().any(|&id| id >= lines.len())
    }) {
        return Err("OCR reply does not contain a valid EdgeGNN partition");
    }
    if result.edge_warning.as_ref().is_some_and(|warning| {
        warning.is_empty() || lines.len() < 2 || result.edge_labels.is_some()
    }) {
        return Err("OCR reply contains an inconsistent EdgeGNN warning");
    }
    let rotation = result.document_orientation.unwrap_or(Rotation::Upright);
    for line in lines {
        text_bytes += line.text.len();
        if line.text.is_empty() || line.text.len() > MAX_LINE_BYTES || text_bytes > MAX_TEXT_BYTES {
            return Err("OCR reply violates the text budget");
        }
        if !(0.0..=1.0).contains(&line.confidence)
            || line.quad.iter().any(|&point| {
                let [x, y] = rotation.to_source(point, request);
                !(0.0..=f64::from(request.width)).contains(&x)
                    || !(0.0..=f64::from(request.height)).contains(&y)
            })
        {
            return Err("OCR reply contains invalid source geometry or confidence");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line_in(quad: [[f64; 2]; 4]) -> Line {
        Line {
            text: "hello".into(),
            quad,
            confidence: 0.95,
        }
    }

    #[test]
    fn request_round_trip_and_rotation_mapping_match_source_coordinates() {
        let request = Request {
            id: 42,
            width: 800,
            height: 600,
        };
        let encoded = request.encode();
        let decoded = Request::decode(encoded).unwrap();
        assert_eq!((decoded.id, decoded.width, decoded.height), (42, 800, 600));
        let mut bad = encoded;
        bad[0] = b'X';
        assert!(Request::decode(bad).is_err());

        assert_eq!(
            Rotation::Upright.to_source([10.0, 20.0], request),
            [10.0, 20.0]
        );
        assert_eq!(
            Rotation::Ccw90.to_source([10.0, 20.0], request),
            [780.0, 10.0]
        );
        assert_eq!(
            Rotation::Ccw180.to_source([10.0, 20.0], request),
            [790.0, 580.0]
        );
        assert_eq!(
            Rotation::Ccw270.to_source([10.0, 20.0], request),
            [20.0, 590.0]
        );
    }

    #[test]
    fn validate_recognition_checks_edges_warnings_and_rotated_bounds() {
        let request = Request {
            id: 1,
            width: 800,
            height: 600,
        };
        // 逆时针旋转 90 度后坐标范围为 600x800，映射回原图应落在 800x600 内。
        let rotated = Recognition {
            lines: vec![
                line_in([[10.0, 10.0], [50.0, 10.0], [50.0, 40.0], [10.0, 40.0]]),
                line_in([[10.0, 750.0], [50.0, 750.0], [50.0, 790.0], [10.0, 790.0]]),
            ],
            document_orientation: Some(Rotation::Ccw90),
            edge_labels: Some(vec![0, 1]),
            edge_warning: None,
        };
        assert!(validate_recognition(&rotated, request).is_ok());

        let out_of_bounds = Recognition {
            lines: vec![line_in([
                [0.0, 801.0],
                [10.0, 801.0],
                [10.0, 800.0],
                [0.0, 800.0],
            ])],
            document_orientation: Some(Rotation::Ccw90),
            edge_labels: None,
            edge_warning: None,
        };
        assert!(validate_recognition(&out_of_bounds, request).is_err());

        let bad_labels = Recognition {
            edge_labels: Some(vec![0, 2]),
            ..rotated
        };
        assert!(validate_recognition(&bad_labels, request).is_err());

        let inconsistent_warning = Recognition {
            lines: vec![
                line_in([[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]),
                line_in([[0.0, 20.0], [10.0, 20.0], [10.0, 30.0], [0.0, 30.0]]),
            ],
            document_orientation: None,
            edge_labels: Some(vec![0, 0]),
            edge_warning: Some("warning".into()),
        };
        assert!(validate_recognition(&inconsistent_warning, request).is_err());
    }
}
