//! 可编辑贴图 renderer v2。
//!
//! 最终 PNG 只依赖 canonical 原图、工程文档、锁定的纯 Rust 光栅器和仓库内字体。
//! WebView Canvas 仍可画交互预览，但不能再决定 Copy/Save 的持久化像素。

use crate::project::{DocumentWatermark, WatermarkMode};
use base64::{engine::general_purpose::STANDARD, Engine};
use image::{GenericImageView, Rgba, RgbaImage};
use resvg::tiny_skia::{ColorU8, IntSize, Pixmap, Transform};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;

pub const RENDERER_VERSION: u32 = 2;

const FONT_FAMILY: &str = "Noto Sans CJK SC";
const FONT_BYTES_BROTLI: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/noto-sans-cjk-sc-medium.br"));
// v2 同时持有 source、效果合成图和 tiny-skia 输出；32 Mi 像素可覆盖
// 4K/5K/6K 显示器和 8K UHD，又不会让 64 Mi 像素的容器上限变成数 GiB 峰值内存。
pub const MAX_RENDERER_PIXELS: u64 = 32 * 1024 * 1024;
pub const MAX_EFFECT_WORK_PIXELS: u64 = 512 * 1024 * 1024;
const MAX_BLUR_CACHE_PIXELS: u64 = 32 * 1024 * 1024;
const HIGHLIGHT_ALPHA: f64 = 0.32;
const MARKER_WIDTH_FACTOR: f64 = 2.6;

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Point {
    x: f64,
    y: f64,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct EffectParameters {
    blur_radius: f64,
    mosaic_cell: f64,
    spotlight_dim: f64,
    magnifier_zoom: f64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Adjustments {
    grayscale: bool,
    brightness: f64,
    contrast: f64,
    saturation: f64,
    corner_radius: f64,
    #[serde(default)]
    watermark: Option<DocumentWatermark>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type")]
enum Annotation {
    #[serde(rename = "pen")]
    Pen {
        id: String,
        color: String,
        size: f64,
        points: Vec<Point>,
    },
    #[serde(rename = "marker")]
    Marker {
        id: String,
        color: String,
        size: f64,
        points: Vec<Point>,
    },
    #[serde(rename = "rect")]
    Rectangle {
        id: String,
        color: String,
        size: f64,
        rect: Rect,
    },
    #[serde(rename = "ellipse")]
    Ellipse {
        id: String,
        color: String,
        size: f64,
        rect: Rect,
    },
    #[serde(rename = "highlight")]
    Highlight {
        id: String,
        color: String,
        #[serde(rename = "size")]
        _size: f64,
        rect: Rect,
    },
    #[serde(rename = "line")]
    Line {
        id: String,
        color: String,
        size: f64,
        from: Point,
        to: Point,
    },
    #[serde(rename = "arrow")]
    Arrow {
        id: String,
        color: String,
        size: f64,
        from: Point,
        to: Point,
    },
    #[serde(rename = "measure")]
    Measure {
        id: String,
        color: String,
        size: f64,
        from: Point,
        to: Point,
    },
    #[serde(rename = "text")]
    Text {
        id: String,
        color: String,
        size: f64,
        at: Point,
        text: String,
        #[serde(rename = "fontFamily")]
        font_family: String,
        #[serde(default)]
        capsule: bool,
    },
    #[serde(rename = "step")]
    Step {
        id: String,
        color: String,
        size: f64,
        step: u32,
        at: Point,
        tail: Option<Point>,
    },
    #[serde(rename = "blur")]
    Blur {
        id: String,
        rect: Rect,
        effect: EffectParameters,
    },
    #[serde(rename = "mosaic")]
    Mosaic {
        id: String,
        rect: Rect,
        effect: EffectParameters,
    },
    #[serde(rename = "spotlight")]
    Spotlight {
        id: String,
        rect: Rect,
        effect: EffectParameters,
    },
    #[serde(rename = "magnifier")]
    Magnifier {
        id: String,
        rect: Rect,
        effect: EffectParameters,
    },
}

impl Annotation {
    fn is_effect(&self) -> bool {
        matches!(
            self,
            Self::Blur { .. }
                | Self::Mosaic { .. }
                | Self::Spotlight { .. }
                | Self::Magnifier { .. }
        )
    }

    fn id(&self) -> &str {
        match self {
            Self::Pen { id, .. }
            | Self::Marker { id, .. }
            | Self::Rectangle { id, .. }
            | Self::Ellipse { id, .. }
            | Self::Highlight { id, .. }
            | Self::Line { id, .. }
            | Self::Arrow { id, .. }
            | Self::Measure { id, .. }
            | Self::Text { id, .. }
            | Self::Step { id, .. }
            | Self::Blur { id, .. }
            | Self::Mosaic { id, .. }
            | Self::Spotlight { id, .. }
            | Self::Magnifier { id, .. } => id,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PixelRect {
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
}

impl PixelRect {
    fn from_rect(rect: Rect, width: u32, height: u32) -> Self {
        let x0 = rect.x.floor().clamp(0.0, f64::from(width)) as u32;
        let y0 = rect.y.floor().clamp(0.0, f64::from(height)) as u32;
        let x1 = (rect.x + rect.width)
            .ceil()
            .clamp(f64::from(x0), f64::from(width)) as u32;
        let y1 = (rect.y + rect.height)
            .ceil()
            .clamp(f64::from(y0), f64::from(height)) as u32;
        Self { x0, y0, x1, y1 }
    }

    fn width(self) -> u32 {
        self.x1.saturating_sub(self.x0)
    }

    fn height(self) -> u32 {
        self.y1.saturating_sub(self.y0)
    }

    fn area(self) -> u64 {
        u64::from(self.width()).saturating_mul(u64::from(self.height()))
    }

    fn intersection(self, other: Self) -> Option<Self> {
        let intersection = Self {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        };
        (intersection.width() > 0 && intersection.height() > 0).then_some(intersection)
    }

    fn union(self, other: Self) -> Self {
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    fn expand(self, radius: u32, width: u32, height: u32) -> Self {
        Self {
            x0: self.x0.saturating_sub(radius),
            y0: self.y0.saturating_sub(radius),
            x1: self.x1.saturating_add(radius).min(width),
            y1: self.y1.saturating_add(radius).min(height),
        }
    }
}

pub const DEFAULT_MOSAIC_CELL: u32 = 12;

pub struct MosaicPreview {
    pub tiles: RgbaImage,
    pub bounds: [u32; 4],
}

/// 每个源像素格只留一个颜色。界面按格宽拉伸并裁掉最右、最下格的余量。
pub fn mosaic_preview(
    source: &impl GenericImageView<Pixel = Rgba<u8>>,
    viewport: [u32; 4],
    from: [f32; 2],
    to: [f32; 2],
) -> MosaicPreview {
    let [left, top, right, bottom] = viewport;
    let (width, height) = (right - left, bottom - top);
    let [x0, y0] = [
        f64::from(from[0]) * f64::from(width),
        f64::from(from[1]) * f64::from(height),
    ];
    let [x1, y1] = [
        f64::from(to[0]) * f64::from(width),
        f64::from(to[1]) * f64::from(height),
    ];
    let rect = PixelRect::from_rect(
        Rect {
            x: x0.min(x1),
            y: y0.min(y1),
            width: (x1 - x0).abs(),
            height: (y1 - y0).abs(),
        },
        width,
        height,
    );
    let cell = DEFAULT_MOSAIC_CELL;
    let tiles = RgbaImage::from_fn(
        rect.width().div_ceil(cell),
        rect.height().div_ceil(cell),
        |column, row| {
            let x = rect.x0 + column * cell;
            let y = rect.y0 + row * cell;
            mosaic_color(
                source,
                [
                    left + x,
                    top + y,
                    left + (x + cell).min(rect.x1),
                    top + (y + cell).min(rect.y1),
                ],
            )
        },
    );
    MosaicPreview {
        tiles,
        bounds: [rect.x0, rect.y0, rect.x1, rect.y1],
    }
}

/// 以 renderer v2 的固定语义合成一张完整 PNG。
pub fn render(
    source_png: &[u8],
    source_width: u32,
    source_height: u32,
    annotations: &Value,
    adjustments: &Value,
) -> Result<Vec<u8>, String> {
    super::project::validate_canvas_document(
        annotations,
        adjustments,
        source_width,
        source_height,
    )?;
    let source =
        super::project::decode_png(source_png, super::project::MAX_SOURCE_PNG_BYTES, "工程原图")?;
    if source.dimensions() != (source_width, source_height) {
        return Err("工程 sourceWidth/sourceHeight 与原图不匹配".to_string());
    }
    render_image(
        &source,
        annotations,
        adjustments,
        PixelRect {
            x0: 0,
            y0: 0,
            x1: source_width,
            y1: source_height,
        },
    )?
    .encode_png()
}

/// 截图覆盖层与 Pin 共用同一 v2 语义，但只输出选区视口。
///
/// 只渲染视口及效果采样所需的依赖工作集，同时保持跨边界路径和模糊邻域语义。
pub fn render_capture(
    source: RgbaImage,
    crop: (u32, u32, u32, u32),
    annotations: &Value,
    adjustments: &Value,
) -> Result<Vec<u8>, String> {
    render_crop(&source, crop, annotations, adjustments)?.encode_png()
}

pub fn render_pixels(
    source: &RgbaImage,
    crop: (u32, u32, u32, u32),
    annotations: &Value,
    adjustments: &Value,
) -> Result<RgbaImage, String> {
    Ok(render_crop(source, crop, annotations, adjustments)?.into_rgba())
}

fn render_crop(
    source: &RgbaImage,
    crop: (u32, u32, u32, u32),
    annotations: &Value,
    adjustments: &Value,
) -> Result<Rendered, String> {
    let (source_width, source_height) = source.dimensions();
    super::project::validate_canvas_document(
        annotations,
        adjustments,
        source_width,
        source_height,
    )?;
    let (x, y, width, height) = crop;
    let x1 = x.checked_add(width).ok_or("截图渲染视口越界")?;
    let y1 = y.checked_add(height).ok_or("截图渲染视口越界")?;
    if width == 0 || height == 0 || x1 > source_width || y1 > source_height {
        return Err("截图渲染视口越界".to_string());
    }
    render_image(
        source,
        annotations,
        adjustments,
        PixelRect {
            x0: x,
            y0: y,
            x1,
            y1,
        },
    )
}

fn render_image(
    source: &RgbaImage,
    annotations: &Value,
    adjustments: &Value,
    output_rect: PixelRect,
) -> Result<Rendered, String> {
    let (source_width, source_height) = source.dimensions();
    let annotations: Vec<Annotation> = serde_json::from_value(annotations.clone())
        .map_err(|error| format!("renderer v2 annotations 解析失败: {error}"))?;
    let adjustments: Adjustments = serde_json::from_value(adjustments.clone())
        .map_err(|error| format!("renderer v2 adjustments 解析失败: {error}"))?;
    validate_renderer_values(&annotations)?;
    validate_effect_budget(&annotations, source_width, source_height)?;

    // 截图通常只取 4K 冻结帧中的一小块。只保留输出视口及效果真正会采样的邻域，
    // 避免为一个几百像素的选区调整、模糊并复制整张 4K。blur 的三遍盒模糊支持半径
    // 是 3r；mosaic 保留与原标注起点对齐的完整 cell；magnifier 保留其采样椭圆。
    let work_rect = effect_work_rect(&annotations, output_rect, source_width, source_height);
    let work_source = image::imageops::crop_imm(
        source,
        work_rect.x0,
        work_rect.y0,
        work_rect.width(),
        work_rect.height(),
    )
    .to_image();
    let adjusted = apply_adjustments(work_source, &adjustments);
    let composited = apply_effects(
        &adjusted,
        work_rect,
        &annotations,
        output_rect,
        source_width,
        source_height,
    )?;
    render_vectors(
        composited,
        &annotations,
        adjustments.corner_radius,
        adjustments.watermark.as_ref(),
        output_rect,
    )
}

fn effect_work_rect(
    annotations: &[Annotation],
    output_rect: PixelRect,
    width: u32,
    height: u32,
) -> PixelRect {
    let mut work = output_rect;
    for annotation in annotations
        .iter()
        .filter(|annotation| annotation.is_effect())
    {
        match annotation {
            Annotation::Blur { rect, effect, .. } => {
                let effect_rect = PixelRect::from_rect(*rect, width, height);
                if let Some(visible) = effect_rect.intersection(output_rect) {
                    let radius = effect.blur_radius.round().clamp(1.0, 100.0) as u32;
                    work = work.union(visible.expand(radius.saturating_mul(3), width, height));
                }
            }
            Annotation::Mosaic { rect, effect, .. } => {
                let effect_rect = PixelRect::from_rect(*rect, width, height);
                if let Some(visible) = effect_rect.intersection(output_rect) {
                    let cell = effect.mosaic_cell.round().clamp(6.0, 256.0) as u32;
                    let x0 = effect_rect.x0 + (visible.x0 - effect_rect.x0) / cell * cell;
                    let y0 = effect_rect.y0 + (visible.y0 - effect_rect.y0) / cell * cell;
                    let x1 = effect_rect
                        .x0
                        .saturating_add(
                            visible
                                .x1
                                .saturating_sub(effect_rect.x0)
                                .div_ceil(cell)
                                .saturating_mul(cell),
                        )
                        .min(effect_rect.x1);
                    let y1 = effect_rect
                        .y0
                        .saturating_add(
                            visible
                                .y1
                                .saturating_sub(effect_rect.y0)
                                .div_ceil(cell)
                                .saturating_mul(cell),
                        )
                        .min(effect_rect.y1);
                    work = work.union(PixelRect { x0, y0, x1, y1 });
                }
            }
            Annotation::Magnifier { rect, .. } => {
                let effect_rect = PixelRect::from_rect(*rect, width, height);
                if effect_rect.intersection(output_rect).is_some() {
                    work = work.union(effect_rect);
                }
            }
            Annotation::Spotlight { .. } => {}
            _ => unreachable!("只遍历效果标注"),
        }
    }
    work
}

fn validate_renderer_values(annotations: &[Annotation]) -> Result<(), String> {
    let mut ids = HashSet::with_capacity(annotations.len());
    for annotation in annotations {
        if !ids.insert(annotation.id()) {
            return Err("renderer v2 annotation id 重复".to_string());
        }
        match annotation {
            Annotation::Pen { color, .. }
            | Annotation::Marker { color, .. }
            | Annotation::Rectangle { color, .. }
            | Annotation::Ellipse { color, .. }
            | Annotation::Highlight { color, .. }
            | Annotation::Line { color, .. }
            | Annotation::Arrow { color, .. }
            | Annotation::Measure { color, .. }
            | Annotation::Text { color, .. }
            | Annotation::Step { color, .. } => validate_hex_color(color)?,
            _ => {}
        }
        if let Annotation::Step { step, .. } = annotation {
            if !(1..=999).contains(step) {
                return Err("renderer v2 step 序号超出 1..=999 范围".to_string());
            }
        }
        if let Annotation::Text { font_family, .. } = annotation {
            if font_family != "system-ui" {
                return Err("renderer v2 fontFamily 不受支持".to_string());
            }
        }
    }
    Ok(())
}

fn validate_hex_color(color: &str) -> Result<(), String> {
    let Some(hex) = color.strip_prefix('#') else {
        return Err("renderer v2 只接受十六进制颜色".to_string());
    };
    if !matches!(hex.len(), 3 | 4 | 6 | 8) || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("renderer v2 十六进制颜色无效".to_string());
    }
    Ok(())
}

fn validate_effect_budget(
    annotations: &[Annotation],
    width: u32,
    height: u32,
) -> Result<(), String> {
    let full_area = u64::from(width).saturating_mul(u64::from(height));
    if full_area > MAX_RENDERER_PIXELS {
        return Err("renderer v2 图像像素超过安全预算".to_string());
    }
    let mut work = 0u64;
    let mut blur_radii = HashSet::new();
    for annotation in annotations {
        match annotation {
            Annotation::Blur { effect, .. } => {
                blur_radii.insert(effect.blur_radius.round().clamp(1.0, 100.0) as u32);
            }
            Annotation::Spotlight { .. } => work = work.saturating_add(full_area),
            Annotation::Mosaic { rect, .. } | Annotation::Magnifier { rect, .. } => {
                work = work.saturating_add(PixelRect::from_rect(*rect, width, height).area());
            }
            _ => {}
        }
    }
    let blur_pixels = full_area.saturating_mul(blur_radii.len() as u64);
    if blur_pixels > MAX_BLUR_CACHE_PIXELS {
        return Err("renderer v2 模糊缓存超过安全预算".to_string());
    }
    work = work.saturating_add(blur_pixels.saturating_mul(6));
    if work > MAX_EFFECT_WORK_PIXELS {
        return Err("renderer v2 效果处理超过安全预算".to_string());
    }
    Ok(())
}

fn apply_adjustments(mut source: RgbaImage, adjustments: &Adjustments) -> RgbaImage {
    let brightness = 100 + normalized_percent(adjustments.brightness);
    let contrast = 100 + normalized_percent(adjustments.contrast);
    let saturation = 100 + normalized_percent(adjustments.saturation);
    for pixel in source.pixels_mut() {
        let mut rgb = [
            i32::from(pixel[0]),
            i32::from(pixel[1]),
            i32::from(pixel[2]),
        ];
        if adjustments.grayscale {
            let gray = div_round(2_126 * rgb[0] + 7_152 * rgb[1] + 722 * rgb[2], 10_000);
            rgb = [gray; 3];
        }
        for channel in &mut rgb {
            *channel = div_round(*channel * brightness, 100);
            // 把中心偏移放进同一次取整，contrast=100 对所有通道恒等。
            *channel = div_round((*channel * 2 - 255) * contrast + 25_500, 200);
        }
        let gray = div_round(2_126 * rgb[0] + 7_152 * rgb[1] + 722 * rgb[2], 10_000);
        for channel in &mut rgb {
            *channel = gray + div_round((*channel - gray) * saturation, 100);
        }
        pixel[0] = clamp_u8(rgb[0]);
        pixel[1] = clamp_u8(rgb[1]);
        pixel[2] = clamp_u8(rgb[2]);
    }
    source
}

fn normalized_percent(value: f64) -> i32 {
    value.round().clamp(-100.0, 100.0) as i32
}

fn div_round(value: i32, divisor: i32) -> i32 {
    if value >= 0 {
        (value + divisor / 2) / divisor
    } else {
        (value - divisor / 2) / divisor
    }
}

fn clamp_u8(value: i32) -> u8 {
    value.clamp(0, 255) as u8
}

fn apply_effects(
    source: &RgbaImage,
    source_rect: PixelRect,
    annotations: &[Annotation],
    output_rect: PixelRect,
    full_width: u32,
    full_height: u32,
) -> Result<RgbaImage, String> {
    let mut output = image::imageops::crop_imm(
        source,
        output_rect.x0 - source_rect.x0,
        output_rect.y0 - source_rect.y0,
        output_rect.width(),
        output_rect.height(),
    )
    .to_image();
    let mut blurred = HashMap::<u32, RgbaImage>::new();
    for annotation in annotations
        .iter()
        .filter(|annotation| annotation.is_effect())
    {
        match annotation {
            Annotation::Blur { rect, effect, .. } => {
                let radius = effect.blur_radius.round().clamp(1.0, 100.0) as u32;
                let pixels = blurred
                    .entry(radius)
                    .or_insert_with(|| three_pass_box_blur(source, radius));
                copy_region_rect(
                    pixels,
                    source_rect,
                    &mut output,
                    output_rect,
                    PixelRect::from_rect(*rect, full_width, full_height),
                );
            }
            Annotation::Mosaic { rect, effect, .. } => {
                apply_mosaic_region(
                    source,
                    source_rect,
                    &mut output,
                    output_rect,
                    PixelRect::from_rect(*rect, full_width, full_height),
                    effect.mosaic_cell.round().clamp(6.0, 256.0) as u32,
                );
            }
            Annotation::Spotlight { rect, effect, .. } => apply_spotlight_region(
                &mut output,
                output_rect,
                PixelRect::from_rect(*rect, full_width, full_height),
                (effect.spotlight_dim.clamp(0.0, 1.0) * 255.0).round() as u8,
            ),
            Annotation::Magnifier { rect, effect, .. } => apply_magnifier_region(
                source,
                source_rect,
                &mut output,
                output_rect,
                PixelRect::from_rect(*rect, full_width, full_height),
                effect.magnifier_zoom,
            ),
            _ => unreachable!("只遍历效果标注"),
        }
    }
    Ok(output)
}

fn copy_region_rect(
    source: &RgbaImage,
    source_rect: PixelRect,
    target: &mut RgbaImage,
    target_rect: PixelRect,
    rect: PixelRect,
) {
    let Some(visible) = rect.intersection(target_rect) else {
        return;
    };
    for y in visible.y0..visible.y1 {
        for x in visible.x0..visible.x1 {
            target.put_pixel(
                x - target_rect.x0,
                y - target_rect.y0,
                *source.get_pixel(x - source_rect.x0, y - source_rect.y0),
            );
        }
    }
}

fn apply_spotlight_region(
    target: &mut RgbaImage,
    target_rect: PixelRect,
    rect: PixelRect,
    alpha: u8,
) {
    for (x, y, pixel) in target.enumerate_pixels_mut() {
        let x = x + target_rect.x0;
        let y = y + target_rect.y0;
        if x < rect.x0 || x >= rect.x1 || y < rect.y0 || y >= rect.y1 {
            *pixel = blend_over(*pixel, Rgba([0, 0, 0, alpha]));
        }
    }
}

fn apply_mosaic_region(
    source: &RgbaImage,
    source_rect: PixelRect,
    target: &mut RgbaImage,
    target_rect: PixelRect,
    rect: PixelRect,
    cell: u32,
) {
    if rect.width() == 0 || rect.height() == 0 {
        return;
    }
    let Some(visible_effect) = rect.intersection(target_rect) else {
        return;
    };
    let first_x = rect.x0 + (visible_effect.x0 - rect.x0) / cell * cell;
    let first_y = rect.y0 + (visible_effect.y0 - rect.y0) / cell * cell;
    let last_x = rect
        .x0
        .saturating_add(
            visible_effect
                .x1
                .saturating_sub(rect.x0)
                .div_ceil(cell)
                .saturating_mul(cell),
        )
        .min(rect.x1);
    let last_y = rect
        .y0
        .saturating_add(
            visible_effect
                .y1
                .saturating_sub(rect.y0)
                .div_ceil(cell)
                .saturating_mul(cell),
        )
        .min(rect.y1);
    let mut y = first_y;
    while y < last_y {
        let end_y = y.saturating_add(cell).min(rect.y1);
        let mut x = first_x;
        while x < last_x {
            let end_x = x.saturating_add(cell).min(rect.x1);
            let average = mosaic_color(
                source,
                [
                    x - source_rect.x0,
                    y - source_rect.y0,
                    end_x - source_rect.x0,
                    end_y - source_rect.y0,
                ],
            );
            if let Some(visible) = (PixelRect {
                x0: x,
                y0: y,
                x1: end_x,
                y1: end_y,
            })
            .intersection(target_rect)
            {
                for fill_y in visible.y0..visible.y1 {
                    for fill_x in visible.x0..visible.x1 {
                        target.put_pixel(fill_x - target_rect.x0, fill_y - target_rect.y0, average);
                    }
                }
            }
            x = end_x;
        }
        y = end_y;
    }
}

fn mosaic_color(
    source: &impl GenericImageView<Pixel = Rgba<u8>>,
    [left, top, right, bottom]: [u32; 4],
) -> Rgba<u8> {
    // 预乘平均避免让透明像素中不可见的 RGB 改变格子颜色。
    let mut sums = [0u64; 4];
    for y in top..bottom {
        for x in left..right {
            let pixel = source.get_pixel(x, y);
            let alpha = u64::from(pixel[3]);
            for channel in 0..3 {
                sums[channel] += u64::from(pixel[channel]) * alpha;
            }
            sums[3] += alpha;
        }
    }
    let count = u64::from(right - left) * u64::from(bottom - top);
    average_premultiplied(sums, count)
}

fn apply_magnifier_region(
    source: &RgbaImage,
    source_rect: PixelRect,
    target: &mut RgbaImage,
    target_rect: PixelRect,
    rect: PixelRect,
    zoom: f64,
) {
    let width = rect.width();
    let height = rect.height();
    if width == 0 || height == 0 {
        return;
    }
    let zoom_q16 = (zoom.clamp(1.0, 16.0) * 65_536.0).round() as i64;
    let center_x_q16 = i64::from(rect.x0 + rect.x1) * 32_768;
    let center_y_q16 = i64::from(rect.y0 + rect.y1) * 32_768;
    let width_i = i64::from(width);
    let height_i = i64::from(height);
    let ellipse_limit = width_i * width_i * height_i * height_i;
    let Some(visible) = rect.intersection(target_rect) else {
        return;
    };
    for y in visible.y0..visible.y1 {
        let dy = i64::from(2 * (y - rect.y0) + 1) - height_i;
        for x in visible.x0..visible.x1 {
            let dx = i64::from(2 * (x - rect.x0) + 1) - width_i;
            if dx * dx * height_i * height_i + dy * dy * width_i * width_i > ellipse_limit {
                continue;
            }
            let pixel_x_q16 = i64::from(x) * 65_536 + 32_768;
            let pixel_y_q16 = i64::from(y) * 65_536 + 32_768;
            let source_x_q16 = center_x_q16 + (pixel_x_q16 - center_x_q16) * 65_536 / zoom_q16;
            let source_y_q16 = center_y_q16 + (pixel_y_q16 - center_y_q16) * 65_536 / zoom_q16;
            let sampled = bilinear_sample(
                source,
                source_x_q16 - i64::from(source_rect.x0) * 65_536,
                source_y_q16 - i64::from(source_rect.y0) * 65_536,
            );
            let target_x = x - target_rect.x0;
            let target_y = y - target_rect.y0;
            let existing = *target.get_pixel(target_x, target_y);
            target.put_pixel(target_x, target_y, blend_over(existing, sampled));
        }
    }
}

/// 坐标使用像素边界空间的 Q16；采样前减半像素得到像素中心网格。
fn bilinear_sample(image: &RgbaImage, edge_x_q16: i64, edge_y_q16: i64) -> Rgba<u8> {
    let max_x_q16 = i64::from(image.width().saturating_sub(1)) * 65_536;
    let max_y_q16 = i64::from(image.height().saturating_sub(1)) * 65_536;
    let grid_x = (edge_x_q16 - 32_768).clamp(0, max_x_q16);
    let grid_y = (edge_y_q16 - 32_768).clamp(0, max_y_q16);
    let x0 = (grid_x >> 16) as u32;
    let y0 = (grid_y >> 16) as u32;
    let x1 = x0.saturating_add(1).min(image.width() - 1);
    let y1 = y0.saturating_add(1).min(image.height() - 1);
    let fx = (grid_x & 0xffff) as u64;
    let fy = (grid_y & 0xffff) as u64;
    let inv_x = 65_536 - fx;
    let inv_y = 65_536 - fy;
    let weights = [inv_x * inv_y, fx * inv_y, inv_x * fy, fx * fy];
    let pixels = [
        image.get_pixel(x0, y0),
        image.get_pixel(x1, y0),
        image.get_pixel(x0, y1),
        image.get_pixel(x1, y1),
    ];
    let mut sums = [0u64; 4];
    for (pixel, weight) in pixels.iter().zip(weights) {
        let alpha = u64::from(pixel[3]);
        for channel in 0..3 {
            sums[channel] += u64::from(pixel[channel]) * alpha * weight;
        }
        sums[3] += alpha * weight;
    }
    average_premultiplied(sums, 1u64 << 32)
}

/// `sums[0..3]` 是 color * alpha 的总和，`sums[3]` 是 alpha 总和。
/// `sample_weight` 是权重总和（普通方块平均为像素数，双线性采样为 2^32）。
fn average_premultiplied(sums: [u64; 4], sample_weight: u64) -> Rgba<u8> {
    if sample_weight == 0 || sums[3] == 0 {
        return Rgba([0, 0, 0, 0]);
    }
    let mut output = [0u8; 4];
    for channel in 0..3 {
        output[channel] = ((sums[channel] + sums[3] / 2) / sums[3]).min(255) as u8;
    }
    output[3] = ((sums[3] + sample_weight / 2) / sample_weight).min(255) as u8;
    Rgba(output)
}

fn blend_over(destination: Rgba<u8>, source: Rgba<u8>) -> Rgba<u8> {
    let source_alpha = u32::from(source[3]);
    let destination_alpha = u32::from(destination[3]);
    let inverse = 255 - source_alpha;
    let output_alpha = source_alpha + div_round_u32(destination_alpha * inverse, 255);
    if output_alpha == 0 {
        return Rgba([0, 0, 0, 0]);
    }
    let mut output = [0u8; 4];
    for channel in 0..3 {
        let premultiplied = u32::from(source[channel]) * source_alpha
            + div_round_u32(
                u32::from(destination[channel]) * destination_alpha * inverse,
                255,
            );
        output[channel] = div_round_u32(premultiplied, output_alpha).min(255) as u8;
    }
    output[3] = output_alpha.min(255) as u8;
    Rgba(output)
}

fn div_round_u32(value: u32, divisor: u32) -> u32 {
    (value + divisor / 2) / divisor
}

fn three_pass_box_blur(source: &RgbaImage, radius: u32) -> RgbaImage {
    let mut current = source.clone();
    for _ in 0..3 {
        current = box_blur_horizontal(&current, radius);
        current = box_blur_vertical(&current, radius);
    }
    current
}

fn box_blur_horizontal(source: &RgbaImage, radius: u32) -> RgbaImage {
    let (width, height) = source.dimensions();
    let mut output = RgbaImage::new(width, height);
    let radius = radius.min(width.saturating_sub(1));
    let window = u64::from(radius) * 2 + 1;
    for y in 0..height {
        let mut sums = [0u64; 4];
        for offset in -(i64::from(radius))..=i64::from(radius) {
            let x = offset.clamp(0, i64::from(width - 1)) as u32;
            let pixel = source.get_pixel(x, y);
            let alpha = u64::from(pixel[3]);
            for channel in 0..3 {
                sums[channel] += u64::from(pixel[channel]) * alpha;
            }
            sums[3] += alpha;
        }
        for x in 0..width {
            output.put_pixel(x, y, average_premultiplied(sums, window));
            let remove = i64::from(x) - i64::from(radius);
            let add = i64::from(x) + i64::from(radius) + 1;
            let remove_x = remove.clamp(0, i64::from(width - 1)) as u32;
            let add_x = add.clamp(0, i64::from(width - 1)) as u32;
            let old = source.get_pixel(remove_x, y);
            let new = source.get_pixel(add_x, y);
            let old_alpha = u64::from(old[3]);
            let new_alpha = u64::from(new[3]);
            for channel in 0..3 {
                sums[channel] = sums[channel] + u64::from(new[channel]) * new_alpha
                    - u64::from(old[channel]) * old_alpha;
            }
            sums[3] = sums[3] + new_alpha - old_alpha;
        }
    }
    output
}

fn box_blur_vertical(source: &RgbaImage, radius: u32) -> RgbaImage {
    let (width, height) = source.dimensions();
    let mut output = RgbaImage::new(width, height);
    let radius = radius.min(height.saturating_sub(1));
    let window = u64::from(radius) * 2 + 1;
    for x in 0..width {
        let mut sums = [0u64; 4];
        for offset in -(i64::from(radius))..=i64::from(radius) {
            let y = offset.clamp(0, i64::from(height - 1)) as u32;
            let pixel = source.get_pixel(x, y);
            let alpha = u64::from(pixel[3]);
            for channel in 0..3 {
                sums[channel] += u64::from(pixel[channel]) * alpha;
            }
            sums[3] += alpha;
        }
        for y in 0..height {
            output.put_pixel(x, y, average_premultiplied(sums, window));
            let remove = i64::from(y) - i64::from(radius);
            let add = i64::from(y) + i64::from(radius) + 1;
            let remove_y = remove.clamp(0, i64::from(height - 1)) as u32;
            let add_y = add.clamp(0, i64::from(height - 1)) as u32;
            let old = source.get_pixel(x, remove_y);
            let new = source.get_pixel(x, add_y);
            let old_alpha = u64::from(old[3]);
            let new_alpha = u64::from(new[3]);
            for channel in 0..3 {
                sums[channel] = sums[channel] + u64::from(new[channel]) * new_alpha
                    - u64::from(old[channel]) * old_alpha;
            }
            sums[3] = sums[3] + new_alpha - old_alpha;
        }
    }
    output
}

enum Rendered {
    Rgba(RgbaImage),
    Pixmap(Pixmap),
}

impl Rendered {
    fn encode_png(self) -> Result<Vec<u8>, String> {
        match self {
            Self::Rgba(image) => {
                crate::png_io::encode_png(image.as_raw(), image.width(), image.height())
                    .map_err(|error| error.to_string())
            }
            Self::Pixmap(pixmap) => pixmap.encode_png().map_err(|error| error.to_string()),
        }
    }

    fn into_rgba(self) -> RgbaImage {
        let Self::Pixmap(mut pixmap) = self else {
            let Self::Rgba(image) = self else {
                unreachable!()
            };
            return image;
        };
        let (width, height) = (pixmap.width(), pixmap.height());
        for pixel in pixmap.data_mut().as_chunks_mut::<4>().0 {
            let premultiplied = resvg::tiny_skia::PremultipliedColorU8::from_rgba(
                pixel[0], pixel[1], pixel[2], pixel[3],
            )
            .expect("tiny-skia 的像素分量不超过 alpha");
            let color = premultiplied.demultiply();
            pixel.copy_from_slice(&[color.red(), color.green(), color.blue(), color.alpha()]);
        }
        RgbaImage::from_raw(width, height, pixmap.take()).expect("输出缓冲尺寸来自 Pixmap")
    }
}

fn render_vectors(
    composited: RgbaImage,
    annotations: &[Annotation],
    corner_radius: f64,
    watermark: Option<&DocumentWatermark>,
    output_rect: PixelRect,
) -> Result<Rendered, String> {
    let output_width = output_rect.width();
    let output_height = output_rect.height();
    let active_watermark = watermark.filter(|wm| {
        wm.mode != WatermarkMode::Off && !watermark_label(&wm.normalized()).is_empty()
    });
    let needs_vector_pass = corner_radius.round() > 0.0
        || active_watermark.is_some()
        || annotations.iter().any(|annotation| {
            !annotation.is_effect() || matches!(annotation, Annotation::Magnifier { .. })
        });
    if !needs_vector_pass {
        return Ok(Rendered::Rgba(composited));
    }

    let radius = corner_radius
        .round()
        .clamp(0.0, f64::from(output_width.min(output_height)) / 2.0);
    if radius > 0.0 {
        return render_rounded_pixels(
            &composited,
            annotations,
            radius,
            active_watermark,
            output_rect,
        );
    }

    let mut svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{output_width}" height="{output_height}" viewBox="{} {} {output_width} {output_height}" shape-rendering="geometricPrecision" text-rendering="geometricPrecision">"#,
        output_rect.x0, output_rect.y0
    );
    append_vectors(&mut svg, annotations)?;
    if let Some(wm) = active_watermark {
        append_watermark(&mut svg, wm, output_rect);
    }
    svg.push_str("</svg>");

    let tree = parse_svg_tree(svg.as_bytes(), annotations, active_watermark.is_some())?;
    let mut bytes = composited.into_raw();
    for pixel in bytes.as_chunks_mut::<4>().0 {
        let color = ColorU8::from_rgba(pixel[0], pixel[1], pixel[2], pixel[3]).premultiply();
        pixel.copy_from_slice(&[color.red(), color.green(), color.blue(), color.alpha()]);
    }
    let size = IntSize::from_wh(output_width, output_height).expect("输出视口已验证");
    let mut pixmap = Pixmap::from_vec(bytes, size).expect("效果层返回相同视口尺寸");
    resvg::render(&tree, Transform::identity(), &mut pixmap.as_mut());
    Ok(Rendered::Pixmap(pixmap))
}

// v2 圆角组的旧裁切抗锯齿仍参与工程像素校验，保留原光栅路径。
fn render_rounded_pixels(
    composited: &RgbaImage,
    annotations: &[Annotation],
    radius: f64,
    watermark: Option<&DocumentWatermark>,
    output_rect: PixelRect,
) -> Result<Rendered, String> {
    let output_width = output_rect.width();
    let output_height = output_rect.height();
    // composited 已经是输出视口；这里只把这块小图嵌入 SVG。旧实现会先把整张 4K
    // 中间图编码成 PNG、base64，再让 resvg 为几百像素的选区重新解码整图。
    let base_png = crate::png_io::encode_png(composited.as_raw(), output_width, output_height)
        .map_err(|error| format!("renderer v2 中间 PNG 编码失败: {error}"))?;
    let mut svg = String::with_capacity(base_png.len().saturating_mul(4) / 3 + 8_192);
    write!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{output_width}" height="{output_height}" viewBox="{} {} {output_width} {output_height}" shape-rendering="geometricPrecision" text-rendering="geometricPrecision"><defs>"#,
        output_rect.x0,
        output_rect.y0
    )
    .expect("写 String 不会失败");
    write!(
        svg,
        r#"<clipPath id="rounded"><rect x="{}" y="{}" width="{output_width}" height="{output_height}" rx="{}" ry="{}"/></clipPath></defs><g clip-path="url(#rounded)">"#,
        output_rect.x0,
        output_rect.y0,
        number(radius),
        number(radius),
    ).expect("写 String 不会失败");
    write!(
        svg,
        r#"<image x="{}" y="{}" width="{output_width}" height="{output_height}" preserveAspectRatio="none" image-rendering="optimizeSpeed" href="data:image/png;base64,{}"/>"#,
        output_rect.x0,
        output_rect.y0,
        STANDARD.encode(base_png)
    )
    .expect("写 String 不会失败");

    append_vectors(&mut svg, annotations)?;
    if let Some(wm) = watermark {
        append_watermark(&mut svg, wm, output_rect);
    }
    svg.push_str("</g></svg>");

    let tree = parse_svg_tree(svg.as_bytes(), annotations, watermark.is_some())?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(output_width, output_height)
        .ok_or_else(|| "renderer v2 无法分配输出像素".to_string())?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    Ok(Rendered::Pixmap(pixmap))
}

fn append_vectors(svg: &mut String, annotations: &[Annotation]) -> Result<(), String> {
    // 放大镜白边属于效果层，必须在所有用户矢量标注之前绘制。
    for annotation in annotations {
        if let Annotation::Magnifier { rect, .. } = annotation {
            let cx = rect.x + rect.width / 2.0;
            let cy = rect.y + rect.height / 2.0;
            write!(
                svg,
                r##"<ellipse cx="{}" cy="{}" rx="{}" ry="{}" fill="none" stroke="#ffffff" stroke-opacity="0.92" stroke-width="2"/>"##,
                number(cx),
                number(cy),
                number(rect.width / 2.0),
                number(rect.height / 2.0)
            )
            .expect("写 String 不会失败");
        }
    }
    for annotation in annotations
        .iter()
        .filter(|annotation| !annotation.is_effect())
    {
        append_vector(svg, annotation)?;
    }
    Ok(())
}

fn parse_svg_tree(
    svg: &[u8],
    annotations: &[Annotation],
    has_watermark: bool,
) -> Result<resvg::usvg::Tree, String> {
    let needs_font = has_watermark
        || annotations.iter().any(|annotation| {
            matches!(
                annotation,
                Annotation::Text { .. } | Annotation::Measure { .. } | Annotation::Step { .. }
            )
        });
    let options = vector_options(needs_font);
    resvg::usvg::Tree::from_data(svg, &options)
        .map_err(|error| format!("renderer v2 SVG 解析失败: {error}"))
}

fn vector_options(needs_font: bool) -> resvg::usvg::Options<'static> {
    let mut options = resvg::usvg::Options {
        font_family: FONT_FAMILY.to_string(),
        ..resvg::usvg::Options::default()
    };
    if needs_font {
        options.fontdb = renderer_font_database();
    }
    options
}

pub(crate) fn decompress_font_bytes() -> Vec<u8> {
    let (len_bytes, compressed) = FONT_BYTES_BROTLI.split_at(4);
    let raw_len = u32::from_le_bytes(len_bytes.try_into().expect("字库长度头为 4 字节")) as usize;
    // 多预留 64 字节余量，避免 `read_to_end` 在 EOF 探测时触发 16 -> 33 MiB 二次扩容拷贝。
    let mut font = Vec::with_capacity(raw_len + 64);
    let mut reader = brotli_decompressor::Decompressor::new(compressed, 65_536);
    std::io::Read::read_to_end(&mut reader, &mut font).expect("内嵌字体 Brotli 解压失败");
    debug_assert_eq!(font.len(), raw_len);
    #[cfg(target_os = "linux")]
    release_embedded_font_pages();
    font
}

pub(crate) fn renderer_font_database() -> Arc<resvg::usvg::fontdb::Database> {
    // 不常驻 16 MiB 字库副本：按需解压到独立堆块并在解析完成后由 `Tree` 释放，同时回收压缩段只读页。
    let mut database = resvg::usvg::fontdb::Database::new();
    database.load_font_source(resvg::usvg::fontdb::Source::Binary(Arc::new(
        decompress_font_bytes(),
    )));
    Arc::new(database)
}

#[cfg(target_os = "linux")]
fn release_embedded_font_pages() {
    // SAFETY: 仅对完全落入只读静态切片 `FONT_BYTES_BROTLI` 内部的页对齐区间调用 MADV_DONTNEED，
    // 内核可回收其只读页表缓存，下次读取会从可执行文件只读段透明重加载。
    unsafe {
        let page_size = libc::sysconf(libc::_SC_PAGESIZE);
        if page_size <= 0 {
            return;
        }
        let page = page_size as usize;
        let start = FONT_BYTES_BROTLI.as_ptr() as usize;
        let end = start + FONT_BYTES_BROTLI.len();
        let aligned_start = (start + page - 1) & !(page - 1);
        let aligned_end = end & !(page - 1);
        if aligned_end > aligned_start {
            libc::madvise(
                aligned_start as *mut libc::c_void,
                aligned_end - aligned_start,
                libc::MADV_DONTNEED,
            );
        }
    }
}

fn append_vector(svg: &mut String, annotation: &Annotation) -> Result<(), String> {
    match annotation {
        Annotation::Pen {
            color,
            size,
            points,
            ..
        } => append_polyline(svg, color, *size, points, 1.0, "round"),
        Annotation::Marker {
            color,
            size,
            points,
            ..
        } => append_polyline(
            svg,
            color,
            (*size * MARKER_WIDTH_FACTOR).max(2.0),
            points,
            HIGHLIGHT_ALPHA,
            "butt",
        ),
        Annotation::Rectangle {
            color, size, rect, ..
        } => {
            write!(
                svg,
                r#"<rect x="{}" y="{}" width="{}" height="{}" fill="none" stroke="{}" stroke-width="{}"/>"#,
                number(rect.x),
                number(rect.y),
                number(rect.width),
                number(rect.height),
                color,
                number(size.max(1.0))
            )
            .expect("写 String 不会失败");
        }
        Annotation::Ellipse {
            color, size, rect, ..
        } => {
            write!(
                svg,
                r#"<ellipse cx="{}" cy="{}" rx="{}" ry="{}" fill="none" stroke="{}" stroke-width="{}"/>"#,
                number(rect.x + rect.width / 2.0),
                number(rect.y + rect.height / 2.0),
                number(rect.width / 2.0),
                number(rect.height / 2.0),
                color,
                number(size.max(1.0))
            )
            .expect("写 String 不会失败");
        }
        Annotation::Highlight { color, rect, .. } => {
            write!(
                svg,
                r#"<rect x="{}" y="{}" width="{}" height="{}" fill="{}" fill-opacity="{}"/>"#,
                number(rect.x),
                number(rect.y),
                number(rect.width),
                number(rect.height),
                color,
                number(HIGHLIGHT_ALPHA)
            )
            .expect("写 String 不会失败");
        }
        Annotation::Line {
            color,
            size,
            from,
            to,
            ..
        } => append_segment(svg, color, *size, *from, *to),
        Annotation::Arrow {
            color,
            size,
            from,
            to,
            ..
        } => {
            append_segment(svg, color, *size, *from, *to);
            let wings = crate::annotation::arrow_wings([from.x, from.y], [to.x, to.y], *size);
            for [x, y] in wings {
                append_segment(svg, color, *size, *to, Point { x, y });
            }
        }
        Annotation::Measure {
            color,
            size,
            from,
            to,
            ..
        } => append_measure(svg, color, *size, *from, *to),
        Annotation::Text {
            color,
            size,
            at,
            text,
            capsule,
            ..
        } => append_text_with_style(svg, color, *size, *at, text, "start", *capsule),
        Annotation::Step {
            color,
            size,
            step,
            at,
            tail,
            ..
        } => append_step(svg, color, *size, *step, *at, *tail),
        _ => unreachable!("效果标注不会进入矢量分支"),
    }
    Ok(())
}

fn append_polyline(
    svg: &mut String,
    color: &str,
    width: f64,
    points: &[Point],
    opacity: f64,
    line_cap: &str,
) {
    if points.len() < 2 {
        return;
    }
    let mut path = String::new();
    for (index, point) in points.iter().enumerate() {
        write!(
            path,
            "{}{} {}",
            if index == 0 { "M" } else { " L" },
            number(point.x),
            number(point.y)
        )
        .expect("写 String 不会失败");
    }
    write!(
        svg,
        r#"<path d="{path}" fill="none" stroke="{color}" stroke-width="{}" stroke-opacity="{}" stroke-linecap="{line_cap}" stroke-linejoin="round"/>"#,
        number(width.max(1.0)),
        number(opacity)
    )
    .expect("写 String 不会失败");
}

fn append_segment(svg: &mut String, color: &str, width: f64, from: Point, to: Point) {
    write!(
        svg,
        r#"<path d="M{} {} L{} {}" fill="none" stroke="{}" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round"/>"#,
        number(from.x),
        number(from.y),
        number(to.x),
        number(to.y),
        color,
        number(width.max(1.0))
    )
    .expect("写 String 不会失败");
}

fn append_measure(svg: &mut String, color: &str, size: f64, from: Point, to: Point) {
    append_segment(svg, color, size, from, to);
    let angle = (to.y - from.y).atan2(to.x - from.x);
    let tick = (size * 2.5).max(6.0);
    let normal = Point {
        x: -angle.sin() * tick,
        y: angle.cos() * tick,
    };
    for end in [from, to] {
        append_segment(
            svg,
            color,
            size,
            Point {
                x: end.x - normal.x,
                y: end.y - normal.y,
            },
            Point {
                x: end.x + normal.x,
                y: end.y + normal.y,
            },
        );
    }
    let pixels = ((to.x - from.x).hypot(to.y - from.y)).round() as i64;
    let at = Point {
        x: (from.x + to.x) / 2.0,
        y: (from.y + to.y) / 2.0 - tick,
    };
    append_text(
        svg,
        color,
        size * 0.8,
        at,
        &format!("{pixels} px"),
        "middle",
    );
}

fn append_text(svg: &mut String, color: &str, size: f64, at: Point, text: &str, anchor: &str) {
    append_text_with_style(svg, color, size, at, text, anchor, false);
}

fn append_text_with_style(
    svg: &mut String,
    color: &str,
    size: f64,
    at: Point,
    text: &str,
    anchor: &str,
    capsule: bool,
) {
    let font_size = (size * 4.0).max(14.0);
    let stroke_width = size.max(3.0);
    // v2 明确定义为单行：控制字符不会交给 XML parser 改变布局。
    let normalized = text
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect::<String>();
    if capsule {
        let pad_x = (font_size * 0.52).max(8.0);
        let pad_y = (font_size * 0.24).max(4.0);
        let text_w = estimate_text_width(&normalized, font_size);
        let box_w = text_w + pad_x * 2.0;
        let box_h = font_size * 1.24 + pad_y * 2.0;
        let box_x = match anchor {
            "middle" => at.x - box_w * 0.5,
            "end" => at.x - box_w,
            _ => at.x,
        };
        let box_y = at.y;
        let radius = (box_h * 0.36).clamp(6.0, 18.0);
        let text_x = box_x + pad_x;
        let text_y = box_y + pad_y + font_size * 0.08;
        let ink = contrast_ink_for_hex(color);
        write!(
            svg,
            r##"<rect x="{}" y="{}" width="{}" height="{}" rx="{}" ry="{}" fill="{}" fill-opacity="0.92"/><text x="{}" y="{}" font-family="{}" font-size="{}" font-weight="600" text-anchor="start" dominant-baseline="text-before-edge" fill="{}">{}</text>"##,
            number(box_x),
            number(box_y),
            number(box_w),
            number(box_h),
            number(radius),
            number(radius),
            color,
            number(text_x),
            number(text_y),
            FONT_FAMILY,
            number(font_size),
            ink,
            escape_xml(&normalized)
        )
        .expect("写 String 不会失败");
        return;
    }
    write!(
        svg,
        r##"<text x="{}" y="{}" font-family="{}" font-size="{}" font-weight="500" text-anchor="{}" dominant-baseline="text-before-edge" fill="{}" stroke="#000000" stroke-opacity="0.55" stroke-width="{}" stroke-linejoin="round" paint-order="stroke fill">{}</text>"##,
        number(at.x),
        number(at.y),
        FONT_FAMILY,
        number(font_size),
        anchor,
        color,
        number(stroke_width),
        escape_xml(&normalized)
    )
    .expect("写 String 不会失败");
}

fn append_step(
    svg: &mut String,
    color: &str,
    size: f64,
    step: u32,
    at: Point,
    tail: Option<Point>,
) {
    let radius = (11.0 + size * 2.2).clamp(12.0, 42.0);
    if let Some(tip) = tail {
        let dx = tip.x - at.x;
        let dy = tip.y - at.y;
        let dist = dx.hypot(dy);
        if dist > radius + 2.0 {
            let ux = dx / dist;
            let uy = dy / dist;
            let px = -uy * radius * 0.46;
            let py = ux * radius * 0.46;
            write!(
                svg,
                r##"<path d="M{} {} L{} {} L{} {} Z" fill="{}" stroke="#ffffff" stroke-opacity="0.88" stroke-width="1.4" stroke-linejoin="round"/>"##,
                number(at.x + px),
                number(at.y + py),
                number(at.x - px),
                number(at.y - py),
                number(tip.x),
                number(tip.y),
                color,
            )
            .expect("写 String 不会失败");
        }
    }
    let label = step.to_string();
    let font_size = if label.len() >= 3 {
        radius * 0.92
    } else if label.len() == 2 {
        radius * 1.06
    } else {
        radius * 1.18
    };
    let ink = contrast_ink_for_hex(color);
    let baseline_y = at.y + font_size * 0.36;
    write!(
        svg,
        r##"<circle cx="{}" cy="{}" r="{}" fill="{}" stroke="#ffffff" stroke-opacity="0.92" stroke-width="1.8"/><text x="{}" y="{}" font-family="{}" font-size="{}" font-weight="700" text-anchor="middle" fill="{}">{}</text>"##,
        number(at.x),
        number(at.y),
        number(radius),
        color,
        number(at.x),
        number(baseline_y),
        FONT_FAMILY,
        number(font_size),
        ink,
        label
    )
    .expect("写 String 不会失败");
}

fn append_watermark(svg: &mut String, watermark: &DocumentWatermark, output_rect: PixelRect) {
    let wm = watermark.normalized();
    if wm.mode == WatermarkMode::Off {
        return;
    }
    let label = watermark_label(&wm);
    if label.is_empty() {
        return;
    }
    let escaped = escape_xml(&label);
    let w = f64::from(output_rect.width());
    let h = f64::from(output_rect.height());
    let x0 = f64::from(output_rect.x0);
    let y0 = f64::from(output_rect.y0);
    let op = f64::from(wm.opacity).clamp(0.05, 0.85);
    let stroke_op = (op * 0.55).clamp(0.04, 0.55);

    match wm.mode {
        WatermarkMode::Off => {}
        WatermarkMode::Corner => {
            let font_size = (w.min(h) * 0.030).clamp(11.0, 20.0);
            let pad = (w.min(h) * 0.025).clamp(10.0, 24.0);
            let tx = x0 + w - pad;
            let ty = y0 + h - pad;
            write!(
                svg,
                r##"<text x="{}" y="{}" font-family="{}" font-size="{}" font-weight="600" text-anchor="end" fill="#ffffff" fill-opacity="{}" stroke="#0f172a" stroke-opacity="{}" stroke-width="1.4" stroke-linejoin="round" paint-order="stroke fill">{}</text>"##,
                number(tx),
                number(ty),
                FONT_FAMILY,
                number(font_size),
                number(op),
                number(stroke_op),
                escaped
            )
            .expect("写 String 不会失败");
        }
        WatermarkMode::Tiled => {
            let font_size = (w.min(h) * 0.032).clamp(13.0, 22.0);
            let label_w = estimate_text_width(&label, font_size);
            let step_x = (label_w + font_size * 4.2).max(160.0);
            let step_y = (font_size * 5.2).max(96.0);
            let cx = x0 + w * 0.5;
            let cy = y0 + h * 0.5;
            let span = w.hypot(h) * 0.65 + step_x;
            write!(
                svg,
                r##"<g transform="rotate(-26 {} {})" font-family="{}" font-size="{}" font-weight="600" text-anchor="middle" fill="#ffffff" fill-opacity="{}" stroke="#0f172a" stroke-opacity="{}" stroke-width="1.3" stroke-linejoin="round" paint-order="stroke fill">"##,
                number(cx),
                number(cy),
                FONT_FAMILY,
                number(font_size),
                number(op),
                number(stroke_op),
            )
            .expect("写 String 不会失败");
            let mut row_idx = 0usize;
            let mut y = cy - span;
            while y <= cy + span {
                let row_shift = if row_idx % 2 == 1 { step_x * 0.5 } else { 0.0 };
                let mut x = cx - span - row_shift;
                while x <= cx + span {
                    write!(
                        svg,
                        r#"<text x="{}" y="{}">{}</text>"#,
                        number(x),
                        number(y),
                        escaped
                    )
                    .expect("写 String 不会失败");
                    x += step_x;
                }
                y += step_y;
                row_idx += 1;
            }
            svg.push_str("</g>");
        }
    }
}

pub fn current_watermark_date() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

fn watermark_label(wm: &DocumentWatermark) -> String {
    let base = wm.text.trim();
    if wm.include_date {
        let date = current_watermark_date();
        if base.is_empty() {
            date
        } else {
            format!("{base} · {date}")
        }
    } else if base.is_empty() {
        String::new()
    } else {
        base.to_string()
    }
}

fn estimate_text_width(text: &str, font_size: f64) -> f64 {
    let ems: f64 = text
        .chars()
        .map(|ch| {
            if ch.is_whitespace() || ch.is_control() {
                0.32
            } else if ch <= '\u{024f}' {
                0.58
            } else {
                0.96
            }
        })
        .sum();
    (ems.max(1.0) * font_size).max(font_size * 0.8)
}

fn contrast_ink_for_hex(hex: &str) -> &'static str {
    let Some(raw) = hex.strip_prefix('#') else {
        return "#ffffff";
    };
    let (r, g, b) = match raw.len() {
        3 | 4 => {
            let mut it = raw.chars().filter_map(|c| c.to_digit(16));
            let (Some(r), Some(g), Some(b)) = (it.next(), it.next(), it.next()) else {
                return "#ffffff";
            };
            ((r * 17) as f64, (g * 17) as f64, (b * 17) as f64)
        }
        6 | 8 => {
            let r = u8::from_str_radix(&raw[0..2], 16).unwrap_or(0) as f64;
            let g = u8::from_str_radix(&raw[2..4], 16).unwrap_or(0) as f64;
            let b = u8::from_str_radix(&raw[4..6], 16).unwrap_or(0) as f64;
            (r, g, b)
        }
        _ => return "#ffffff",
    };
    let luma = (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255.0;
    if luma > 0.68 {
        "#0f172a"
    } else {
        "#ffffff"
    }
}

fn escape_xml(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

fn number(value: f64) -> String {
    if value == -0.0 {
        "0".to_string()
    } else {
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::path::{Path, PathBuf};
    use std::time::Instant;

    struct GoldenDifference {
        changed_pixels: usize,
        max_channel_delta: u8,
        dimension_mismatch: bool,
        diff: RgbaImage,
    }

    fn compare_golden(
        expected: &RgbaImage,
        actual: &RgbaImage,
        channel_tolerance: u8,
        changed_pixel_tolerance: usize,
    ) -> Option<GoldenDifference> {
        let width = expected.width().max(actual.width());
        let height = expected.height().max(actual.height());
        let dimension_mismatch = expected.dimensions() != actual.dimensions();
        let mut changed_pixels = 0usize;
        let mut max_channel_delta = 0u8;
        let mut diff = RgbaImage::from_pixel(width, height, Rgba([0, 0, 0, 255]));

        for y in 0..height {
            for x in 0..width {
                let expected_pixel = (x < expected.width() && y < expected.height())
                    .then(|| expected.get_pixel(x, y).0);
                let actual_pixel =
                    (x < actual.width() && y < actual.height()).then(|| actual.get_pixel(x, y).0);
                let Some((expected_pixel, actual_pixel)) = expected_pixel.zip(actual_pixel) else {
                    changed_pixels += 1;
                    max_channel_delta = u8::MAX;
                    diff.put_pixel(x, y, Rgba([255, 0, 255, 255]));
                    continue;
                };
                let pixel_delta = expected_pixel
                    .into_iter()
                    .zip(actual_pixel)
                    .map(|(expected, actual)| expected.abs_diff(actual))
                    .max()
                    .unwrap_or(0);
                max_channel_delta = max_channel_delta.max(pixel_delta);
                if pixel_delta > channel_tolerance {
                    changed_pixels += 1;
                    let intensity = pixel_delta.saturating_mul(4).max(32);
                    diff.put_pixel(x, y, Rgba([255, 255 - intensity, 255 - intensity, 255]));
                }
            }
        }

        (dimension_mismatch || changed_pixels > changed_pixel_tolerance).then_some(
            GoldenDifference {
                changed_pixels,
                max_channel_delta,
                dimension_mismatch,
                diff,
            },
        )
    }

    fn write_rgba_png(path: &Path, image: &RgbaImage) {
        let png = crate::png_io::encode_png(image.as_raw(), image.width(), image.height())
            .expect("金图证据编码失败");
        std::fs::write(path, png).expect("金图证据写入失败");
    }

    fn persist_golden_failure(
        directory: &Path,
        name: &str,
        expected: &RgbaImage,
        actual: &RgbaImage,
        difference: &GoldenDifference,
    ) -> [PathBuf; 3] {
        std::fs::create_dir_all(directory).expect("金图证据目录创建失败");
        let paths = [
            directory.join(format!("{name}-expected.png")),
            directory.join(format!("{name}-actual.png")),
            directory.join(format!("{name}-diff.png")),
        ];
        write_rgba_png(&paths[0], expected);
        write_rgba_png(&paths[1], actual);
        write_rgba_png(&paths[2], &difference.diff);
        paths
    }

    fn assert_rgba_golden(
        name: &str,
        actual: &RgbaImage,
        channel_tolerance: u8,
        changed_pixel_tolerance: usize,
    ) {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../apps/legacy-tauri/native/tests/fixtures/pin-render-v2")
            .join(format!("{name}.png"));
        let expected_png = std::fs::read(&fixture).unwrap_or_else(|error| {
            let directory = golden_artifact_directory();
            std::fs::create_dir_all(&directory).expect("金图证据目录创建失败");
            let actual_path = directory.join(format!("{name}-actual.png"));
            write_rgba_png(&actual_path, actual);
            panic!(
                "金图不存在或不可读：{}；当前输出已写入 {}：{error}",
                fixture.display(),
                actual_path.display()
            );
        });
        let expected = decode(&expected_png);
        let Some(difference) = compare_golden(
            &expected,
            actual,
            channel_tolerance,
            changed_pixel_tolerance,
        ) else {
            return;
        };
        let paths = persist_golden_failure(
            &golden_artifact_directory(),
            name,
            &expected,
            actual,
            &difference,
        );
        panic!(
            "金图差异超限：尺寸不一致={}，超差像素={}（容差 {}），最大通道差={}（容差 {}）；证据：{}、{}、{}",
            difference.dimension_mismatch,
            difference.changed_pixels,
            changed_pixel_tolerance,
            difference.max_channel_delta,
            channel_tolerance,
            paths[0].display(),
            paths[1].display(),
            paths[2].display()
        );
    }

    fn golden_artifact_directory() -> PathBuf {
        std::env::var_os("CLIPPY_TEST_ARTIFACT_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../target/test-artifacts/pin-render-v2")
            })
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
        for y in 0..height {
            for x in 0..width {
                rgba.extend_from_slice(&[
                    (x * 17 + y * 3) as u8,
                    (x * 5 + y * 19) as u8,
                    (x * 11 + y * 7) as u8,
                    255,
                ]);
            }
        }
        crate::png_io::encode_png(&rgba, width, height).unwrap()
    }

    fn effect() -> Value {
        serde_json::json!({
            "blurRadius": 2,
            "mosaicCell": 3,
            "spotlightDim": 0.5,
            "magnifierZoom": 2
        })
    }

    fn adjustments() -> Value {
        serde_json::json!({
            "grayscale": false,
            "brightness": 0,
            "contrast": 0,
            "saturation": 0,
            "cornerRadius": 0
        })
    }

    fn decode(png: &[u8]) -> RgbaImage {
        image::load_from_memory_with_format(png, image::ImageFormat::Png)
            .unwrap()
            .into_rgba8()
    }

    #[test]
    fn default_adjustments_preserve_every_channel_and_alpha_in_png_output() {
        let source = RgbaImage::from_fn(256, 1, |x, _| {
            Rgba([x as u8, (255 - x) as u8, 200, x as u8])
        });
        let source_png = crate::png_io::encode_png(source.as_raw(), 256, 1).unwrap();
        let rendered = render(&source_png, 256, 1, &serde_json::json!([]), &adjustments()).unwrap();
        assert_eq!(decode(&rendered), source);
    }

    #[test]
    fn mosaic_uses_source_pixel_cells_including_partial_edge_cells() {
        let source = RgbaImage::from_fn(32, 24, |x, y| {
            Rgba([
                ((x * 17 + y * 7) % 256) as u8,
                ((x * 3 + y * 19) % 256) as u8,
                ((x * 11 + y * 5) % 256) as u8,
                255,
            ])
        });
        let source_png = crate::png_io::encode_png(source.as_raw(), 32, 24).unwrap();
        let annotations = serde_json::json!([{"id":"m","type":"mosaic",
            "rect":{"x":1,"y":2,"width":26,"height":14},
            "effect":{"mosaicCell":12,"blurRadius":8,"spotlightDim":0.5,"magnifierZoom":2}}]);
        let output = decode(&render(&source_png, 32, 24, &annotations, &adjustments()).unwrap());
        // 同一组独立求和结果也由真实浏览器 Canvas smoke 在 25/50/100/200% 校验。
        for (x, y, expected) in [
            (7, 8, [143, 139, 109, 255]),
            (19, 8, [118, 134, 141, 255]),
            (25, 8, [177, 134, 62, 255]),
            (7, 14, [137, 39, 144, 255]),
            (19, 14, [149, 75, 105, 255]),
            (25, 14, [23, 96, 97, 255]),
        ] {
            assert_eq!(output.get_pixel(x, y).0, expected);
        }
        assert_eq!(output.get_pixel(0, 0), source.get_pixel(0, 0));
    }

    #[test]
    fn mosaic_preview_samples_the_same_pixels_as_the_editor_for_a_cropped_viewport() {
        use crate::editor::{Editor, Tool};

        let source = RgbaImage::from_fn(64, 54, |x, y| {
            Rgba([
                (23 * x) as u8,
                (43 * y) as u8,
                (67 * (x + y)) as u8,
                (7 * x + y) as u8,
            ])
        });
        let borrowed = image::ImageBuffer::from_raw(
            source.width(),
            source.height(),
            source.as_raw().as_slice(),
        )
        .unwrap();
        let (from, to) = ([0.875, 0.875], [0.125, 0.125]);
        let preview = mosaic_preview(&borrowed, [7, 9, 47, 45], from, to);
        assert_eq!(preview.bounds, [5, 4, 35, 32]);
        assert_eq!(preview.tiles.dimensions(), (3, 3));

        let original = image::imageops::crop_imm(&source, 7, 9, 40, 36).to_image();
        let mut editor = Editor::new(Arc::new(original.clone()));
        editor
            .annotate(Tool::Mosaic, &[from, to], "", 3.0, "")
            .unwrap();
        let output = editor.snapshot().render().unwrap();
        for (x, y, pixel) in output.enumerate_pixels() {
            let expected = if (5..35).contains(&x) && (4..32).contains(&y) {
                preview
                    .tiles
                    .get_pixel((x - 5) / DEFAULT_MOSAIC_CELL, (y - 4) / DEFAULT_MOSAIC_CELL)
            } else {
                original.get_pixel(x, y)
            };
            assert_eq!(pixel, expected, "{x}, {y}");
        }
    }

    #[test]
    fn pixel_effect_sampling_uses_premultiplied_alpha_without_hidden_rgb_halos() {
        let source = RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 0]).unwrap();
        let bounds = PixelRect {
            x0: 0,
            y0: 0,
            x1: 2,
            y1: 1,
        };
        let mut mosaic = source.clone();
        apply_mosaic_region(&source, bounds, &mut mosaic, bounds, bounds, 6);
        assert_eq!(mosaic.get_pixel(0, 0).0, [255, 0, 0, 128]);
        assert_eq!(mosaic.get_pixel(1, 0).0, [255, 0, 0, 128]);

        let sampled = bilinear_sample(&source, 65_536, 32_768);
        assert_eq!(sampled.0, [255, 0, 0, 128]);

        let blurred = three_pass_box_blur(&source, 1);
        for pixel in blurred.pixels() {
            assert_eq!(pixel[0], 255);
            assert_eq!(pixel[1], 0);
            assert_eq!(pixel[2], 0, "透明蓝色不能渗入可见边缘");
            assert!(pixel[3] > 0 && pixel[3] < 255);
        }
    }

    #[test]
    fn rounded_capture_cuts_annotation_corners_but_preserves_center_alpha() {
        let source = RgbaImage::from_pixel(32, 24, Rgba([128, 200, 254, 128]));
        let annotations = serde_json::json!([{"id":"r","type":"highlight","color":"#ff0000","size":2,
            "rect":{"x":4,"y":4,"width":24,"height":16}}]);
        let mut adjusted = adjustments();
        adjusted["cornerRadius"] = serde_json::json!(8);
        let output =
            decode(&render_capture(source, (4, 4, 24, 16), &annotations, &adjusted).unwrap());
        assert_eq!(output.get_pixel(0, 0)[3], 0);
        assert!(output.get_pixel(12, 8)[3] > 128);
    }

    #[test]
    fn fixed_point_adjustments_are_stable_and_keep_alpha() {
        let source = RgbaImage::from_raw(1, 1, vec![20, 100, 220, 77]).unwrap();
        let output = apply_adjustments(
            source,
            &Adjustments {
                grayscale: true,
                brightness: 20.0,
                contrast: -10.0,
                saturation: 35.0,
                corner_radius: 0.0,
                ..Adjustments::default()
            },
        );
        assert_eq!(output.as_raw(), &[112, 112, 112, 77]);
    }

    #[test]
    fn effects_sample_the_adjusted_source_and_preserve_document_order() {
        let source_png = png(12, 10);
        let annotations = serde_json::json!([
            {"id":"m","type":"mosaic","rect":{"x":1,"y":1,"width":5,"height":5},"effect":effect()},
            {"id":"z","type":"magnifier","rect":{"x":6,"y":2,"width":5,"height":6},"effect":effect()},
            {"id":"s","type":"spotlight","rect":{"x":2,"y":2,"width":8,"height":6},"effect":effect()}
        ]);
        let first = render(&source_png, 12, 10, &annotations, &adjustments()).unwrap();
        let second = render(&source_png, 12, 10, &annotations, &adjustments()).unwrap();
        assert_eq!(decode(&first), decode(&second));
        assert_ne!(decode(&first), decode(&source_png));
    }

    #[test]
    fn capture_viewport_matches_the_same_area_of_a_full_render() {
        let source_png = png(24, 18);
        let source = decode(&source_png);
        let annotations = serde_json::json!([
            {"id":"b","type":"blur","rect":{"x":2,"y":2,"width":15,"height":10},"effect":effect()},
            {"id":"p","type":"pen","color":"#ff3b30","size":2,"points":[{"x":1,"y":1},{"x":22,"y":16}]}
        ]);
        let full = decode(&render(&source_png, 24, 18, &annotations, &adjustments()).unwrap());
        let cropped =
            decode(&render_capture(source, (5, 4, 12, 9), &annotations, &adjustments()).unwrap());
        assert_eq!(
            cropped,
            image::imageops::crop_imm(&full, 5, 4, 12, 9).to_image()
        );
    }

    #[test]
    fn capture_viewport_preserves_every_cross_boundary_effect_and_vector() {
        let source_png = png(120, 90);
        let source = decode(&source_png);
        let annotations = serde_json::json!([
            {"id":"b","type":"blur","rect":{"x":18,"y":14,"width":42,"height":35},"effect":{"blurRadius":5,"mosaicCell":11,"spotlightDim":0.35,"magnifierZoom":2.25}},
            {"id":"m","type":"mosaic","rect":{"x":23,"y":11,"width":78,"height":54},"effect":{"blurRadius":5,"mosaicCell":11,"spotlightDim":0.35,"magnifierZoom":2.25}},
            {"id":"z","type":"magnifier","rect":{"x":20,"y":5,"width":85,"height":75},"effect":{"blurRadius":5,"mosaicCell":11,"spotlightDim":0.35,"magnifierZoom":2.25}},
            {"id":"s","type":"spotlight","rect":{"x":32,"y":22,"width":51,"height":43},"effect":{"blurRadius":5,"mosaicCell":11,"spotlightDim":0.35,"magnifierZoom":2.25}},
            {"id":"p","type":"pen","color":"#ff3b30","size":4,"points":[{"x":8,"y":8},{"x":112,"y":79}]},
            {"id":"e","type":"ellipse","color":"#0a84ff","size":3,"rect":{"x":29,"y":17,"width":63,"height":58}},
            {"id":"q","type":"measure","color":"#34c759","size":3,"from":{"x":14,"y":54},"to":{"x":108,"y":54}},
            {"id":"t","type":"text","color":"#ffffff","size":3,"at":{"x":28,"y":31},"text":"跨边界 A<&>","fontFamily":"system-ui"}
        ]);
        let adjusted = serde_json::json!({
            "grayscale": true,
            "brightness": 9,
            "contrast": -7,
            "saturation": 13,
            "cornerRadius": 0
        });
        let crop = (37, 26, 39, 31);
        let effects = serde_json::Value::Array(annotations.as_array().unwrap()[..4].to_vec());
        let full = decode(&render(&source_png, 120, 90, &effects, &adjusted).unwrap());
        let effect_viewport = decode(
            &render_capture(source.clone(), crop, &effects, &adjusted)
                .expect("选区效果工作集渲染失败"),
        );
        let expected = image::imageops::crop_imm(&full, crop.0, crop.1, crop.2, crop.3).to_image();
        assert_eq!(effect_viewport, expected);

        // resvg 对视口边缘裁剪的长路径与整图后裁剪会产生细微抗锯齿差异，
        // 因此矢量层用固定 RGBA 金图约束，而效果采样仍保持上面的逐像素等价。
        let first = render_capture(source.clone(), crop, &annotations, &adjusted).unwrap();
        let second = render_capture(source, crop, &annotations, &adjusted).unwrap();
        assert_eq!(first, second, "相同工程的选区 PNG 必须字节级确定");
        let viewport = decode(&first);
        assert_ne!(viewport, effect_viewport, "跨边界矢量必须进入选区输出");
        // 对比度中心合并取整修复后更新金图；默认全通道恒等性另有独立逐像素测试。
        let digest = format!("{:x}", Sha256::digest(viewport.as_raw()));
        assert_eq!(
            digest,
            "62269d1ef10f03d226b5bedd72d3d4ea523d37a70ff76210b3ff48aa5d91572a"
        );
    }

    #[test]
    fn capture_viewport_rejects_empty_or_out_of_bounds_rectangles() {
        let source = decode(&png(8, 6));
        assert!(render_capture(
            source.clone(),
            (0, 0, 0, 2),
            &serde_json::json!([]),
            &adjustments()
        )
        .is_err());
        assert!(
            render_capture(source, (7, 5, 2, 2), &serde_json::json!([]), &adjustments()).is_err()
        );
    }

    #[test]
    fn every_vector_tool_and_fixed_chinese_font_render_without_system_fonts() {
        let source_png = png(240, 160);
        let annotations = serde_json::json!([
            {"id":"p","type":"pen","color":"#ff3b30","size":4,"points":[{"x":5,"y":5},{"x":50,"y":20}]},
            {"id":"k","type":"marker","color":"#ffcc00","size":4,"points":[{"x":5,"y":30},{"x":70,"y":30}]},
            {"id":"r","type":"rect","color":"#34c759","size":3,"rect":{"x":10,"y":40,"width":40,"height":30}},
            {"id":"e","type":"ellipse","color":"#0a84ff","size":3,"rect":{"x":60,"y":40,"width":40,"height":30}},
            {"id":"h","type":"highlight","color":"#ffcc00","size":3,"rect":{"x":110,"y":40,"width":40,"height":30}},
            {"id":"l","type":"line","color":"#ffffff","size":3,"from":{"x":10,"y":80},"to":{"x":70,"y":100}},
            {"id":"a","type":"arrow","color":"#ff3b30","size":3,"from":{"x":80,"y":80},"to":{"x":140,"y":100}},
            {"id":"q","type":"measure","color":"#34c759","size":3,"from":{"x":10,"y":130},"to":{"x":100,"y":130}},
            {"id":"t","type":"text","color":"#ffffff","size":4,"at":{"x":145,"y":80},"text":"Clippy 中文 <&>","fontFamily":"system-ui"}
        ]);
        let output = render(&source_png, 240, 160, &annotations, &adjustments()).unwrap();
        assert_eq!(decode(&output).dimensions(), (240, 160));
        assert_ne!(decode(&output), decode(&source_png));
    }

    #[test]
    fn combined_fixture_matches_the_reviewed_rgba_golden() {
        let source_png = png(64, 48);
        let annotations = serde_json::json!([
            {"id":"b","type":"blur","rect":{"x":0,"y":0,"width":18,"height":16},"effect":effect()},
            {"id":"m","type":"mosaic","rect":{"x":18,"y":0,"width":18,"height":16},"effect":effect()},
            {"id":"z","type":"magnifier","rect":{"x":36,"y":0,"width":20,"height":18},"effect":effect()},
            {"id":"s","type":"spotlight","rect":{"x":3,"y":3,"width":58,"height":42},"effect":effect()},
            {"id":"p","type":"pen","color":"#ff3b30","size":2,"points":[{"x":2,"y":22},{"x":30,"y":27}]},
            {"id":"k","type":"marker","color":"#ffcc00","size":2,"points":[{"x":32,"y":22},{"x":61,"y":25}]},
            {"id":"r","type":"rect","color":"#34c759","size":2,"rect":{"x":3,"y":29,"width":12,"height":9}},
            {"id":"e","type":"ellipse","color":"#0a84ff","size":2,"rect":{"x":17,"y":29,"width":12,"height":9}},
            {"id":"h","type":"highlight","color":"#ffcc00","size":2,"rect":{"x":31,"y":29,"width":12,"height":9}},
            {"id":"l","type":"line","color":"#ffffff","size":2,"from":{"x":45,"y":30},"to":{"x":61,"y":38}},
            {"id":"a","type":"arrow","color":"#ff3b30","size":2,"from":{"x":2,"y":43},"to":{"x":18,"y":41}},
            {"id":"q","type":"measure","color":"#34c759","size":2,"from":{"x":22,"y":43},"to":{"x":42,"y":43}},
            {"id":"t","type":"text","color":"#ffffff","size":2,"at":{"x":44,"y":39},"text":"中A<&>","fontFamily":"system-ui"}
        ]);
        let adjusted = serde_json::json!({
            "grayscale": false,
            "brightness": 8,
            "contrast": 12,
            "saturation": -15,
            "cornerRadius": 5
        });
        let output = render(&source_png, 64, 48, &annotations, &adjusted).unwrap();
        let image = decode(&output);
        // 权威软件渲染器必须逐像素稳定。若未来确需放宽平台差异，应在这里显式登记
        // 通道/像素容差；超差时 target/test-artifacts 会保留三张可视证据。
        assert_rgba_golden("combined-tools", &image, 0, 0);
    }

    #[test]
    fn golden_failure_writer_emits_expected_actual_and_visual_diff() {
        let expected = RgbaImage::from_pixel(2, 1, Rgba([10, 20, 30, 255]));
        let mut actual = expected.clone();
        actual.put_pixel(1, 0, Rgba([40, 20, 30, 255]));
        assert!(
            compare_golden(&expected, &actual, 30, 0).is_none(),
            "已登记通道容差内的差异不应失败"
        );
        let difference = compare_golden(&expected, &actual, 0, 0).unwrap();
        assert_eq!(difference.changed_pixels, 1);
        assert_eq!(difference.max_channel_delta, 30);

        let directory = tempfile::tempdir().unwrap();
        let paths = persist_golden_failure(
            directory.path(),
            "intentional-mismatch",
            &expected,
            &actual,
            &difference,
        );
        for path in &paths {
            assert!(path.is_file(), "缺少可审阅金图证据：{}", path.display());
            assert_eq!(decode(&std::fs::read(path).unwrap()).dimensions(), (2, 1));
        }
        assert_eq!(decode(&std::fs::read(&paths[0]).unwrap()), expected);
        assert_eq!(decode(&std::fs::read(&paths[1]).unwrap()), actual);
        assert_ne!(
            decode(&std::fs::read(&paths[2]).unwrap()),
            RgbaImage::from_pixel(2, 1, Rgba([0, 0, 0, 255]))
        );
    }

    #[test]
    fn renderer_rejects_oversized_images_and_blur_caches_without_allocating_them() {
        let empty = Vec::new();
        assert!(validate_effect_budget(&empty, 8_192, 4_096).is_ok());
        assert_eq!(
            validate_effect_budget(&empty, 8_192, 4_097).unwrap_err(),
            "renderer v2 图像像素超过安全预算"
        );

        let annotations: Vec<Annotation> = serde_json::from_value(serde_json::json!([
            {"id":"a","type":"blur","rect":{"x":0,"y":0,"width":1,"height":1},"effect":{"blurRadius":1,"mosaicCell":6,"spotlightDim":0.5,"magnifierZoom":2}},
            {"id":"b","type":"blur","rect":{"x":0,"y":0,"width":1,"height":1},"effect":{"blurRadius":2,"mosaicCell":6,"spotlightDim":0.5,"magnifierZoom":2}},
            {"id":"c","type":"blur","rect":{"x":0,"y":0,"width":1,"height":1},"effect":{"blurRadius":3,"mosaicCell":6,"spotlightDim":0.5,"magnifierZoom":2}}
        ]))
        .unwrap();
        assert_eq!(
            validate_effect_budget(&annotations, 4_096, 4_096).unwrap_err(),
            "renderer v2 模糊缓存超过安全预算"
        );
    }

    #[test]
    #[ignore = "4K renderer v2 手动性能探针"]
    fn renderer_v2_4k_performance_probe() {
        let source_png = png(3_840, 2_160);
        let annotations = serde_json::json!([
            {"id":"b","type":"blur","rect":{"x":40,"y":40,"width":700,"height":420},"effect":{"blurRadius":8,"mosaicCell":16,"spotlightDim":0.5,"magnifierZoom":2}},
            {"id":"m","type":"mosaic","rect":{"x":800,"y":80,"width":800,"height":500},"effect":{"blurRadius":8,"mosaicCell":16,"spotlightDim":0.5,"magnifierZoom":2}},
            {"id":"z","type":"magnifier","rect":{"x":1700,"y":120,"width":640,"height":480},"effect":{"blurRadius":8,"mosaicCell":16,"spotlightDim":0.5,"magnifierZoom":2}},
            {"id":"s","type":"spotlight","rect":{"x":200,"y":160,"width":3400,"height":1800},"effect":{"blurRadius":8,"mosaicCell":16,"spotlightDim":0.3,"magnifierZoom":2}},
            {"id":"p","type":"pen","color":"#ff3b30","size":8,"points":[{"x":100,"y":800},{"x":1900,"y":1100},{"x":3600,"y":900}]},
            {"id":"r","type":"rect","color":"#34c759","size":8,"rect":{"x":400,"y":1200,"width":900,"height":600}},
            {"id":"a","type":"arrow","color":"#0a84ff","size":8,"from":{"x":1500,"y":1800},"to":{"x":3000,"y":1200}},
            {"id":"t","type":"text","color":"#ffffff","size":10,"at":{"x":2600,"y":1700},"text":"Clippy 4K 跨平台","fontFamily":"system-ui"}
        ]);
        let started = Instant::now();
        let output = render(&source_png, 3_840, 2_160, &annotations, &adjustments()).unwrap();
        let elapsed = started.elapsed();
        assert_eq!(decode(&output).dimensions(), (3_840, 2_160));
        eprintln!("renderer v2 4K 合成耗时: {elapsed:?}");
    }

    #[test]
    #[ignore = "4K 冻结帧小选区手动性能探针"]
    fn renderer_v2_4k_small_capture_performance_probe() {
        let source = decode(&png(3_840, 2_160));
        let annotations = serde_json::json!([
            {"id":"b","type":"blur","rect":{"x":1420,"y":700,"width":900,"height":620},"effect":{"blurRadius":8,"mosaicCell":16,"spotlightDim":0.3,"magnifierZoom":2}},
            {"id":"m","type":"mosaic","rect":{"x":1500,"y":760,"width":800,"height":500},"effect":{"blurRadius":8,"mosaicCell":16,"spotlightDim":0.3,"magnifierZoom":2}},
            {"id":"z","type":"magnifier","rect":{"x":1700,"y":820,"width":380,"height":300},"effect":{"blurRadius":8,"mosaicCell":16,"spotlightDim":0.3,"magnifierZoom":2}},
            {"id":"s","type":"spotlight","rect":{"x":1300,"y":650,"width":1300,"height":900},"effect":{"blurRadius":8,"mosaicCell":16,"spotlightDim":0.3,"magnifierZoom":2}},
            {"id":"p","type":"pen","color":"#ff3b30","size":8,"points":[{"x":1000,"y":600},{"x":1900,"y":1100},{"x":2800,"y":1400}]},
            {"id":"t","type":"text","color":"#ffffff","size":10,"at":{"x":1650,"y":900},"text":"Clippy 4K 选区","fontFamily":"system-ui"}
        ]);
        let parsed: Vec<Annotation> = serde_json::from_value(annotations.clone()).unwrap();
        let output_rect = PixelRect {
            x0: 1_600,
            y0: 800,
            x1: 2_240,
            y1: 1_280,
        };
        let work_rect = effect_work_rect(&parsed, output_rect, 3_840, 2_160);
        assert!(
            work_rect.area() < 3_840_u64 * 2_160 / 8,
            "小选区工作集不得退化为整张 4K: {work_rect:?}"
        );
        let started = Instant::now();
        let output =
            render_capture(source, (1_600, 800, 640, 480), &annotations, &adjustments()).unwrap();
        let elapsed = started.elapsed();
        assert_eq!(decode(&output).dimensions(), (640, 480));
        eprintln!(
            "renderer v2 4K 冻结帧 640x480 选区工作集: {}x{}，耗时: {elapsed:?}",
            work_rect.width(),
            work_rect.height()
        );
    }

    #[test]
    fn renderer_rejects_css_and_markup_colors() {
        let source_png = png(4, 4);
        let annotations = serde_json::json!([
            {"id":"x","type":"rect","color":"url(javascript:1)","size":2,"rect":{"x":0,"y":0,"width":2,"height":2}}
        ]);
        assert!(render(&source_png, 4, 4, &annotations, &adjustments()).is_err());
    }

    #[test]
    fn font_page_reclaim_keeps_subsequent_text_and_measure_renders_identical() {
        let compressed_sha_before = Sha256::digest(FONT_BYTES_BROTLI);
        let font_sha_before = Sha256::digest(decompress_font_bytes());
        let source_png = png(128, 64);
        let annotations = serde_json::json!([
            {"id":"m","type":"measure","color":"#34c759","size":3,"from":{"x":8,"y":44},"to":{"x":96,"y":44}},
            {"id":"t","type":"text","color":"#ffffff","size":4,"at":{"x":12,"y":18},"text":"Clippy 字库回收测试","fontFamily":"system-ui"}
        ]);
        let first = render(&source_png, 128, 64, &annotations, &adjustments()).unwrap();
        let second = render(&source_png, 128, 64, &annotations, &adjustments()).unwrap();
        assert_eq!(decode(&first).as_raw(), decode(&second).as_raw());
        assert_eq!(Sha256::digest(FONT_BYTES_BROTLI), compressed_sha_before);
        assert_eq!(Sha256::digest(decompress_font_bytes()), font_sha_before);
    }

    #[test]
    fn empty_watermark_without_date_renders_nothing_while_date_only_renders_date() {
        let source_png = png(160, 80);
        let annotations = serde_json::json!([]);
        let baseline = render(&source_png, 160, 80, &annotations, &adjustments()).unwrap();

        let adj_empty = serde_json::json!({
            "grayscale": false,
            "brightness": 0,
            "contrast": 0,
            "saturation": 0,
            "cornerRadius": 0,
            "watermark": {
                "mode": "corner",
                "text": "",
                "includeDate": false,
                "opacity": 0.45
            }
        });
        let empty_rendered = render(&source_png, 160, 80, &annotations, &adj_empty).unwrap();
        assert_eq!(
            decode(&empty_rendered).as_raw(),
            decode(&baseline).as_raw(),
            "空水印且不勾选日期时不应对画面做任何绘制"
        );

        let adj_date = serde_json::json!({
            "grayscale": false,
            "brightness": 0,
            "contrast": 0,
            "saturation": 0,
            "cornerRadius": 0,
            "watermark": {
                "mode": "corner",
                "text": "   ",
                "includeDate": true,
                "opacity": 0.45
            }
        });
        let date_rendered = render(&source_png, 160, 80, &annotations, &adj_date).unwrap();
        assert_ne!(
            decode(&date_rendered).as_raw(),
            decode(&baseline).as_raw(),
            "空水印仅勾选日期时应只绘制日期文本"
        );
    }
}
