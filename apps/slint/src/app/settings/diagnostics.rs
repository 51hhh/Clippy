use std::fmt::Write as _;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use clippy_core::{config::AppConfig, image_output::DEFAULT_FILENAME_TEMPLATE};
#[cfg(target_os = "linux")]
use clippy_platform::session::DesktopSession;
use clippy_platform::{
    capabilities::Capabilities, capture::freeze, identity::DeploymentIdentity, paths::AppPaths,
};

#[cfg(target_os = "linux")]
use crate::GnomeHelperView;
use crate::{
    locale::{message, tr},
    OcrStatus,
};

/// 截图多屏几何与缩放诊断 Issue 模板链接。
pub(in crate::app) const CAPTURE_ISSUE_URL: &str =
    "https://github.com/51hhh/Clippy/issues/new?template=capture-geometry.yml";

#[derive(Debug, Clone)]
pub(in crate::app) struct DiagnosticsReport {
    pub(in crate::app) report: String,
    pub(in crate::app) summary: String,
}

/// 在后台线程收集屏幕捕获、显示器几何与运行环境诊断信息。
pub(in crate::app) fn collect_report(
    identity: &DeploymentIdentity,
    paths: &AppPaths,
    config: &AppConfig,
    #[cfg(target_os = "linux")] gnome_helper: &GnomeHelperView,
    ocr_status: &OcrStatus,
    build_label: &str,
) -> DiagnosticsReport {
    let mut out = String::new();
    let epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let _ = writeln!(out, "# Clippy Screen Capture Diagnostics");
    let _ = writeln!(out, "build: {build_label}");
    let _ = writeln!(
        out,
        "platform: {} {} ({})",
        std::env::consts::OS,
        std::env::consts::ARCH,
        identity.current_platform().data_namespace
    );
    let _ = writeln!(out, "timestamp_unix: {epoch}");
    let platform = Capabilities::probe();
    let _ = writeln!(
        out,
        "session: {:?} (xwayland={})",
        platform.session, platform.xwayland
    );
    let _ = writeln!(
        out,
        "capture_backend: {:?} ({:?})",
        platform.capture, platform.capture_status
    );
    let _ = writeln!(
        out,
        "shortcut_backend: {:?} ({:?})",
        platform.shortcuts, platform.shortcut_status
    );

    #[cfg(target_os = "linux")]
    {
        for key in [
            "XDG_SESSION_TYPE",
            "XDG_CURRENT_DESKTOP",
            "DESKTOP_SESSION",
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "SLINT_BACKEND",
            "SLINT_SCALE_FACTOR",
            "QT_SCALE_FACTOR",
            "GDK_SCALE",
        ] {
            if let Some(val) = std::env::var_os(key) {
                let text = val.to_string_lossy();
                if !text.is_empty() {
                    let _ = writeln!(out, "env.{key}: {text}");
                }
            }
        }
        if platform.session == DesktopSession::Wayland && platform.gnome {
            let _ = writeln!(
                out,
                "gnome_helper: {} ({})",
                gnome_helper.title, gnome_helper.detail
            );
        }
    }

    let _ = writeln!(out, "data_dir: {}", paths.data_dir.display());
    let save_dir = if config.screenshot_save_dir.trim().is_empty() {
        format!("{} (default)", paths.screenshot_fallback_dir.display())
    } else {
        config.screenshot_save_dir.clone()
    };
    let template = if config.screenshot_filename_template.trim().is_empty() {
        DEFAULT_FILENAME_TEMPLATE
    } else {
        config.screenshot_filename_template.trim()
    };
    let _ = writeln!(out, "screenshot_dir: {save_dir}");
    let _ = writeln!(out, "screenshot_template: {template}");
    let _ = writeln!(
        out,
        "ocr: enabled={} engine={} state={}",
        config.ocr_enabled, ocr_status.engine, ocr_status.enhanced_state
    );
    // 安全契约：诊断报告严禁输出翻译端点 URL 或任何 API Key/路径令牌。
    // 若后续扩展翻译状态字段，必须经 clippy_translate::service::redact_endpoint_for_display 脱敏。

    let started = Instant::now();
    let capture_result = freeze();
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    let summary = match capture_result {
        Ok(outputs) => {
            let summaries: Vec<OutputSummary> = outputs
                .iter()
                .map(|frame| {
                    let output = &frame.output;
                    let geometry = output.geometry();
                    let (pixel_w, pixel_h) = output.size();
                    OutputSummary {
                        name: output.name().to_owned(),
                        x: geometry.x,
                        y: geometry.y,
                        logical_w: geometry.width,
                        logical_h: geometry.height,
                        pixel_w,
                        pixel_h,
                    }
                })
                .collect();
            for line in format_outputs(&summaries) {
                let _ = writeln!(out, "{line}");
            }
            let _ = writeln!(out, "freeze_latency_ms: {elapsed_ms:.1}");
            message(
                "Diagnostics collected: {0} display(s) · {1} ms",
                &[&outputs.len(), &format_args!("{elapsed_ms:.0}")],
            )
        }
        Err(error) => {
            let _ = writeln!(out, "capture_probe_error: {error}");
            let _ = writeln!(out, "freeze_latency_ms: {elapsed_ms:.1}");
            message("Diagnostics collected with capture error: {0}", &[&error])
        }
    };

    let _ = tr("Diagnostics");
    DiagnosticsReport {
        report: out.trim_end().to_string(),
        summary,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct OutputSummary {
    pub(in crate::app) name: String,
    pub(in crate::app) x: i32,
    pub(in crate::app) y: i32,
    pub(in crate::app) logical_w: u32,
    pub(in crate::app) logical_h: u32,
    pub(in crate::app) pixel_w: u32,
    pub(in crate::app) pixel_h: u32,
}

/// 按统一逻辑并集公式输出每块显示器和预期合成画布尺寸。
pub(in crate::app) fn format_outputs(outputs: &[OutputSummary]) -> Vec<String> {
    if outputs.is_empty() {
        return vec!["displays: none (union unavailable)".to_string()];
    }
    let mut lines = Vec::with_capacity(outputs.len() + 2);
    let mut min_x = i64::MAX;
    let mut min_y = i64::MAX;
    let mut max_x = i64::MIN;
    let mut max_y = i64::MIN;
    let mut max_scale = 1.0_f64;

    for (idx, out) in outputs.iter().enumerate() {
        let sx = if out.logical_w > 0 {
            out.pixel_w as f64 / out.logical_w as f64
        } else {
            1.0
        };
        let sy = if out.logical_h > 0 {
            out.pixel_h as f64 / out.logical_h as f64
        } else {
            1.0
        };
        max_scale = max_scale.max(sx).max(sy);
        min_x = min_x.min(out.x as i64);
        min_y = min_y.min(out.y as i64);
        max_x = max_x.max(out.x as i64 + out.logical_w as i64);
        max_y = max_y.max(out.y as i64 + out.logical_h as i64);
        lines.push(format!(
            "display[{idx}] {}: logical={}x{}@{},{} pixels={}x{} scale={sx:.2}x{sy:.2}",
            out.name, out.logical_w, out.logical_h, out.x, out.y, out.pixel_w, out.pixel_h
        ));
    }

    let union_w = (max_x - min_x).max(0);
    let union_h = (max_y - min_y).max(0);
    let stage_w = ((union_w as f64) * max_scale).round() as i64;
    let stage_h = ((union_h as f64) * max_scale).round() as i64;
    lines.push(format!(
        "desktop_union: {}x{}@{},{} max_scale={max_scale:.4} expected_stage={}x{}",
        union_w, union_h, min_x, min_y, stage_w, stage_h
    ));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_outputs_computes_union_and_expected_stage() {
        let lines = format_outputs(&[
            OutputSummary {
                name: "DP-1".into(),
                x: 0,
                y: 0,
                logical_w: 2560,
                logical_h: 1440,
                pixel_w: 3840,
                pixel_h: 2160,
            },
            OutputSummary {
                name: "HDMI-1".into(),
                x: 2560,
                y: 408,
                logical_w: 1920,
                logical_h: 1200,
                pixel_w: 2560,
                pixel_h: 1600,
            },
        ]);
        assert_eq!(lines.len(), 3);
        assert!(lines[0].contains("scale=1.50x1.50"));
        assert!(lines[2].contains("desktop_union: 4480x1608@0,0"));
        assert!(lines[2].contains("expected_stage=6720x2412"));
    }

    #[test]
    fn format_outputs_handles_empty_monitor_list() {
        let lines = format_outputs(&[]);
        assert_eq!(lines, vec!["displays: none (union unavailable)"]);
    }
}
