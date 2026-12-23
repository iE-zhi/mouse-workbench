//! 使用公开 NSWorkspace 通知更新前台规则与睡眠状态，不读取窗口标题。

use crate::platform::{self, Engine, Frontmost};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2_app_kit::{
    NSWorkspace, NSWorkspaceDidActivateApplicationNotification, NSWorkspaceDidWakeNotification,
    NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{NSNotification, NSOperationQueue};
use std::{
    cell::RefCell,
    ptr::NonNull,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, RwLock,
    },
    time::{Duration, Instant},
};

type Observer = Retained<ProtocolObject<dyn NSObjectProtocol>>;
thread_local! {
    static TOKENS: RefCell<Vec<Observer>> = const { RefCell::new(Vec::new()) };
    static FALLBACK: RefCell<Option<Instant>> = const { RefCell::new(None) };
}

fn update_frontmost(state: &RwLock<Frontmost>, epoch: &AtomicU64, active: Frontmost) {
    if let Ok(mut selected) = state.write() {
        if *selected != active {
            *selected = active;
            epoch.fetch_add(1, Ordering::AcqRel);
        }
    }
}

pub(crate) fn refresh_frontmost(engine: &Engine) {
    update_frontmost(
        &engine.frontmost,
        &engine.epoch,
        platform::frontmost_application(),
    );
}

/// 只在主线程调用，通知都约束到主队列。
pub(crate) fn install(engine: Arc<Engine>) {
    refresh_frontmost(&engine);
    let source = NSWorkspace::sharedWorkspace().notificationCenter();
    let queue = NSOperationQueue::mainQueue();
    let engine_active = Arc::clone(&engine);
    let activate =
        RcBlock::new(move |_: NonNull<NSNotification>| refresh_frontmost(&engine_active));
    let engine_sleep = Arc::clone(&engine);
    let sleep = RcBlock::new(move |_: NonNull<NSNotification>| {
        engine_sleep.sleeping.store(true, Ordering::Release);
        engine_sleep.power_epoch.fetch_add(1, Ordering::AcqRel);
        engine_sleep.running.store(false, Ordering::Release);
        engine_sleep.epoch.fetch_add(1, Ordering::AcqRel);
    });
    let wake = RcBlock::new(move |_: NonNull<NSNotification>| {
        refresh_frontmost(&engine);
        engine.epoch.fetch_add(1, Ordering::AcqRel);
        engine.power_epoch.fetch_add(1, Ordering::AcqRel);
        engine.sleeping.store(false, Ordering::Release);
    });
    // Block 只捕获可在线程间使用的 Arc，注册和注销都在工作区主线程。
    let tokens = unsafe {
        vec![
            source.addObserverForName_object_queue_usingBlock(
                Some(NSWorkspaceDidActivateApplicationNotification),
                None,
                Some(&queue),
                &activate,
            ),
            source.addObserverForName_object_queue_usingBlock(
                Some(NSWorkspaceWillSleepNotification),
                None,
                Some(&queue),
                &sleep,
            ),
            source.addObserverForName_object_queue_usingBlock(
                Some(NSWorkspaceDidWakeNotification),
                None,
                Some(&queue),
                &wake,
            ),
        ]
    };
    TOKENS.with(|registered| *registered.borrow_mut() = tokens);
}

pub(crate) fn uninstall() {
    let source = NSWorkspace::sharedWorkspace().notificationCenter();
    TOKENS.with(|list| {
        for token in list.borrow_mut().drain(..) {
            unsafe { source.removeObserver(token.as_ref()) };
        }
    });
}

/// 通知遗漏时低频核对，而不让输入规则等待固定轮询间隔。
pub(crate) fn needs_fallback() -> bool {
    FALLBACK.with(|slot| {
        let now = Instant::now();
        let mut slot = slot.borrow_mut();
        if slot.is_some_and(|next| now < next) {
            return false;
        }
        *slot = Some(now + Duration::from_secs(2));
        true
    })
}

#[cfg(test)]
#[test]
fn switching_between_processes_with_the_same_bundle_invalidates_queued_input() {
    let make = |pid| Frontmost {
        bundle: "local.test-app".into(),
        pid,
    };
    let state = RwLock::new(make(41));
    let epoch = AtomicU64::new(3);
    update_frontmost(&state, &epoch, make(41));
    assert_eq!(epoch.load(Ordering::Acquire), 3);
    update_frontmost(&state, &epoch, make(42));
    assert_eq!(epoch.load(Ordering::Acquire), 4);
    assert_eq!(state.read().unwrap().bundle, "local.test-app");
    update_frontmost(&state, &epoch, Frontmost::default());
    assert_eq!(epoch.load(Ordering::Acquire), 5);
}
