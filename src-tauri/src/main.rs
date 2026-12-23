//! Mouse Workbench 的 Tauri 窗口和本地配置 IPC。

mod app_bundle;
mod app_switch;
mod bindings;
mod devices;
mod hidpp;
mod hires_profiles;
mod input_lease;
mod launch_action;
mod login;
mod logitech_battery;
mod logitech_controls;
mod logitech_keyboard;
mod logitech_link;
mod logitech_profiles;
mod logitech_rate;
mod logitech_wheel;
mod mic_mute;
mod physical_keys;
mod platform;
mod pointer;
mod report_rate;
mod settings;
mod startup_config;
mod status_popup;
mod thumb_rules;
mod wheel;
mod window_raise;
mod workspace_events;

use platform::Engine;
use serde::Serialize;
use settings::Preferences;
use std::{
    path::PathBuf,
    sync::{atomic::Ordering, Arc, Mutex},
    thread,
    time::Duration,
};
use tauri::{
    image::Image,
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
    Manager, State,
};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

/// 本地配置与输入引擎的受控入口。
struct Store {
    engine: Arc<Engine>,
    hires: hires_profiles::Controller,
    path: Option<PathBuf>,
    update: Mutex<()>,
    load_error: Mutex<Option<String>>,
}

/// 界面状态；不包含按键输入、窗口标题或系统日志。
#[derive(Serialize)]
struct Status {
    trusted: bool,
    input_monitoring: bool,
    enabled: bool,
    running: bool,
    bundle: String,
    temporary_config: bool,
    error: Option<String>,
}

/// 返回经过校验的当前设置。
#[tauri::command]
fn preferences(store: State<'_, Store>) -> Result<Preferences, String> {
    store
        .engine
        .prefs
        .read()
        .map(|v| v.clone())
        .map_err(|_| "Preferences unavailable".to_owned())
}

/// 原子保存设置，再更新事件引擎快照。损坏文件不会被静默覆盖。
#[tauri::command]
fn save_preferences(
    app: tauri::AppHandle,
    store: State<'_, Store>,
    next: Preferences,
) -> Result<(), String> {
    apply_preferences(&app, &store, next, false)
}

/// 发布合法配置；文件保存失败时保留当前设置。
fn apply_preferences(
    app: &tauri::AppHandle,
    store: &Store,
    next: Preferences,
    reset_confirmed: bool,
) -> Result<(), String> {
    let _update = store
        .update
        .lock()
        .map_err(|_| "Save unavailable".to_owned())?;
    let mut load_error = store
        .load_error
        .lock()
        .map_err(|_| "Save unavailable".to_owned())?;
    settings::validate_change(
        &next,
        load_error.as_deref(),
        store.path.is_some(),
        reset_confirmed,
    )?;
    let mut prefs = store
        .engine
        .prefs
        .write()
        .map_err(|_| "Preferences unavailable".to_owned())?;
    let dock_changed = prefs.hide_dock_icon != next.hide_dock_icon;
    if dock_changed {
        app.set_dock_visibility(!next.hide_dock_icon)
            .map_err(|e| e.to_string())?;
    }
    if let Err(e) = store
        .path
        .as_deref()
        .map(|path| next.store(path))
        .transpose()
    {
        if dock_changed {
            let _ = app.set_dock_visibility(!prefs.hide_dock_icon);
        }
        return Err(e);
    }
    *prefs = next;
    *load_error = None;
    store.engine.epoch.fetch_add(1, Ordering::AcqRel);
    Ok(())
}

/// 经原生对话框确认后恢复本应用的配置，不撤销系统权限、重置设备或移除登录项。
#[tauri::command]
async fn reset_preferences(
    app: tauri::AppHandle,
    store: State<'_, Store>,
) -> Result<Option<Preferences>, String> {
    let chinese = preferences(store.clone())?.locale == "zh";
    let (title, message, yes, no) = match (chinese, store.path.is_none()) {
        (true, true) => ("恢复临时默认设置", "仅重置本窗口的临时配置；不会改写当前载入的 JSON 或日常配置。", "恢复临时默认", "取消"),
        (false, true) => ("Restore temporary defaults", "Only this session is reset. The input JSON and your usual preferences remain unchanged.", "Restore temporary defaults", "Cancel"),
        (true, false) => ("恢复默认设置", "将替换鼠标工作台的自定配置。不撤销 macOS 权限、不重置设备、不移除登录项。可先取消并导出配置。", "恢复默认", "取消"),
        (false, false) => ("Restore defaults", "Replace custom Mouse Workbench preferences. Does not revoke macOS permissions, factory-reset a device, or remove the login item. Cancel to export settings first.", "Restore defaults", "Cancel"),
    };
    let dialog = app.clone();
    let approved = tauri::async_runtime::spawn_blocking(move || {
        dialog
            .dialog()
            .message(message)
            .title(title)
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancelCustom(yes.into(), no.into()))
            .blocking_show()
    })
    .await
    .map_err(|e| e.to_string())?;
    if !approved {
        return Ok(None);
    }
    let defaults = Preferences::default();
    apply_preferences(&app, &store, defaults.clone(), true)?;
    Ok(Some(defaults))
}

/// 读取当前授权和启用状态，不请求系统权限。
#[tauri::command]
fn status(store: State<'_, Store>) -> Status {
    let engine = &store.engine;
    Status {
        trusted: platform::trusted(),
        input_monitoring: platform::can_listen(),
        enabled: engine.enabled.load(Ordering::Acquire),
        running: engine.running.load(Ordering::Acquire),
        bundle: engine
            .frontmost
            .read()
            .map(|v| v.bundle.clone())
            .unwrap_or_default(),
        temporary_config: store.path.is_none(),
        error: engine
            .error
            .lock()
            .ok()
            .and_then(|v| v.clone())
            .or_else(|| store.load_error.lock().ok().and_then(|e| e.clone())),
    }
}

/// 只有用户已在 macOS 设置授予辅助功能权限时，才能主动开启输入引擎。
#[tauri::command]
fn set_engine(store: State<'_, Store>, enabled: bool) -> Result<(), String> {
    change_engine(&store, enabled)
}

fn change_engine(store: &Store, enabled: bool) -> Result<(), String> {
    if enabled && !platform::trusted() {
        return Err("Enable Accessibility for Mouse Workbench in System Settings first".to_owned());
    }
    if enabled
        && store
            .load_error
            .lock()
            .map_or(true, |error| error.is_some())
    {
        return Err("Settings must be repaired before enabling the engine".to_owned());
    }
    if let Ok(mut error) = store.engine.error.lock() {
        *error = None;
    }
    store.engine.epoch.fetch_add(1, Ordering::AcqRel);
    store.engine.enabled.store(enabled, Ordering::Release);
    if !enabled {
        platform::stop_thumb_trial(&store.engine);
    }
    Ok(())
}

/// 读取系统登录项状态，不改变启动行为。
#[tauri::command]
async fn login_status() -> Result<login::State, String> {
    tauri::async_runtime::spawn_blocking(login::status)
        .await
        .map_err(|err| err.to_string())
}

/// 仅由设置页发出，返回注册结果而非本地假状态。
#[tauri::command]
async fn set_launch_at_login(enabled: bool) -> Result<login::State, String> {
    tauri::async_runtime::spawn_blocking(move || login::set(enabled))
        .await
        .map_err(|err| err.to_string())?
}

/// 响应用户点击，只打开辅助功能设置，不改变权限或引擎状态。
///
/// # Errors
/// 系统无法打开设置时将错误返回界面，用户可手动进入或重试。
#[tauri::command]
fn accessibility_settings() -> Result<(), &'static str> {
    platform::open_accessibility_settings()
}

/// 用户点击定位按钮时，请求访达选中正在运行的应用。
///
/// # Errors
/// 当前进程没有本地应用包时向界面返回启动提示。
#[tauri::command]
fn reveal_application() -> Result<(), &'static str> {
    platform::reveal_application()
}

/// 通过系统文件对话框读取配置；只有通过校验后才替换当前设置。
#[tauri::command]
async fn import_preferences(
    app: tauri::AppHandle,
    store: State<'_, Store>,
) -> Result<Option<Preferences>, String> {
    let picker = app.clone();
    let chosen = tauri::async_runtime::spawn_blocking(move || {
        picker
            .dialog()
            .file()
            .add_filter("JSON", &["json"])
            .blocking_pick_file()
    })
    .await
    .map_err(|e| e.to_string())?;
    let Some(file) = chosen else {
        return Ok(None);
    };
    let path = file.into_path().map_err(|e| e.to_string())?;
    let next = tauri::async_runtime::spawn_blocking(move || Preferences::load_external(&path))
        .await
        .map_err(|e| e.to_string())??;
    apply_preferences(&app, &store, next.clone(), false)?;
    Ok(Some(next))
}

/// 通过系统保存对话框导出当前配置，不读取用户指定目录中的其他文件。
#[tauri::command]
async fn export_preferences(
    app: tauri::AppHandle,
    store: State<'_, Store>,
) -> Result<bool, String> {
    let mut prefs = preferences(store)?;
    prefs.clear_external_actions();
    let chosen = tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_file_name("mouse-workbench.json")
            .add_filter("JSON", &["json"])
            .blocking_save_file()
    })
    .await
    .map_err(|e| e.to_string())?;
    let Some(file) = chosen else {
        return Ok(false);
    };
    let path = file.into_path().map_err(|e| e.to_string())?;
    prefs.store(&path)?;
    Ok(true)
}

/// 原生对话框选中文件或应用，只传给本地设置页，不打开它。
#[tauri::command]
async fn choose_launch_item(app: tauri::AppHandle) -> Result<Option<String>, String> {
    let chosen =
        tauri::async_runtime::spawn_blocking(move || app.dialog().file().blocking_pick_file())
            .await
            .map_err(|e| e.to_string())?;
    let Some(file) = chosen else {
        return Ok(None);
    };
    let path = file.into_path().map_err(|e| e.to_string())?;
    Ok(path.to_str().map(str::to_owned))
}

/// 读出标准鼠标和键盘的公开描述。
#[tauri::command]
async fn list_devices() -> Result<Vec<devices::Device>, String> {
    tauri::async_runtime::spawn_blocking(devices::scan)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn logitech_adapters() -> Result<logitech_link::Inventory, String> {
    tauri::async_runtime::spawn_blocking(logitech_link::scan)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn logitech_features(device_id: String) -> Result<Vec<hidpp::Feature>, String> {
    let id = parse_device_id(&device_id)?;
    tauri::async_runtime::spawn_blocking(move || logitech_link::probe(id))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn logitech_controls(
    device_id: String,
    change: Option<logitech_controls::Change>,
) -> Result<logitech_controls::Controls, String> {
    let id = parse_device_id(&device_id)?;
    tauri::async_runtime::spawn_blocking(move || logitech_link::controls(id, change))
        .await
        .map_err(|e| e.to_string())?
}

/// 只采样用户选中的设备，要求拇指轮本来就在独立报告模式。
/// 用户点击恢复时，才让所选设备停止发送独立拇指轮报告。
#[tauri::command]
async fn logitech_thumb_standard(device_id: String) -> Result<logitech_wheel::Thumb, String> {
    let id = parse_device_id(&device_id)?;
    tauri::async_runtime::spawn_blocking(move || logitech_link::thumb_standard(id))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn logitech_sample_thumb(device_id: String) -> Result<logitech_link::ThumbSample, String> {
    let id = parse_device_id(&device_id)?;
    tauri::async_runtime::spawn_blocking(move || logitech_link::sample_thumb(id))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn logitech_battery(device_id: String) -> Result<logitech_battery::Battery, String> {
    let id = parse_device_id(&device_id)?;
    tauri::async_runtime::spawn_blocking(move || logitech_link::battery(id))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn logitech_report_rate(
    device_id: String,
    target: Option<u16>,
) -> Result<logitech_rate::Rate, String> {
    let id = parse_device_id(&device_id)?;
    tauri::async_runtime::spawn_blocking(move || logitech_link::rate(id, target))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn logitech_dpi(device_id: String, target: Option<u16>) -> Result<hidpp::Dpi, String> {
    let id = parse_device_id(&device_id)?;
    tauri::async_runtime::spawn_blocking(move || logitech_link::dpi(id, target))
        .await
        .map_err(|e| e.to_string())?
}

/// 查询扩展 DPI；仅明确传入受支持目标时写并回读，未选档位不更改。
#[tauri::command]
async fn logitech_extended_dpi(
    device_id: String,
    desired: Option<hidpp::ExtendedDpiChange>,
) -> Result<hidpp::ExtendedDpi, String> {
    let id = parse_device_id(&device_id)?;
    tauri::async_runtime::spawn_blocking(move || logitech_link::extended_dpi(id, desired))
        .await
        .map_err(|e| e.to_string())?
}

/// 明确选定本次运行的手势目标；选择动作仅验证支持，不写设备。
#[tauri::command]
async fn select_ratchet_device(
    store: State<'_, Store>,
    device_id: Option<String>,
) -> Result<(), String> {
    let id = device_id
        .as_deref()
        .map(parse_device_id)
        .transpose()?
        .unwrap_or(0);
    if id != 0 {
        tauri::async_runtime::spawn_blocking(move || logitech_link::smartshift(id, None))
            .await
            .map_err(|err| err.to_string())??;
    }
    store.engine.ratchet_device.store(id, Ordering::Release);
    store.engine.epoch.fetch_add(1, Ordering::AcqRel);
    Ok(())
}

#[tauri::command]
fn ratchet_device(store: State<'_, Store>) -> Option<String> {
    let id = store.engine.ratchet_device.load(Ordering::Acquire);
    (id != 0).then(|| id.to_string())
}

#[tauri::command]
async fn logitech_smartshift(
    device_id: String,
    change: Option<logitech_wheel::SmartChange>,
) -> Result<logitech_wheel::SmartShift, String> {
    let id = parse_device_id(&device_id)?;
    tauri::async_runtime::spawn_blocking(move || logitech_link::smartshift(id, change))
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command]
async fn logitech_hires(
    store: State<'_, Store>,
    device_id: String,
    target: Option<bool>,
) -> Result<logitech_wheel::HiRes, String> {
    let id = parse_device_id(&device_id)?;
    if target.is_some() && store.hires.controls(id) {
        return Err(
            "Turn off app-specific wheel control before changing this mouse manually".into(),
        );
    }
    tauri::async_runtime::spawn_blocking(move || logitech_link::hi_res(id, target))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn app_hires_status(store: State<'_, Store>) -> hires_profiles::Status {
    store.hires.status()
}

#[tauri::command]
fn select_app_hires_device(
    store: State<'_, Store>,
    device_id: Option<String>,
) -> Result<(), String> {
    let id = device_id.as_deref().map(parse_device_id).transpose()?;
    if id == Some(0) {
        return Err("Invalid HID interface".into());
    }
    store.hires.choose(id);
    Ok(())
}

#[tauri::command]
async fn logitech_keyboard_setting(
    device_id: String,
    control: logitech_keyboard::Control,
    target: Option<u8>,
) -> Result<logitech_keyboard::Reading, String> {
    let id = parse_device_id(&device_id)?;
    tauri::async_runtime::spawn_blocking(move || logitech_link::keyboard(id, control, target))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn logitech_thumb(
    device_id: String,
    invert: Option<bool>,
) -> Result<logitech_wheel::Thumb, String> {
    let id = parse_device_id(&device_id)?;
    tauri::async_runtime::spawn_blocking(move || logitech_link::thumb(id, invert))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn logitech_profile_slots(
    device_id: String,
    target: Option<u16>,
    mode: Option<bool>,
) -> Result<logitech_profiles::Status, String> {
    let id = parse_device_id(&device_id)?;
    tauri::async_runtime::spawn_blocking(move || logitech_link::profiles(id, target, mode))
        .await
        .map_err(|e| e.to_string())?
}

/// 仅在用户显式选中鼠标后测量报告，不记录按键和位移。
#[tauri::command]
async fn measure_mouse(device_id: String) -> Result<report_rate::Reading, String> {
    let id = device_id
        .parse::<u64>()
        .map_err(|_| "Invalid mouse identifier".to_owned())?;
    tauri::async_runtime::spawn_blocking(move || report_rate::measure(id))
        .await
        .map_err(|e| e.to_string())?
}

/// 把同一设备的读写串行化在主线程，确保原值与事件服务连接一起保存。
async fn on_main<T: Send + 'static>(
    app: tauri::AppHandle,
    op: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        let _ = tx.send(op());
    })
    .map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(5)))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?
}

fn parse_device_id(raw: &str) -> Result<u64, String> {
    raw.parse::<u64>()
        .map_err(|_| "Invalid mouse identifier".to_owned())
}

#[tauri::command]
async fn physical_key_status(
    app: tauri::AppHandle,
    device_id: String,
) -> Result<physical_keys::Status, String> {
    let id = parse_device_id(&device_id)?;
    on_main(app, move || Ok(physical_keys::status(id))).await
}

#[tauri::command]
async fn apply_physical_keys(
    app: tauri::AppHandle,
    device_id: String,
    rows: Vec<physical_keys::Mapping>,
) -> Result<physical_keys::Status, String> {
    let id = parse_device_id(&device_id)?;
    on_main(app, move || physical_keys::apply(id, &rows)).await
}

#[tauri::command]
async fn reset_physical_keys(
    app: tauri::AppHandle,
    device_id: String,
) -> Result<physical_keys::Status, String> {
    let id = parse_device_id(&device_id)?;
    on_main(app, move || {
        physical_keys::reset(id)?;
        Ok(physical_keys::status(id))
    })
    .await
}

/// 读取指定设备的指针能力，不创建覆盖设置。
#[tauri::command]
async fn pointer_status(
    app: tauri::AppHandle,
    device_id: String,
) -> Result<pointer::Availability, String> {
    let id = parse_device_id(&device_id)?;
    on_main(app, move || Ok(pointer::status(id))).await
}

/// 仅为用户选中的鼠标应用实时指针调节。
#[tauri::command]
async fn set_pointer(
    app: tauri::AppHandle,
    device_id: String,
    factor: f64,
    no_acceleration: Option<bool>,
) -> Result<pointer::Availability, String> {
    let id = parse_device_id(&device_id)?;
    on_main(app, move || pointer::apply(id, factor, no_acceleration)).await
}

/// 只应用户选择启动组合速度会话，不自动改现有设备。
#[tauri::command]
async fn pointer_mods(
    app: tauri::AppHandle,
    device_id: String,
    mods: Option<u64>,
    factor: Option<f64>,
) -> Result<pointer::ChordState, String> {
    let id = parse_device_id(&device_id)?;
    on_main(app, move || {
        match (mods, factor) {
            (Some(mods), Some(factor)) => pointer::arm_speed_chord(id, mods, factor)?,
            (None, None) if pointer::speed_chord_device().as_deref() == Some(&device_id) => {
                pointer::stop_speed_chord()?
            }
            (None, None) => (),
            _ => return Err("Invalid modifier speed request".into()),
        }
        Ok(pointer::speed_chord_state())
    })
    .await
}

#[tauri::command]
async fn pointer_mods_status(app: tauri::AppHandle) -> Result<pointer::ChordState, String> {
    on_main(app, || Ok(pointer::speed_chord_state())).await
}

/// 清除当前设备由本应用建立的指针覆盖。
#[tauri::command]
async fn reset_pointer(
    app: tauri::AppHandle,
    device_id: String,
) -> Result<pointer::Availability, String> {
    let id = parse_device_id(&device_id)?;
    on_main(app, move || {
        pointer::reset(id)?;
        Ok(pointer::status(id))
    })
    .await
}

/// 系统对话框只允许明确选择应用，读取其 Bundle ID 而不启动应用。
#[tauri::command]
async fn choose_exception_app(app: tauri::AppHandle) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(pick) = app
            .dialog()
            .file()
            .add_filter("macOS Application", &["app"])
            .blocking_pick_file()
        else {
            return Ok(None);
        };
        let path = pick.into_path().map_err(|e| e.to_string())?;
        app_bundle::identifier(&path).map(Some)
    })
    .await
    .map_err(|err| err.to_string())?
}

/// 在主线程枚举运行中的应用，不读取窗口标题或应用文件。
#[tauri::command]
async fn list_apps(app: tauri::AppHandle) -> Result<Vec<(String, String)>, String> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        let _ = tx.send(platform::running_apps());
    })
    .map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(3)))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

/// 使用纯规则预览离散轮效果；既不生成硬件事件也不需要授权。
#[tauri::command]
fn preview_wheel(
    store: State<'_, Store>,
    bundle: String,
    x: i32,
    y: i32,
    mods: u64,
) -> Result<wheel::Preview, String> {
    let prefs = store
        .engine
        .prefs
        .read()
        .map_err(|_| "Preferences unavailable".to_owned())?;
    wheel::preview_profile(&prefs, &bundle, x, y, mods)
}

/// 最多 20 秒，将已处于专用报告模式的选定设备连入应用规则。
#[tauri::command]
async fn start_thumb_trial(
    store: State<'_, Store>,
    device_id: String,
) -> Result<platform::ThumbTrialReport, String> {
    let id = parse_device_id(&device_id)?;
    let engine = Arc::clone(&store.engine);
    tauri::async_runtime::spawn_blocking(move || platform::trial_thumb(&engine, id))
        .await
        .map_err(|e| e.to_string())?
}

/// 用户可随时停止专用拇指轮动作试用。
#[tauri::command]
fn stop_thumb_trial(store: State<'_, Store>) {
    platform::stop_thumb_trial(&store.engine);
}

/// 用应用的有效规则预览专用轮位移；普通滚轮事件不受影响。
#[tauri::command]
fn preview_thumb(
    store: State<'_, Store>,
    bundle: String,
    delta: i16,
) -> Result<thumb_rules::Plan, String> {
    let prefs = store
        .engine
        .prefs
        .read()
        .map_err(|_| "Preferences unavailable".to_owned())?;
    if !bundle.is_empty() && !prefs.profiles.contains_key(&bundle) {
        return Err("Application profile was not found".into());
    }
    let active = prefs.active(&bundle);
    thumb_rules::plan(&active.wheel.thumb, active.bypass_scroll, delta)
}

/// 托盘菜单和 Finder 重新打开均恢复设置窗。
fn show_settings(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// 启动应用并在主线程刷新前台 Bundle ID；辅助功能未获授权时窗口仍可使用。
///
/// # Errors
/// Tauri 构建失败时向进程入口返回错误。
fn main() -> tauri::Result<()> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if args.first().is_some_and(|flag| flag == "--wheel-preview") {
        match startup_config::wheel_preview(&args[1..])
            .and_then(|preview| serde_json::to_string(&preview).map_err(|err| err.to_string()))
        {
            Ok(output) => println!("{output}"),
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(2);
            }
        }
        return Ok(());
    }
    if args.first().is_some_and(|flag| flag == "--self-check") {
        let temporary_config = match startup_config::inspect(&args[1..]) {
            Ok(value) => value,
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(2);
            }
        };
        // 验收检查与正常启动分开：不启动 UI、事件 tap、麦克风或硬件控制。
        let check = serde_json::json!({
            "application": "Mouse Workbench",
            "version": env!("CARGO_PKG_VERSION"),
            "arch": std::env::consts::ARCH,
            "accessibility": platform::trusted(),
            "input_monitoring": platform::can_listen(),
            "generic_hid_count": devices::scan().map(|items| items.len()).ok(),
            "input_engine_started": false,
            "temporary_config_checked": temporary_config
        });
        println!("{check}");
        return Ok(());
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        // 启动时用捕获的 args 加载配置，向 app 注册状态和托盘；初始化失败时向 Tauri 返回错误。
        .setup(move |app| {
            let config_dir = app.path().app_config_dir()?;
            let path = config_dir.join("preferences.json");
            let (prefs, path, error) = match startup_config::requested(args) {
                Ok(Some(external)) => match Preferences::load_external(&external) {
                    Ok(v) => (v, None, None),
                    Err(e) => (
                        Preferences::default(),
                        None,
                        Some(format!("Startup config: {e}")),
                    ),
                },
                Ok(None) => match Preferences::load(&path) {
                    Ok(v) => (v, Some(path), None),
                    Err(e) => (Preferences::default(), Some(path), Some(e)),
                },
                Err(e) => (Preferences::default(), None, Some(e)),
            };
            let hide_dock = prefs.hide_dock_icon;
            let zh = prefs.locale == "zh";
            let engine = Engine::start(prefs, config_dir.join("input-engine.lock"));
            app.manage(Store {
                hires: hires_profiles::Controller::start(Arc::clone(&engine)),
                engine: Arc::clone(&engine),
                path,
                update: Mutex::new(()),
                load_error: Mutex::new(error),
            });
            let show = MenuItem::with_id(
                app,
                "show",
                if zh { "打开设置" } else { "Open settings" },
                true,
                None::<&str>,
            )?;
            let pause = MenuItem::with_id(
                app,
                "pause",
                if zh {
                    "暂停／恢复输入引擎"
                } else {
                    "Pause / resume input engine"
                },
                true,
                None::<&str>,
            )?;
            let quit = MenuItem::with_id(
                app,
                "quit",
                if zh {
                    "退出 Mouse Workbench"
                } else {
                    "Quit Mouse Workbench"
                },
                true,
                None::<&str>,
            )?;
            let menu = Menu::with_items(app, &[&show, &pause, &quit])?;
            // macOS 按模板的透明度绘制鼠标轮廓，颜色跟随菜单栏背景。
            TrayIconBuilder::with_id("workbench")
                .icon_templated(Image::from_bytes(include_bytes!("../icons/tray.png"))?)
                .tooltip("Mouse Workbench")
                .menu(&menu)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "show" => show_settings(app),
                    "pause" => {
                        if let Some(s) = app.try_state::<Store>() {
                            let next = !s.engine.enabled.load(Ordering::Acquire);
                            if let Err(message) = change_engine(&s, next) {
                                if let Ok(mut error) = s.engine.error.lock() {
                                    *error = Some(message);
                                }
                                show_settings(app);
                            }
                        }
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .build(app)?;
            // 托盘创建成功后才隐藏 Dock，始终保留回到设置的入口。
            if hide_dock {
                app.set_dock_visibility(false);
            }
            let pointer_handle = app.handle().clone();
            let pointer_engine = Arc::clone(&engine);
            thread::spawn(move || {
                let enqueued = Arc::new(std::sync::atomic::AtomicBool::new(false));
                loop {
                    if !pointer::WATCH_SPEED_MODS.load(Ordering::Acquire) {
                        thread::sleep(Duration::from_millis(150));
                        continue;
                    }
                    if !enqueued.swap(true, Ordering::AcqRel) {
                        let pending = Arc::clone(&enqueued);
                        let engine = Arc::clone(&pointer_engine);
                        if pointer_handle
                            .run_on_main_thread(move || {
                                if pointer::WATCH_SPEED_MODS.load(Ordering::Acquire) {
                                    pointer::tick_speed_chord(
                                        platform::physical_mods(),
                                        engine.enabled.load(Ordering::Acquire)
                                            && engine.running.load(Ordering::Acquire)
                                            && platform::trusted(),
                                    );
                                }
                                pending.store(false, Ordering::Release);
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    thread::sleep(Duration::from_millis(24));
                }
            });
            workspace_events::install(Arc::clone(&engine));
            let handle = app.handle().clone();
            thread::spawn(move || loop {
                let engine = Arc::clone(&engine);
                let popup = handle.clone();
                if handle
                    .run_on_main_thread(move || {
                        let (show_caps, zh) = engine
                            .prefs
                            .read()
                            .map_or((false, true), |p| (p.show_caps_popup, p.locale == "zh"));
                        let active = engine.running.load(Ordering::Acquire)
                            && engine.enabled.load(Ordering::Acquire);
                        let mic = match engine.mic_notice.swap(0, Ordering::AcqRel) {
                            1 => Some(false),
                            2 => Some(true),
                            _ => None,
                        };
                        status_popup::tick(
                            &popup,
                            (show_caps && active).then(platform::caps_locked),
                            mic,
                            active,
                            zh,
                        );
                        if workspace_events::needs_fallback() {
                            workspace_events::refresh_frontmost(&engine);
                        }
                    })
                    .is_err()
                {
                    break;
                }
                thread::sleep(Duration::from_millis(250));
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "main" {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    let hide = window
                        .try_state::<Store>()
                        .is_some_and(|s| s.engine.prefs.read().is_ok_and(|p| p.hide_dock_icon));
                    if hide && window.hide().is_ok() {
                        api.prevent_close();
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            preferences,
            save_preferences,
            reset_preferences,
            status,
            set_engine,
            login_status,
            set_launch_at_login,
            accessibility_settings,
            reveal_application,
            preview_wheel,
            preview_thumb,
            start_thumb_trial,
            stop_thumb_trial,
            list_devices,
            logitech_adapters,
            logitech_features,
            logitech_dpi,
            logitech_extended_dpi,
            logitech_battery,
            logitech_controls,
            logitech_report_rate,
            logitech_smartshift,
            select_ratchet_device,
            ratchet_device,
            logitech_thumb,
            logitech_sample_thumb,
            logitech_thumb_standard,
            logitech_profile_slots,
            logitech_keyboard_setting,
            logitech_hires,
            app_hires_status,
            select_app_hires_device,
            measure_mouse,
            pointer_status,
            physical_key_status,
            apply_physical_keys,
            reset_physical_keys,
            set_pointer,
            reset_pointer,
            pointer_mods,
            pointer_mods_status,
            list_apps,
            choose_exception_app,
            import_preferences,
            choose_launch_item,
            export_preferences
        ])
        .build(tauri::generate_context!())?
        .run(|app, event| {
            if matches!(
                event,
                tauri::RunEvent::Reopen {
                    has_visible_windows: false,
                    ..
                }
            ) {
                show_settings(app);
            }
            if matches!(
                event,
                tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit
            ) {
                workspace_events::uninstall();
                pointer::reset_all();
                physical_keys::reset_all();
                if let Some(store) = app.try_state::<Store>() {
                    platform::stop_thumb_trial(&store.engine);
                    store.hires.shutdown();
                }
            }
        });
    Ok(())
}
