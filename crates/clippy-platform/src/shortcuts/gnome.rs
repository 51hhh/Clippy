use super::{
    wayland::trigger, Action, Activation, Bindings, Dispatch, PlatformIdentity, Report, Status,
};
use crate::{
    gnome_extension::{self, CaptureShortcuts},
    gnome_settings::run as gsettings,
};
use anyhow::{bail, ensure, Result};
use global_hotkey::hotkey::HotKey;
use std::{future::Future, sync::Arc, time::Duration};
use tokio::sync::{mpsc, oneshot};
use zbus::Connection;

const SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys";
const LIST: &str = "custom-keybindings";
const PREFIX: &str = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/";
const MEDIA_KEYS: &str = "org.gnome.SettingsDaemon.MediaKeys";
const SYSTEM_SCHEMAS: [&str; 5] = [
    SCHEMA,
    "org.gnome.desktop.wm.keybindings",
    "org.gnome.mutter.keybindings",
    "org.gnome.mutter.wayland.keybindings",
    "org.gnome.shell.keybindings",
];

pub(super) struct Update {
    pub bindings: Bindings,
    pub persist: Box<dyn FnOnce() -> Result<()> + Send>,
    pub completed: Box<dyn FnOnce(Result<()>) + Send>,
}

pub(super) enum Command {
    Update(Update),
    ShellHelperReady,
}

struct Endpoint {
    dispatch: Dispatch,
    service: String,
    commands: mpsc::Sender<Command>,
}

#[zbus::interface(name = "com.clippy.app")]
impl Endpoint {
    fn toggle(&self) {
        (self.dispatch)(Activation::Open);
    }

    fn pin_current(&self) {
        (self.dispatch)(Activation::Pin);
    }

    // 保留旧版 v0.2 写入的 Pin 方法名兼容，避免已保存槽位升级前失效。
    fn pin(&self) {
        (self.dispatch)(Activation::Pin);
    }

    fn capture(&self) -> bool {
        (self.dispatch)(Activation::Capture(None));
        true
    }

    fn shell_helper_ready(&self) -> bool {
        self.commands.try_send(Command::ShellHelperReady).is_ok()
    }

    fn capture_from_shell(
        &self,
        token: &str,
        serial: u32,
        #[zbus(connection)] bus: &Connection,
    ) -> bool {
        if serial == 0 || !gnome_extension::capture_token_matches(token) {
            return false;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return false;
        };
        let bus = bus.clone();
        let service = self.service.clone();
        let token = token.to_owned();
        (self.dispatch)(Activation::Capture(Some(Box::new(move || {
            runtime.spawn(async move {
                if let Err(error) =
                    gnome_extension::finish_capture(&bus, &service, &token, serial).await
                {
                    eprintln!("GNOME screenshot handoff: {error}");
                }
            });
        }))));
        true
    }
}

async fn serve_endpoint(
    builder: zbus::connection::Builder<'_>,
    service: &str,
    dispatch: Dispatch,
    commands: mpsc::Sender<Command>,
) -> Result<Connection> {
    Ok(builder
        .method_timeout(Duration::from_millis(1200))
        .name(service)?
        .serve_at(
            "/com/clippy/app",
            Endpoint {
                dispatch,
                service: service.to_owned(),
                commands,
            },
        )?
        .build()
        .await?)
}

pub(super) async fn run(
    identity: PlatformIdentity,
    bindings: &[(Action, HotKey)],
    dispatch: &Dispatch,
    report: &Report,
    endpoint_commands: mpsc::Sender<Command>,
    mut commands: mpsc::Receiver<Command>,
    mut stop: oneshot::Receiver<()>,
) -> Result<()> {
    let service = format!("{}.Shortcuts", identity.application_id);
    let bus = serve_endpoint(
        zbus::connection::Builder::session()?,
        &service,
        Arc::clone(dispatch),
        endpoint_commands,
    )
    .await?;
    let namespace = identity.shortcut_namespace.replace('.', "-");
    let requested = |binding: (Action, HotKey)| Requested::new(binding, &service, &namespace);
    let mut targets = Vec::new();
    let mut startup_errors = Vec::new();
    for &binding in bindings {
        match requested(binding) {
            Ok(target) => targets.push(target),
            Err(error) => {
                let message = format!("{} shortcut: {error}", method(binding.0).1);
                eprintln!("Clippy GNOME shortcuts: {message}");
                startup_errors.push(message);
            }
        }
    }
    let mut has_capture = sync_startup_with(
        &targets,
        |batch| replace(batch, false, || Ok(())),
        |target, error| {
            let message = format!("{} shortcut: {error}", target.label);
            eprintln!("Clippy GNOME shortcuts: {message}");
            startup_errors.push(message);
        },
    );
    if has_capture {
        if let Some(message) = claim_current(&bus, &service).await {
            eprintln!("Clippy GNOME shortcuts: {message}");
            startup_errors.push(message);
        }
    }
    if !startup_errors.is_empty() {
        report(Status::Message(startup_errors.join("; ")));
    }
    let mut last_ready_claim: Option<std::time::Instant> = None;
    const SHELL_HELPER_READY_THROTTLE: Duration = Duration::from_millis(500);
    loop {
        let command = tokio::select! {
            _ = &mut stop => break,
            command = commands.recv() => match command {
                Some(command) => command,
                None => break,
            },
        };
        match command {
            Command::Update(update) => {
                let result = async {
                    let proxy = zbus::fdo::DBusProxy::new(&bus).await?;
                    ensure!(
                        proxy.name_has_owner(MEDIA_KEYS.try_into()?).await?,
                        "GNOME media keys service is unavailable"
                    );
                    let targets = update
                        .bindings
                        .0
                        .map(requested)
                        .into_iter()
                        .collect::<Result<Vec<_>>>()?;
                    let helper = CaptureShortcuts::detect(&bus, &service).await?;
                    save_bindings(&targets, helper.as_ref(), has_capture, update.persist).await
                }
                .await;
                has_capture |= result.is_ok();
                (update.completed)(result);
            }
            Command::ShellHelperReady if has_capture => {
                let now = std::time::Instant::now();
                if last_ready_claim.is_some_and(|previous| {
                    now.saturating_duration_since(previous) < SHELL_HELPER_READY_THROTTLE
                }) {
                    continue;
                }
                last_ready_claim = Some(now);
                if let Some(message) = claim_current(&bus, &service).await {
                    eprintln!("Clippy GNOME shortcuts: {message}");
                    report(Status::Message(message));
                }
            }
            Command::ShellHelperReady => {}
        }
    }
    if has_capture {
        if let Some(helper) = CaptureShortcuts::detect(&bus, &service).await? {
            helper.release().await?;
        }
    }
    Ok(())
}

async fn claim_current(bus: &Connection, service: &str) -> Option<String> {
    let result = async {
        if let Some(helper) = CaptureShortcuts::detect(bus, service).await? {
            helper.claim().await?;
        }
        Ok::<(), anyhow::Error>(())
    }
    .await;
    result
        .err()
        .map(|error| format!("Screenshot shortcut: {error}"))
}

async fn save_bindings(
    targets: &[Requested],
    helper: Option<&CaptureShortcuts<'_>>,
    had_capture: bool,
    persist: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let Some(helper) = helper else {
        return replace(targets, true, persist);
    };
    helper.release().await?;
    let result = replace_async(targets, true, || async {
        helper.claim().await?;
        if let Err(error) = persist() {
            // 先还原 helper 暂停的条目，再由原有事务恢复 dconf。
            if let Err(restore) = helper.release().await {
                bail!("{error}. Could not release the new GNOME shortcut: {restore}");
            }
            return Err(error);
        }
        Ok(())
    })
    .await;
    if let Err(error) = result {
        if had_capture {
            if let Err(restore) = helper.claim().await {
                bail!("{error}. Could not restore the GNOME Shell shortcut: {restore}");
            }
        }
        return Err(error);
    }
    Ok(())
}

fn method(action: Action) -> (&'static str, &'static str) {
    let dbus_method = match action {
        Action::Open => "Toggle",
        Action::Pin => "PinCurrent",
        Action::Capture => "Capture",
    };
    (dbus_method, action.label())
}

fn method_names(action: Action) -> &'static [&'static str] {
    match action {
        Action::Open => &["com.clippy.app.Toggle"],
        // 兼容旧版 v0.1 (`PinCurrent`) 与早期 v0.2 (`Pin`) 槽位，避免升级时冲突。
        Action::Pin => &["com.clippy.app.PinCurrent", "com.clippy.app.Pin"],
        Action::Capture => &["com.clippy.app.Capture"],
    }
}

fn command_matches_action(service: &str, action: Action, command: &str) -> bool {
    let tokens = command
        .trim()
        .trim_matches('\'')
        .split_whitespace()
        .collect::<Vec<_>>();
    let Some(first) = tokens.first() else {
        return false;
    };
    let is_dbus_send = *first == "dbus-send" || first.ends_with("/dbus-send");
    if !is_dbus_send {
        return false;
    }
    let dest_flag = format!("--dest={service}");
    let has_dest = tokens.contains(&dest_flag.as_str())
        || tokens
            .windows(2)
            .any(|pair| pair[0] == "--dest" && pair[1] == service);
    let has_path = tokens.contains(&"/com/clippy/app");
    let Some(last) = tokens.last() else {
        return false;
    };
    has_dest && has_path && method_names(action).contains(last)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Requested {
    action: Action,
    service: String,
    label: &'static str,
    command: String,
    binding: String,
    path: String,
}

impl Requested {
    fn new((action, key): (Action, HotKey), service: &str, namespace: &str) -> Result<Self> {
        let (method, label) = method(action);
        Ok(Self {
            action,
            service: service.to_owned(),
            label,
            command: format!(
                "'dbus-send --session --type=method_call --dest={service} /com/clippy/app com.clippy.app.{method}'"
            ),
            binding: format!("'{}'", trigger(key, true)?),
            path: format!("{PREFIX}{namespace}-{}/", method.to_ascii_lowercase()),
        })
    }

    fn matches_command(&self, command: &str) -> bool {
        command == self.command || command_matches_action(&self.service, self.action, command)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Slot {
    path: String,
    command: String,
    binding: String,
}

impl Slot {
    fn read(path: String) -> Result<Self> {
        let schema = slot_schema(&path);
        Ok(Self {
            path,
            command: gsettings(&["get", &schema, "command"])?,
            binding: gsettings(&["get", &schema, "binding"])?,
        })
    }
}

fn slot_schema(path: &str) -> String {
    format!("{SCHEMA}.custom-keybinding:{path}")
}

struct Change {
    schema: String,
    key: &'static str,
    before: String,
    after: String,
}

impl Change {
    fn stage(
        changes: &mut Vec<Self>,
        schema: &str,
        key: &'static str,
        before: String,
        after: String,
    ) {
        if before != after {
            changes.push(Self {
                schema: schema.into(),
                key,
                before,
                after,
            });
        }
    }

    fn replace(&self, from: &str, to: &str) -> Result<()> {
        let actual = gsettings(&["get", &self.schema, self.key])?;
        ensure!(
            actual == from,
            "GNOME shortcuts changed while saving. Try again."
        );
        gsettings(&["set", &self.schema, self.key, to])?;
        Ok(())
    }
}

fn has_capture_target(targets: &[Requested]) -> bool {
    targets
        .iter()
        .any(|target| target.action == Action::Capture)
}

fn sync_startup_with(
    targets: &[Requested],
    mut apply: impl FnMut(&[Requested]) -> Result<()>,
    mut report_error: impl FnMut(&Requested, anyhow::Error),
) -> bool {
    if targets.is_empty() {
        return false;
    }
    if apply(targets).is_ok() {
        return has_capture_target(targets);
    }
    if targets.len() > 1 {
        // 先尝试剔除单项冲突，保留其余动作的原子互换；全失败时再退化为单项注册。
        for skip in 0..targets.len() {
            let subset = targets
                .iter()
                .enumerate()
                .filter_map(|(i, target)| (i != skip).then_some(target.clone()))
                .collect::<Vec<_>>();
            if apply(&subset).is_ok() {
                let skipped = &targets[skip];
                let skipped_ok = match apply(std::slice::from_ref(skipped)) {
                    Ok(()) => true,
                    Err(error) => {
                        report_error(skipped, error);
                        false
                    }
                };
                return has_capture_target(&subset)
                    || (skipped_ok && skipped.action == Action::Capture);
            }
        }
    }
    let mut has_capture = false;
    for target in targets {
        match apply(std::slice::from_ref(target)) {
            Ok(()) => has_capture |= target.action == Action::Capture,
            Err(error) => report_error(target, error),
        }
    }
    has_capture
}

enum SlotPlanTarget {
    Existing(usize),
    Create(String),
}

struct ReplacePlan {
    assignments: Vec<(SlotPlanTarget, Option<(u8, String)>)>,
    duplicates: Vec<usize>,
    next_paths: Vec<String>,
    triggers: Vec<Option<(u8, String)>>,
}

fn plan_replace(paths: &[String], slots: &[Slot], targets: &[Requested]) -> Result<ReplacePlan> {
    let mut owners: Vec<Option<usize>> = Vec::with_capacity(targets.len());
    for target in targets {
        let exact = slots.iter().enumerate().rev().find_map(|(i, slot)| {
            (!owners.contains(&Some(i)) && slot.command == target.command).then_some(i)
        });
        let matched = exact.or_else(|| {
            slots.iter().enumerate().rev().find_map(|(i, slot)| {
                (!owners.contains(&Some(i)) && target.matches_command(&slot.command)).then_some(i)
            })
        });
        owners.push(matched);
    }
    let owned = owners.iter().flatten().copied().collect::<Vec<_>>();
    let duplicates = slots
        .iter()
        .enumerate()
        .filter_map(|(i, slot)| {
            (!owned.contains(&i)
                && targets
                    .iter()
                    .any(|target| target.matches_command(&slot.command)))
            .then_some(i)
        })
        .collect::<Vec<_>>();
    let triggers = targets
        .iter()
        .map(|target| normalize(&target.binding))
        .collect::<Vec<_>>();
    for (target, chord) in targets.iter().zip(&triggers) {
        if chord.is_some()
            && slots.iter().enumerate().any(|(i, slot)| {
                !owned.contains(&i)
                    && !duplicates.contains(&i)
                    && normalize(&slot.binding) == *chord
            })
        {
            bail!(
                "{} shortcut is already assigned in GNOME Settings",
                target.label
            );
        }
    }

    // 保留仍在使用的键，互换动作时只改媒体键服务分派的命令。
    let mut assigned = triggers
        .iter()
        .map(|chord| {
            owned
                .iter()
                .copied()
                .find(|&i| normalize(&slots[i].binding) == *chord)
        })
        .collect::<Vec<_>>();
    for i in 0..assigned.len() {
        if assigned[i].is_none() {
            assigned[i] = owners[i]
                .filter(|owner| !assigned.contains(&Some(*owner)))
                .or_else(|| {
                    owned
                        .iter()
                        .copied()
                        .find(|&owner| !assigned.contains(&Some(owner)))
                });
        }
    }

    let mut next_paths = paths
        .iter()
        .enumerate()
        .filter_map(|(i, path)| (!duplicates.contains(&i)).then_some(path.clone()))
        .collect::<Vec<_>>();
    let mut assignments = Vec::with_capacity(targets.len());
    for ((target, slot_index), chord) in targets.iter().zip(assigned).zip(triggers.iter().cloned())
    {
        if let Some(index) = slot_index {
            assignments.push((SlotPlanTarget::Existing(index), chord));
        } else {
            let base = target.path.trim_end_matches('/');
            let path = std::iter::once(target.path.clone())
                .chain(targets.iter().map(|other| other.path.clone()))
                .chain((1..=3).map(|n| format!("{base}-{n}/")))
                .find(|candidate| !next_paths.contains(candidate))
                .ok_or_else(|| anyhow::anyhow!("The Clippy shortcut slots are already in use"))?;
            next_paths.push(path.clone());
            assignments.push((SlotPlanTarget::Create(path), chord));
        }
    }

    Ok(ReplacePlan {
        assignments,
        duplicates,
        next_paths,
        triggers,
    })
}

fn format_entries(paths: &[String]) -> String {
    if paths.is_empty() {
        "@as []".to_owned()
    } else {
        format!("['{}']", paths.join("', '"))
    }
}

fn replace(
    targets: &[Requested],
    check_system: bool,
    persist: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let changes = stage_replace_changes(targets, check_system)?;
    let applied = apply_changes(&changes)?;
    finish_replace(&applied, persist())
}

async fn replace_async<F, Fut>(targets: &[Requested], check_system: bool, persist: F) -> Result<()>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<()>>,
{
    let changes = stage_replace_changes(targets, check_system)?;
    let applied = apply_changes(&changes)?;
    finish_replace(&applied, persist().await)
}

fn stage_replace_changes(targets: &[Requested], check_system: bool) -> Result<Vec<Change>> {
    let raw = gsettings(&["get", SCHEMA, LIST])?;
    let paths = parse_entries(&raw)?;
    let slots = paths
        .iter()
        .cloned()
        .map(Slot::read)
        .collect::<Result<Vec<_>>>()?;
    let plan = plan_replace(&paths, &slots, targets)?;
    if check_system {
        check_system_shortcuts(targets, &plan.triggers)?;
    }

    let mut changes = Vec::new();
    for index in plan.duplicates {
        let slot = &slots[index];
        if normalize(&slot.binding).is_some() {
            let schema = slot_schema(&slot.path);
            Change::stage(
                &mut changes,
                &schema,
                "binding",
                slot.binding.clone(),
                "''".to_owned(),
            );
        }
    }
    for (target, (assignment, chord)) in targets.iter().zip(plan.assignments) {
        match assignment {
            SlotPlanTarget::Existing(index) => {
                stage_slot(&mut changes, &slots[index], target, chord)?;
            }
            SlotPlanTarget::Create(path) => {
                let slot = Slot::read(path)?;
                stage_slot(&mut changes, &slot, target, chord)?;
            }
        }
    }
    if plan.next_paths != paths {
        Change::stage(
            &mut changes,
            SCHEMA,
            LIST,
            raw,
            format_entries(&plan.next_paths),
        );
    }

    Ok(changes)
}

fn apply_changes(changes: &[Change]) -> Result<Vec<&Change>> {
    let mut applied = Vec::new();
    for change in changes {
        if let Err(error) = change.replace(&change.before, &change.after) {
            return Err(rollback_changes(&applied, error));
        }
        applied.push(change);
    }
    Ok(applied)
}

fn finish_replace(applied: &[&Change], outcome: Result<()>) -> Result<()> {
    match outcome {
        Ok(()) => Ok(()),
        Err(error) => Err(rollback_changes(applied, error)),
    }
}

fn rollback_changes(applied: &[&Change], error: anyhow::Error) -> anyhow::Error {
    let failures = applied
        .iter()
        .rev()
        .filter_map(|change| {
            change
                .replace(&change.after, &change.before)
                .err()
                .map(|error| error.to_string())
        })
        .collect::<Vec<_>>();
    if failures.is_empty() {
        error
    } else {
        anyhow::anyhow!(
            "{error}. Could not restore GNOME shortcuts: {}",
            failures.join(", ")
        )
    }
}

fn stage_slot(
    changes: &mut Vec<Change>,
    slot: &Slot,
    target: &Requested,
    chord: Option<(u8, String)>,
) -> Result<()> {
    let schema = slot_schema(&slot.path);
    let expected_name = format!("'Clippy {}'", target.label);
    let current_name = gsettings(&["get", &schema, "name"])?;
    if current_name != expected_name {
        Change::stage(changes, &schema, "name", current_name, expected_name);
    }
    if slot.command != target.command {
        Change::stage(
            changes,
            &schema,
            "command",
            slot.command.clone(),
            target.command.clone(),
        );
    }
    if normalize(&slot.binding) != chord {
        Change::stage(
            changes,
            &schema,
            "binding",
            slot.binding.clone(),
            target.binding.clone(),
        );
    }
    Ok(())
}

pub(super) fn probe_system_conflicts() -> Vec<(String, String)> {
    let keys = [
        (
            "org.gnome.shell.keybindings",
            "show-screenshot-ui",
            "GNOME Screenshot",
        ),
        (
            "org.gnome.shell.keybindings",
            "screenshot",
            "GNOME Screenshot",
        ),
        (
            "org.gnome.shell.keybindings",
            "toggle-overview",
            "GNOME Overview",
        ),
        (
            "org.gnome.desktop.wm.keybindings",
            "switch-applications",
            "GNOME App Switcher",
        ),
    ];
    let mut bindings = Vec::new();
    for (schema, key, label) in keys {
        let Ok(raw) = gsettings(&["get", schema, key]) else {
            continue;
        };
        for accel in parse_gsettings_accel_list(&raw) {
            if let Some(normalized) = gtk_accel_to_portable(&accel) {
                if super::can_parse(&normalized) {
                    bindings.push((normalized, label.to_string()));
                }
            }
        }
    }
    bindings
}

fn parse_gsettings_accel_list(raw: &str) -> Vec<String> {
    let mut results = Vec::new();
    let mut rest = raw.trim();
    while let Some(start) = rest.find('\'') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('\'') else {
            break;
        };
        let item = after[..end].trim();
        if !item.is_empty() && item != "disabled" {
            results.push(item.to_string());
        }
        rest = &after[end + 1..];
    }
    results
}

fn gtk_accel_to_portable(accel: &str) -> Option<String> {
    let mut rest = accel.trim();
    let mut mods = Vec::new();
    while let Some(open) = rest.find('<') {
        let Some(close) = rest[open + 1..].find('>') else {
            break;
        };
        let tag = &rest[open + 1..open + 1 + close];
        match tag.to_ascii_lowercase().as_str() {
            "control" | "ctrl" | "primary" => mods.push("Ctrl"),
            "alt" | "mod1" => mods.push("Alt"),
            "shift" => mods.push("Shift"),
            "super" | "mod4" | "meta" => mods.push("Super"),
            _ => {}
        }
        rest = &rest[open + 1 + close + 1..];
    }
    let key = rest.trim();
    if key.is_empty() {
        return None;
    }
    let mapped_key = match key.to_ascii_lowercase().as_str() {
        "print" | "sys_req" => "PrintScreen".to_string(),
        "tab" | "iso_left_tab" => "Tab".to_string(),
        "return" => "Enter".to_string(),
        "space" => "Space".to_string(),
        _ if key.len() == 1 => key.to_ascii_uppercase(),
        _ => key.to_string(),
    };
    if mods.is_empty() {
        return Some(mapped_key);
    }
    mods.push(&mapped_key);
    Some(mods.join("+"))
}

fn check_system_shortcuts(targets: &[Requested], triggers: &[Option<(u8, String)>]) -> Result<()> {
    let schemas = gsettings(&["list-schemas"])?;
    for schema in SYSTEM_SCHEMAS
        .into_iter()
        .filter(|schema| schemas.lines().any(|line| line == *schema))
    {
        for line in gsettings(&["list-recursively", schema])?.lines() {
            let mut fields = line.splitn(3, ' ').skip(1);
            let (Some(key), Some(value)) = (fields.next(), fields.next()) else {
                continue;
            };
            for candidate in value.split('\'').skip(1).step_by(2).filter_map(normalize) {
                if let Some(index) = triggers
                    .iter()
                    .position(|trigger| trigger.as_ref() == Some(&candidate))
                {
                    bail!(
                        "{} shortcut is already assigned in GNOME ({key})",
                        targets[index].label
                    );
                }
            }
        }
    }
    Ok(())
}

fn normalize(raw: &str) -> Option<(u8, String)> {
    let mut key = raw.trim().trim_matches('\'');
    let mut modifiers = 0;
    while let Some(prefix) = key.strip_prefix('<') {
        let (modifier, rest) = prefix.split_once('>')?;
        modifiers |= match modifier.to_ascii_lowercase().as_str() {
            "primary" | "control" | "ctrl" => 1,
            "alt" | "mod1" => 2,
            "shift" => 4,
            "super" | "mod4" => 8,
            _ => return None,
        };
        key = rest;
    }
    if key.is_empty() || (modifiers == 0 && key.eq_ignore_ascii_case("disabled")) {
        return None;
    }
    Some((modifiers, key.to_ascii_lowercase()))
}

fn parse_entries(value: &str) -> Result<Vec<String>> {
    let list = value.strip_prefix("@as ").unwrap_or(value);
    let raw = list
        .strip_prefix('[')
        .and_then(|list| list.strip_suffix(']'))
        .ok_or_else(|| anyhow::anyhow!("invalid GNOME shortcut list"))?;
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    raw.split(',')
        .map(|part| {
            let entry = part
                .trim()
                .strip_prefix('\'')
                .and_then(|part| part.strip_suffix('\''))
                .filter(|entry| {
                    entry.starts_with('/')
                        && entry.ends_with('/')
                        && entry
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || b"/_-.".contains(&byte))
                })
                .ok_or_else(|| anyhow::anyhow!("invalid GNOME shortcut path"))?;
            Ok(entry.to_owned())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn requested_for(action: Action, key: &str) -> Requested {
        Requested::new(
            (action, key.parse().unwrap()),
            "com.clippy.app.Shortcuts",
            "com-clippy-app-shortcuts",
        )
        .unwrap()
    }

    #[test]
    fn gnome_paths_and_accelerator_aliases() {
        assert!(parse_entries("@as []").unwrap().is_empty());
        assert_eq!(
            parse_entries("['/org/user/custom0/']").unwrap(),
            ["/org/user/custom0/"]
        );
        assert!(parse_entries("['invalid']").is_err());
        assert_eq!(
            normalize("'<Shift><Primary>F8'"),
            normalize("<Control><Shift>f8")
        );
        assert_ne!(normalize("<Super>F8"), normalize("<Ctrl>F8"));
        assert!(normalize("<Primary>").is_none());
        assert!(normalize("'disabled'").is_none());
        assert_eq!(
            trigger("Ctrl+Shift+S".parse().unwrap(), true).unwrap(),
            "<Control><Shift>s"
        );
    }

    #[test]
    fn matches_and_reclaims_legacy_pin_current_and_alias_slots() {
        let service = "com.clippy.app.Shortcuts";
        assert!(command_matches_action(
            service,
            Action::Pin,
            "'dbus-send --session --type=method_call --dest=com.clippy.app.Shortcuts /com/clippy/app com.clippy.app.PinCurrent'"
        ));
        assert!(command_matches_action(
            service,
            Action::Pin,
            "'dbus-send --session --type=method_call --dest=com.clippy.app.Shortcuts /com/clippy/app com.clippy.app.Pin'"
        ));
        assert!(!command_matches_action(
            service,
            Action::Pin,
            "'dbus-send --session --type=method_call --dest=com.clippy.qa.slint.Shortcuts /com/clippy/app com.clippy.app.PinCurrent'"
        ));

        let paths = vec![
            format!("{PREFIX}custom0/"),
            format!("{PREFIX}custom1/"),
            format!("{PREFIX}custom2/"),
        ];
        let slots = vec![
            Slot {
                path: paths[0].clone(),
                command: "'dbus-send --session --type=method_call --dest=com.clippy.app.Shortcuts /com/clippy/app com.clippy.app.Toggle'".into(),
                binding: "'<Alt>v'".into(),
            },
            Slot {
                path: paths[1].clone(),
                command: "'dbus-send --session --type=method_call --dest=com.clippy.app.Shortcuts /com/clippy/app com.clippy.app.PinCurrent'".into(),
                binding: "'<Control>2'".into(),
            },
            Slot {
                path: paths[2].clone(),
                command: "'dbus-send --session --type=method_call --dest=com.clippy.app.Shortcuts /com/clippy/app com.clippy.app.Capture'".into(),
                binding: "'<Control>1'".into(),
            },
        ];
        let targets = vec![
            requested_for(Action::Open, "Alt+V"),
            requested_for(Action::Pin, "Ctrl+2"),
            requested_for(Action::Capture, "Ctrl+1"),
        ];

        let plan = plan_replace(&paths, &slots, &targets).unwrap();
        assert!(plan.duplicates.is_empty());
        assert_eq!(plan.next_paths, paths);
        assert!(matches!(plan.assignments[0].0, SlotPlanTarget::Existing(0)));
        assert!(matches!(plan.assignments[1].0, SlotPlanTarget::Existing(1)));
        assert!(matches!(plan.assignments[2].0, SlotPlanTarget::Existing(2)));
    }

    #[test]
    fn dedupes_legacy_and_v02_pin_slots_and_allows_atomic_swaps() {
        let paths = vec![
            format!("{PREFIX}custom0/"),
            format!("{PREFIX}custom1/"),
            format!("{PREFIX}com-clippy-app-shortcuts-pin/"),
            format!("{PREFIX}user0/"),
        ];
        let slots = vec![
            Slot {
                path: paths[0].clone(),
                command: "'dbus-send --session --type=method_call --dest=com.clippy.app.Shortcuts /com/clippy/app com.clippy.app.Toggle'".into(),
                binding: "'<Alt>v'".into(),
            },
            Slot {
                path: paths[1].clone(),
                command: "'dbus-send --session --type=method_call --dest=com.clippy.app.Shortcuts /com/clippy/app com.clippy.app.PinCurrent'".into(),
                binding: "'<Control>2'".into(),
            },
            Slot {
                path: paths[2].clone(),
                command: "'dbus-send --session --type=method_call --dest=com.clippy.app.Shortcuts /com/clippy/app com.clippy.app.Pin'".into(),
                binding: "'<Control>2'".into(),
            },
            Slot {
                path: paths[3].clone(),
                command: "'gnome-terminal'".into(),
                binding: "'<Control><Alt>t'".into(),
            },
        ];
        let swapped = vec![
            requested_for(Action::Open, "Ctrl+2"),
            requested_for(Action::Pin, "Alt+V"),
        ];
        let plan = plan_replace(&paths, &slots, &swapped).unwrap();
        assert_eq!(plan.duplicates, vec![2]);
        assert_eq!(
            plan.next_paths,
            vec![paths[0].clone(), paths[1].clone(), paths[3].clone()]
        );

        let conflicting = vec![requested_for(Action::Open, "Ctrl+Alt+T")];
        let err = plan_replace(&paths, &slots, &conflicting).err().unwrap();
        assert!(err
            .to_string()
            .contains("already assigned in GNOME Settings"));
    }

    #[test]
    fn startup_sync_preserves_swapped_pairs_when_another_action_conflicts() {
        let targets = vec![
            requested_for(Action::Open, "Ctrl+2"),
            requested_for(Action::Pin, "Alt+V"),
            requested_for(Action::Capture, "Ctrl+Alt+T"),
        ];
        let mut errors = Vec::new();
        let has_capture = sync_startup_with(
            &targets,
            |batch| {
                // 模拟 Open 与 Pin 需要同时在 batch 中才能互换，而 Capture 与用户快捷键冲突。
                if batch.iter().any(|target| target.action == Action::Capture) {
                    bail!("Screenshot shortcut is already assigned");
                }
                ensure!(
                    batch.iter().any(|target| target.action == Action::Open)
                        && batch.iter().any(|target| target.action == Action::Pin),
                    "swap requires batch"
                );
                Ok(())
            },
            |target, error| errors.push((target.action, error.to_string())),
        );
        assert!(!has_capture);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].0, Action::Capture);
    }

    #[test]
    fn startup_sync_reports_capture_if_retried_skipped_action_succeeds() {
        let targets = vec![
            requested_for(Action::Open, "Alt+V"),
            requested_for(Action::Pin, "Ctrl+2"),
            requested_for(Action::Capture, "Ctrl+1"),
        ];
        let mut errors = Vec::new();
        let mut calls = 0usize;
        let has_capture = sync_startup_with(
            &targets,
            |batch| {
                calls += 1;
                if batch.len() == 3 {
                    bail!("needs staged release before capture");
                }
                if batch.len() == 2 && has_capture_target(batch) {
                    bail!("capture needs open+pin applied first");
                }
                Ok(())
            },
            |target, error| errors.push((target.action, error.to_string())),
        );
        assert!(has_capture);
        assert!(errors.is_empty());
        assert!(calls >= 3);
    }

    fn activation_tag(activation: Activation) -> &'static str {
        match activation {
            Activation::Open => "open",
            Activation::OpenWithToken(_) => "open_token",
            Activation::Pin => "pin",
            Activation::Capture(_) => "capture",
        }
    }

    #[test]
    fn dbus_endpoint_exposes_and_dispatches_pin_current_and_legacy_pin() {
        use zbus::object_server::Interface;

        let events = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&events);
        let (commands, _rx) = mpsc::channel(1);
        let endpoint = Endpoint {
            dispatch: Arc::new(move |activation| {
                recorded.lock().unwrap().push(activation_tag(activation));
            }),
            service: "com.clippy.test.Shortcuts".into(),
            commands,
        };

        assert_eq!(Endpoint::name().as_str(), "com.clippy.app");
        let mut xml = String::new();
        endpoint.introspect_to_writer(&mut xml, 0);
        for expected in [
            r#"method name="Toggle""#,
            r#"method name="PinCurrent""#,
            r#"method name="Pin""#,
            r#"method name="Capture""#,
            r#"method name="ShellHelperReady""#,
            r#"method name="CaptureFromShell""#,
        ] {
            assert!(xml.contains(expected), "missing {expected} in {xml}");
        }

        endpoint.toggle();
        endpoint.pin_current();
        endpoint.pin();
        assert!(endpoint.capture());
        assert_eq!(
            *events.lock().unwrap(),
            vec!["open", "pin", "pin", "capture"]
        );
    }

    #[test]
    fn isolated_dbus_daemon_routes_toggle_pin_current_and_capture() {
        use std::io::{BufRead, BufReader, Read};
        use std::process::{Child, Command as ProcessCommand, Stdio};

        struct DaemonGuard(Child);
        impl Drop for DaemonGuard {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let conf_path = dir.path().join("dbus.conf");
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::fs::write(
            &conf_path,
            format!(
                "<!DOCTYPE busconfig PUBLIC \"-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN\"\n\
                 \"http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd\">\n\
                 <busconfig>\n\
                   <type>session</type>\n\
                   <listen>unix:abstract=clippy-dbus-test-{}-{unique}</listen>\n\
                   <policy context=\"default\">\n\
                     <allow send_destination=\"*\" eavesdrop=\"true\"/>\n\
                     <allow eavesdrop=\"true\"/>\n\
                     <allow own=\"*\"/>\n\
                     <allow user=\"*\"/>\n\
                   </policy>\n\
                 </busconfig>\n",
                std::process::id(),
            ),
        )
        .unwrap();

        let mut child = ProcessCommand::new("dbus-daemon")
            .args(["--nofork", "--print-address=1"])
            .arg(format!("--config-file={}", conf_path.display()))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn isolated dbus-daemon");
        let stdout = child.stdout.take().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        let _daemon = DaemonGuard(child);

        let mut address = String::new();
        BufReader::new(stdout).read_line(&mut address).unwrap();
        let address = address.trim();
        if !address.starts_with("unix:") {
            let mut err = String::new();
            let _ = stderr.read_to_string(&mut err);
            panic!("unexpected bus address: {address:?} (stderr: {err})");
        }

        let (tx, rx) = std::sync::mpsc::channel();
        let (commands, _rx) = mpsc::channel(1);
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (stop_tx, stop_rx) = oneshot::channel();
        let bus_address = address.to_owned();
        let endpoint_thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                let bus = serve_endpoint(
                    zbus::connection::Builder::address(bus_address.as_str()).unwrap(),
                    "com.clippy.qa.slint.Shortcuts",
                    Arc::new(move |activation| {
                        tx.send(activation_tag(activation)).unwrap();
                    }),
                    commands,
                )
                .await;
                let bus = match bus {
                    Ok(bus) => {
                        let _ = ready_tx.send(Ok(()));
                        bus
                    }
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                        return;
                    }
                };
                let _ = stop_rx.await;
                drop(bus);
            });
        });
        ready_rx.recv().unwrap().unwrap();

        for (method, expect_reply_true) in [
            ("com.clippy.app.Toggle", false),
            ("com.clippy.app.PinCurrent", false),
            ("com.clippy.app.Pin", false),
            ("com.clippy.app.Capture", true),
        ] {
            let output = ProcessCommand::new("dbus-send")
                .env("DBUS_SESSION_BUS_ADDRESS", address)
                .args([
                    "--session",
                    "--print-reply",
                    "--type=method_call",
                    "--dest=com.clippy.qa.slint.Shortcuts",
                    "/com/clippy/app",
                    method,
                ])
                .output()
                .expect("run dbus-send against isolated bus");
            assert!(
                output.status.success(),
                "{method} failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            if expect_reply_true {
                let stdout = String::from_utf8_lossy(&output.stdout);
                assert!(
                    stdout.contains("boolean true"),
                    "expected Capture reply true, got: {stdout}"
                );
            }
        }

        let received = (0..4)
            .map(|_| rx.recv_timeout(Duration::from_secs(2)).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(received, vec!["open", "pin", "pin", "capture"]);
        let _ = stop_tx.send(());
        endpoint_thread.join().unwrap();
    }

    #[test]
    fn reclaims_toggle_and_pin_alongside_qa_and_capture_slots() {
        let paths = vec![
            format!("{PREFIX}com-clippy-qa-slint-shortcuts-toggle/"),
            format!("{PREFIX}com-clippy-qa-slint-shortcuts-pincurrent/"),
            format!("{PREFIX}com-clippy-qa-slint-shortcuts-capture/"),
            format!("{PREFIX}com-clippy-app-shortcuts-capture/"),
        ];
        let slots = vec![
            Slot {
                path: paths[0].clone(),
                command: "'dbus-send --session --type=method_call --dest=com.clippy.qa.slint.Shortcuts /com/clippy/app com.clippy.app.Toggle'".into(),
                binding: "'<Control><Alt><Shift>j'".into(),
            },
            Slot {
                path: paths[1].clone(),
                command: "''".into(),
                binding: "''".into(),
            },
            Slot {
                path: paths[2].clone(),
                command: "'dbus-send --session --type=method_call --dest=com.clippy.qa.slint.Shortcuts /com/clippy/app com.clippy.app.Capture'".into(),
                binding: "'<Control><Alt><Shift>k'".into(),
            },
            Slot {
                path: paths[3].clone(),
                command: "'dbus-send --session --type=method_call --dest=com.clippy.app.Shortcuts /com/clippy/app com.clippy.app.Capture'".into(),
                binding: "'<Control>1'".into(),
            },
        ];
        let targets = vec![
            requested_for(Action::Open, "Alt+V"),
            requested_for(Action::Pin, "Ctrl+2"),
            requested_for(Action::Capture, "Ctrl+1"),
        ];
        let plan = plan_replace(&paths, &slots, &targets).unwrap();
        assert!(plan.duplicates.is_empty());
        assert_eq!(
            plan.next_paths,
            vec![
                paths[0].clone(),
                paths[1].clone(),
                paths[2].clone(),
                paths[3].clone(),
                format!("{PREFIX}com-clippy-app-shortcuts-toggle/"),
                format!("{PREFIX}com-clippy-app-shortcuts-pincurrent/"),
            ]
        );
    }

    #[test]
    fn gsettings_accelerators_normalize_to_portable_chords() {
        let raw = "['<Control><Shift>Print', '<Super>s']";
        let list = parse_gsettings_accel_list(raw);
        assert_eq!(
            gtk_accel_to_portable(&list[0]).as_deref(),
            Some("Ctrl+Shift+PrintScreen")
        );
        assert_eq!(gtk_accel_to_portable(&list[1]).as_deref(), Some("Super+S"));
    }
}
