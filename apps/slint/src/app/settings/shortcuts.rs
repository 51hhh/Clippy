use clippy_platform::shortcuts;
use clippy_storage::ArchiveScope;
use slint::winit_030::winit::keyboard::{KeyCode, ModifiersState};

use crate::locale::message;

/// 将物理按键与修饰键组合转换为可持久化、可解析的快捷键文本。
pub(in crate::app) fn recorded_shortcut(key: KeyCode, modifiers: ModifiersState) -> Option<String> {
    if !(modifiers.control_key() || modifiers.alt_key() || modifiers.super_key())
        || matches!(
            key,
            KeyCode::CapsLock
                | KeyCode::NumLock
                | KeyCode::ScrollLock
                | KeyCode::Escape
                | KeyCode::ControlLeft
                | KeyCode::ControlRight
                | KeyCode::ShiftLeft
                | KeyCode::ShiftRight
                | KeyCode::AltLeft
                | KeyCode::AltRight
                | KeyCode::SuperLeft
                | KeyCode::SuperRight
        )
    {
        return None;
    }
    let name = format!("{key:?}");
    let key = name
        .strip_prefix("Key")
        .or_else(|| name.strip_prefix("Digit"))
        .filter(|value| value.len() == 1)
        .unwrap_or(&name);
    let super_key = if cfg!(target_os = "macos") {
        "Command"
    } else {
        "Super"
    };
    let keys = [
        (modifiers.control_key(), "Ctrl"),
        (modifiers.alt_key(), "Alt"),
        (modifiers.shift_key(), "Shift"),
        (modifiers.super_key(), super_key),
        (true, key),
    ];
    let chord = keys
        .into_iter()
        .filter_map(|(active, key)| active.then_some(key))
        .collect::<Vec<_>>()
        .join("+");
    shortcuts::can_parse(&chord).then_some(chord)
}

/// 校验三个全局快捷键之间是否存在规范化后的内部冲突，返回 `[panel, pin, capture]` 警告文本。
pub(in crate::app) fn detect_internal_conflicts(
    panel: &str,
    pin: &str,
    capture: &str,
) -> [String; 3] {
    let items = [
        ("Global Shortcut", panel.trim()),
        ("Pin Shortcut", pin.trim()),
        ("Screenshot Shortcut", capture.trim()),
    ];
    let mut warnings = [String::new(), String::new(), String::new()];
    for i in 0..3 {
        if !shortcuts::can_parse(items[i].1) {
            continue;
        }
        for j in (i + 1)..3 {
            if !shortcuts::can_parse(items[j].1) {
                continue;
            }
            if chords_conflict(items[i].1, items[j].1) {
                warnings[i] = message("Conflicts with {0}", &[&items[j].0]);
                warnings[j] = message("Conflicts with {0}", &[&items[i].0]);
            }
        }
    }
    warnings
}

fn chords_conflict(a: &str, b: &str) -> bool {
    let sentinel = if !chords_same_text(a, "Ctrl+Alt+Shift+F24")
        && !chords_same_text(b, "Ctrl+Alt+Shift+F24")
    {
        "Ctrl+Alt+Shift+F24"
    } else {
        "Ctrl+Alt+Shift+F23"
    };
    shortcuts::validate(a, b, sentinel).is_err()
}

fn chords_same_text(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// 查询当前桌面系统快捷键以便在设置页向用户提示冲突风险。
pub(in crate::app) fn probe_gnome_system_bindings() -> Vec<(String, String)> {
    shortcuts::probe_system_conflicts()
}

pub(in crate::app) fn match_system_conflict(
    shortcut: &str,
    system_bindings: &[(String, String)],
) -> String {
    let trimmed = shortcut.trim();
    if !shortcuts::can_parse(trimmed) {
        return String::new();
    }
    for (sys_chord, label) in system_bindings {
        if chords_conflict(trimmed, sys_chord) {
            return message("May conflict with system shortcut ({0})", &[label]);
        }
    }
    String::new()
}

/// 解析导出请求：支持 `"clippy-export:<scope>|<0|1>|<path>"` 结构化载荷与旧版纯路径。
pub(in crate::app) fn parse_export_payload(argument: &str) -> (ArchiveScope, bool, &str) {
    let Some(rest) = argument.strip_prefix("clippy-export:") else {
        return (ArchiveScope::Full, false, argument);
    };
    let mut parts = rest.splitn(3, '|');
    let scope = match parts.next() {
        Some("favorites") => ArchiveScope::Favorites,
        Some("pin_workspace") => ArchiveScope::PinWorkspace,
        _ => ArchiveScope::Full,
    };
    let include_sensitive = parts.next() == Some("1");
    let path = parts.next().unwrap_or("");
    (scope, include_sensitive, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifier_keys_are_rejected_even_with_modifiers_held() {
        let ctrl = ModifiersState::CONTROL | ModifiersState::ALT;
        assert!(recorded_shortcut(KeyCode::ShiftLeft, ctrl).is_none());
        assert!(recorded_shortcut(KeyCode::SuperLeft, ctrl).is_none());
        assert!(recorded_shortcut(KeyCode::AltRight, ctrl).is_none());
    }

    #[test]
    fn internal_conflicts_detect_normalized_duplicates() {
        let warnings = detect_internal_conflicts("Ctrl+Alt+K", "Ctrl+2", "Alt+Control+KeyK");
        assert!(!warnings[0].is_empty());
        assert!(warnings[1].is_empty());
        assert!(!warnings[2].is_empty());
    }

    #[test]
    fn parse_export_payload_handles_structured_and_plain_paths() {
        assert_eq!(
            parse_export_payload("clippy-export:favorites|1|/tmp/fav.clippy.zip"),
            (ArchiveScope::Favorites, true, "/tmp/fav.clippy.zip")
        );
        assert_eq!(
            parse_export_payload("clippy-export:pin_workspace|0|/tmp/pin.clippy.zip"),
            (ArchiveScope::PinWorkspace, false, "/tmp/pin.clippy.zip")
        );
        assert_eq!(
            parse_export_payload("/tmp/plain.clippy.zip"),
            (ArchiveScope::Full, false, "/tmp/plain.clippy.zip")
        );
    }
}
