//! 输入状态短暂提示，只消费系统锁定位和已回读的麦克风静音状态。

use std::{
    cell::RefCell,
    time::{Duration, Instant},
};
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

#[derive(Debug, Eq, PartialEq)]
enum Update {
    Quiet,
    Show(bool, bool),
    Hide,
}

#[derive(Default)]
struct Tracker {
    before: Option<bool>,
    hide_at: Option<Instant>,
}

impl Tracker {
    fn step(
        &mut self,
        state: Option<bool>,
        mic: Option<bool>,
        enabled: bool,
        now: Instant,
    ) -> Update {
        let prev = std::mem::replace(&mut self.before, if enabled { state } else { None });
        if !enabled {
            return if self.hide_at.take().is_some() {
                Update::Hide
            } else {
                Update::Quiet
            };
        }
        if let Some(muted) = mic {
            self.hide_at = Some(now + Duration::from_millis(900));
            return Update::Show(true, muted);
        }
        let previous = prev;
        if let (Some(old), Some(current)) = (previous, state) {
            if old != current {
                self.hide_at = Some(now + Duration::from_millis(900));
                return Update::Show(false, current);
            }
        }
        if self.hide_at.is_some_and(|end| now >= end) {
            self.hide_at = None;
            return Update::Hide;
        }
        Update::Quiet
    }
}

thread_local! { static TRACKER: RefCell<Tracker> = RefCell::new(Tracker::default()); }

pub(crate) fn tick(
    app: &tauri::AppHandle,
    state: Option<bool>,
    mic: Option<bool>,
    enabled: bool,
    zh: bool,
) {
    let update = TRACKER.with(|tracker| {
        tracker
            .borrow_mut()
            .step(state, mic, enabled, Instant::now())
    });
    match update {
        Update::Quiet => {}
        Update::Hide => {
            if let Some(w) = app.get_webview_window("input-indicator") {
                let _ = w.hide();
            }
        }
        Update::Show(mic, value) => {
            // 脚本参数只由布尔值构造，不插入输入内容。
            let script = format!(
                "window.mouseInputState = {{mic:{mic},value:{value},zh:{zh}}}; window.renderMouseInput?.();"
            );
            if let Some(w) = app.get_webview_window("input-indicator") {
                if w.eval(&script).is_ok() {
                    let _ = w.show();
                }
                return;
            }
            if let Ok(w) = WebviewWindowBuilder::new(
                app,
                "input-indicator",
                WebviewUrl::App("input-status.html".into()),
            )
            .title("Mouse Workbench status")
            .decorations(false)
            .resizable(false)
            .focused(false)
            .focusable(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .inner_size(210., 76.)
            .center()
            .visible(false)
            .initialization_script(script)
            .build()
            {
                // 先设为不可点击，再显示，避免打断原应用。
                if w.set_ignore_cursor_events(true).is_ok() {
                    let _ = w.show();
                } else {
                    let _ = w.close();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mic_confirmation_remains_visible_when_caps_option_is_off() {
        let mut t = Tracker::default();
        let now = Instant::now();
        assert_eq!(
            t.step(None, Some(true), true, now),
            Update::Show(true, true)
        );
        assert_eq!(
            t.step(None, None, true, now + Duration::from_millis(250)),
            Update::Quiet
        );
        assert_eq!(
            t.step(None, None, true, now + Duration::from_millis(900)),
            Update::Hide
        );
    }
    #[test]
    fn only_transitions_show_and_pause_clears_previous_state() {
        let mut t = Tracker::default();
        let now = Instant::now();
        assert_eq!(t.step(Some(false), None, true, now), Update::Quiet);
        assert_eq!(
            t.step(Some(true), None, true, now),
            Update::Show(false, true)
        );
        assert_eq!(
            t.step(Some(true), None, true, now + Duration::from_millis(800)),
            Update::Quiet
        );
        assert_eq!(
            t.step(None, None, false, now + Duration::from_millis(800)),
            Update::Hide
        );
        assert_eq!(
            t.step(Some(false), None, true, now + Duration::from_millis(820)),
            Update::Quiet
        );
        assert_eq!(
            t.step(Some(true), None, true, now + Duration::from_millis(900)),
            Update::Show(false, true)
        );
        assert_eq!(
            t.step(Some(true), None, true, now + Duration::from_millis(1800)),
            Update::Hide
        );
    }
}
