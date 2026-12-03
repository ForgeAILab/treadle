//! Native grants are requested only by explicit user actions.
use crate::{
    daemon::{self, Endpoint},
    theme::*,
};
use gpui_cn::{Button, Dialog, Icon};
use gpui_kit::{assets::IconName, prelude::FluentBuilder as _, *};
use serde::Deserialize;
use std::{
    collections::HashSet,
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
mod native;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenRecordingState {
    Granted,
    #[default]
    Denied,
    NotWorking,
}

const NOT_WORKING_HELP: &str = "Allowed in System Settings, but captures fail. Turn Treadle off and on in Screen & System Audio Recording, then reopen Treadle";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Grants {
    pub screen_recording: bool,
    pub screen_recording_state: ScreenRecordingState,
    pub accessibility: bool,
}
impl Global for Grants {}
impl Grants {
    fn complete(self) -> bool {
        self.screen_recording
            && self.screen_recording_state == ScreenRecordingState::Granted
            && self.accessibility
    }
    fn footer_label(self) -> &'static str {
        if self.complete() { "Done" } else { "Not now" }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Grant {
    ScreenRecording,
    Accessibility,
}
impl Grant {
    pub fn name(self) -> &'static str {
        match self {
            Self::ScreenRecording => "Screen Recording",
            Self::Accessibility => "Accessibility",
        }
    }
    pub fn purpose(self) -> &'static str {
        match self {
            Self::ScreenRecording => "Agents can take screenshots of app windows",
            Self::Accessibility => "Agents can click and type in app windows",
        }
    }
    pub fn pane(self) -> &'static str {
        match self {
            Self::ScreenRecording => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
            }
            Self::Accessibility => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
            }
        }
    }
    pub fn granted(self, state: Grants) -> bool {
        match self {
            Self::ScreenRecording => state.screen_recording,
            Self::Accessibility => state.accessibility,
        }
    }
    fn row_state(self, grants: Grants, initial_screen: bool) -> RowState {
        if matches!(self, Self::ScreenRecording)
            && grants.screen_recording_state == ScreenRecordingState::NotWorking
        {
            RowState::NotWorking
        } else if !self.granted(grants) {
            RowState::Missing
        } else if matches!(self, Self::ScreenRecording) && !initial_screen {
            RowState::ReopenPending
        } else {
            RowState::Granted
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowState {
    Missing,
    Granted,
    ReopenPending,
    NotWorking,
}

pub fn grant_row(
    grant: Grant,
    state: RowState,
    status_prefix: &str,
    on_action: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_reopen: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    grant_row_with(grant, state, status_prefix, None, on_action, on_reopen)
}

/// Where a grant row shows its error's ⚠.
pub enum GrantError {
    /// After the grant's name, as Settings rows do.
    Label(String),
    /// After the row's buttons, the actions that failed.
    Buttons(String),
}

pub fn grant_row_with(
    grant: Grant,
    state: RowState,
    status_prefix: &str,
    error: Option<GrantError>,
    on_action: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_reopen: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let mark = |error: String| {
        crate::ui::kit::ErrorMark::new(
            SharedString::from(format!("permission-error-{}", grant.name())),
            error,
        )
    };
    let (label_error, button_error) = match error {
        Some(GrantError::Label(error)) => (Some(mark(error).into_any_element()), None),
        Some(GrantError::Buttons(error)) => (None, Some(mark(error))),
        None => (None, None),
    };
    let control = div()
        .id(SharedString::from(format!(
            "{status_prefix}-{}",
            grant.name()
        )))
        .role(Role::Group)
        .aria_label(format!(
            "{}: {}",
            grant.name(),
            match state {
                RowState::Missing => "Missing",
                RowState::NotWorking => "Not working",
                RowState::Granted => "Granted",
                RowState::ReopenPending => "Reopen pending",
            }
        ))
        .test_support();
    let control = if state == RowState::NotWorking {
        control
            .flex()
            .flex_col()
            .items_end()
            .gap(px(SPACE_1))
            .child(
                div()
                    .id("screen-recording-capture-failure")
                    .role(Role::Label)
                    .aria_label("Capture fails for this bundle")
                    .test_support()
                    .text_size(px(SMALL_TEXT))
                    .text_color(rgb(AMBER))
                    .child("Capture fails for this bundle"),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(SPACE_1))
                    .child(
                        Button::new("screen-recording-system-settings")
                            .outline()
                            .border_color(rgb(BORDER))
                            .h(px(ROW))
                            .label("Open System Settings")
                            .accessibility_label("Open Screen Recording in System Settings")
                            .on_click(on_action),
                    )
                    .child(
                        Button::new("screen-recording-reopen")
                            .outline()
                            .border_color(rgb(BORDER))
                            .h(px(ROW))
                            .label("Reopen Treadle")
                            .accessibility_label("Reopen Treadle to restore Screen Recording")
                            .on_click(on_reopen),
                    )
                    .children(button_error),
            )
    } else if state == RowState::Granted {
        control
            .flex()
            .items_center()
            .gap(px(SPACE_1))
            .text_size(px(SMALL_TEXT))
            .text_color(rgb(GREEN))
            .child(Icon::from(IconName::Check).size(px(ICON)))
            .child("Granted")
            .children(button_error)
    } else {
        let reopen = state == RowState::ReopenPending;
        control
            .flex()
            .items_center()
            .gap(px(SPACE_1))
            .child(
                Button::new(SharedString::from(format!("allow-{}", grant.name())))
                    .outline()
                    .border_color(rgb(BORDER))
                    .h(px(ROW))
                    .label(if reopen { "Reopen Treadle" } else { "Allow…" })
                    .accessibility_label(if reopen {
                        "Reopen Treadle to apply Screen Recording".to_string()
                    } else {
                        format!("Allow {}", grant.name())
                    })
                    .on_click(on_action),
            )
            .children(button_error)
    };
    crate::settings::setting_row_labelled(
        &format!("setting-row-{}", grant.name()),
        grant.name(),
        if state == RowState::NotWorking {
            NOT_WORKING_HELP
        } else {
            grant.purpose()
        },
        control,
        None,
        label_error,
    )
    .border_color(rgb(BORDER))
    .when(matches!(grant, Grant::Accessibility), |row| {
        row.border_b_0()
    })
}

pub fn state() -> Grants {
    read_state(false)
}

fn capture_grants(mut grants: Grants, capture: impl FnOnce() -> bool) -> Grants {
    if grants.screen_recording_state != ScreenRecordingState::Denied {
        grants.screen_recording = capture();
        grants.screen_recording_state = if grants.screen_recording {
            ScreenRecordingState::Granted
        } else {
            ScreenRecordingState::NotWorking
        };
    }
    grants
}

fn read_state(refresh: bool) -> Grants {
    use std::{sync::Mutex, time::Instant};
    if let Some((grants, _)) = fixture_permissions() {
        return grants;
    }
    let native = native::state();
    static CACHE: Mutex<Option<(Instant, Grants)>> = Mutex::new(None);
    let mut cached = CACHE.lock().unwrap();
    if !refresh
        && let Some((at, grants)) = *cached
        && at.elapsed() < Duration::from_secs(30)
        && (native.screen_recording_state == ScreenRecordingState::Denied)
            == (grants.screen_recording_state == ScreenRecordingState::Denied)
    {
        return Grants {
            accessibility: native.accessibility,
            ..grants
        };
    }
    let grants = capture_grants(native, bundle_capture_works);
    *cached = Some((Instant::now(), grants));
    grants
}

#[cfg(not(target_os = "macos"))]
fn bundle_capture_works() -> bool {
    false
}

#[cfg(target_os = "macos")]
fn bundle_capture_works() -> bool {
    use objc2::rc::Retained;
    use objc2_foundation::NSString;
    use std::ffi::c_void;
    type Ref = *const c_void;
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGWindowListCopyWindowInfo(options: u32, relative: u32) -> Ref;
        static kCGWindowNumber: Ref;
        static kCGWindowOwnerPID: Ref;
        static kCGWindowName: Ref;
        static kCGWindowBounds: Ref;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFArrayGetCount(array: Ref) -> isize;
        fn CFArrayGetValueAtIndex(array: Ref, index: isize) -> Ref;
        fn CFDictionaryGetValue(dictionary: Ref, key: Ref) -> Ref;
        fn CFNumberGetValue(number: Ref, kind: isize, value: *mut i64) -> bool;
        fn CFStringGetLength(string: Ref) -> isize;
        fn CFRelease(value: Ref);
    }
    struct Windows(Ref);
    impl Drop for Windows {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }
    // Probe another process's titled window, so capturing our own app cannot
    // turn a missing Screen Recording grant into a successful result.
    let windows = Windows(unsafe { CGWindowListCopyWindowInfo(1 | 16, 0) });
    if windows.0.is_null() {
        return false;
    }
    let number = |dictionary, key| -> Option<i64> {
        let value = unsafe { CFDictionaryGetValue(dictionary, key) };
        let mut number = 0;
        (!value.is_null() && unsafe { CFNumberGetValue(value, 4, &mut number) }).then_some(number)
    };
    for index in 0..unsafe { CFArrayGetCount(windows.0) } {
        let window = unsafe { CFArrayGetValueAtIndex(windows.0, index) };
        let pid = number(window, unsafe { kCGWindowOwnerPID });
        if pid.is_none() || pid == Some(i64::from(std::process::id())) {
            continue;
        }
        let title = unsafe { CFDictionaryGetValue(window, kCGWindowName) };
        if title.is_null() || unsafe { CFStringGetLength(title) } == 0 {
            continue;
        }
        let Some(id) =
            number(window, unsafe { kCGWindowNumber }).and_then(|id| u32::try_from(id).ok())
        else {
            continue;
        };
        let bounds = unsafe { CFDictionaryGetValue(window, kCGWindowBounds) };
        if bounds.is_null() {
            continue;
        }
        let coordinate = |key: &str| -> Option<f64> {
            let key = NSString::from_str(key);
            let value = unsafe { CFDictionaryGetValue(bounds, Retained::as_ptr(&key).cast()) };
            let mut coordinate = 0f64;
            (!value.is_null()
                && unsafe { CFNumberGetValue(value, 6, (&mut coordinate as *mut f64).cast()) })
            .then_some(coordinate)
        };
        if let (Some(x), Some(y)) = (coordinate("X"), coordinate("Y")) {
            return crate::window_capture::probe(id, x, y).is_ok();
        }
    }
    false
}

fn fixture_permissions() -> Option<(Grants, bool)> {
    std::env::var_os("TREADLE_FIXTURE_RUN")?;
    match std::env::var("TREADLE_FIXTURE_PERMISSIONS").ok()?.as_str() {
        "missing" => Some((Grants::default(), false)),
        "granted" => Some((
            Grants {
                screen_recording: true,
                screen_recording_state: ScreenRecordingState::Granted,
                accessibility: true,
            },
            true,
        )),
        "reopen" => Some((
            Grants {
                screen_recording: true,
                screen_recording_state: ScreenRecordingState::Granted,
                accessibility: true,
            },
            false,
        )),
        "not_working" => Some((
            Grants {
                screen_recording: false,
                screen_recording_state: ScreenRecordingState::NotWorking,
                accessibility: true,
            },
            true,
        )),
        _ => None,
    }
}
struct Handle {
    view: WeakEntity<Setup>,
    window: AnyWindowHandle,
    initial_screen: bool,
}
impl Global for Handle {}

pub fn current_row_state(grant: Grant, cx: &App) -> RowState {
    let grants = cx.try_global::<Grants>().copied().unwrap_or_else(state);
    let initial_screen = cx
        .try_global::<Handle>()
        .is_none_or(|handle| handle.initial_screen);
    grant.row_state(grants, initial_screen)
}

pub fn apply(grant: Grant, cx: &mut App) -> Result<(), String> {
    match current_row_state(grant, cx) {
        RowState::Missing => {
            native::request(grant);
            cx.open_url(grant.pane());
            cx.set_global(state());
        }
        RowState::NotWorking => cx.open_url(grant.pane()),
        RowState::ReopenPending => {
            native::reopen()?;
            cx.quit();
        }
        RowState::Granted => {}
    }
    Ok(())
}

pub fn reopen(cx: &mut App) -> Result<(), String> {
    native::reopen()?;
    cx.quit();
    Ok(())
}

pub fn refresh(endpoint: &Endpoint, cx: &mut App) {
    let Some(handle) = cx.try_global::<Handle>() else {
        return;
    };
    let setup = handle.view.clone();
    let endpoint = endpoint.clone();
    let _ = setup.update(cx, |view, cx| {
        view.endpoint = Some(endpoint);
        view.refresh = true;
        cx.notify();
    });
}

#[derive(Clone, Debug, Deserialize)]
pub struct Capture {
    pub id: String,
    pub window: u32,
    pub path: PathBuf,
}
#[derive(Default)]
struct Session {
    started_at: u64,
    failure_shown: bool,
}
impl Session {
    fn failure(&mut self, at: u64) -> bool {
        if at == 0 || at < self.started_at || self.failure_shown {
            return false;
        }
        self.failure_shown = true;
        true
    }
}
pub struct Setup {
    endpoint: Option<Endpoint>,
    refresh: bool,
    open: bool,
    session: Session,
    initial_screen: bool,
    grants: Grants,
    error: Option<String>,
    /// The grant whose action failed, so the ⚠ follows its buttons.
    error_grant: Option<Grant>,
    captures: HashSet<String>,
    _poll: Task<()>,
}
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn first_launch() -> bool {
    let Some(path) = crate::project_store::location()
        .and_then(|p| p.parent().map(|p| p.join("permission-setup-v1")))
    else {
        return false;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .is_ok()
}
impl Setup {
    pub fn new(window: &Window, cx: &mut Context<Self>) -> Self {
        let grants = state();
        let initial_screen =
            fixture_permissions().map_or(true, |(_, initial_screen)| initial_screen);
        // Fixtures inspect product screens without first-launch onboarding.
        let first = std::env::var_os("TREADLE_FIXTURE_RUN").is_none() && first_launch();
        cx.set_global(grants);
        cx.set_global(Handle {
            view: cx.weak_entity(),
            window: window.window_handle(),
            initial_screen,
        });
        let poll = cx.spawn(async move |view, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let Ok(request) = view.update(cx, |view, _| std::mem::take(&mut view.refresh))
                else {
                    break;
                };
                let response = crate::settings::background(move || Ok(read_state(request)));
                let grants = response.recv().await.ok().and_then(Result::ok);
                if view
                    .update(cx, |view, cx| {
                        let grants = fixture_permissions()
                            .map(|(grants, _)| grants)
                            .or(grants)
                            .unwrap_or_else(state);
                        if grants != view.grants {
                            view.grants = grants;
                            cx.set_global(grants);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            endpoint: None,
            refresh: true,
            open: first && !grants.complete(),
            session: Session {
                started_at: now_ms(),
                failure_shown: false,
            },
            initial_screen,
            grants,
            error: None,
            error_grant: None,
            captures: HashSet::new(),
            _poll: poll,
        }
    }
    fn row(&self, grant: Grant, cx: &mut Context<Self>) -> Stateful<Div> {
        let state = grant.row_state(self.grants, self.initial_screen);
        grant_row_with(
            grant,
            state,
            "grant-status",
            self.error
                .clone()
                .filter(|_| self.error_grant == Some(grant))
                .map(GrantError::Buttons),
            cx.listener(move |view, _, _, cx| {
                view.error = apply(grant, cx).err();
                view.error_grant = Some(grant);
                view.grants = *cx.global::<Grants>();
                cx.notify();
            }),
            cx.listener(|view, _, _, cx| {
                view.error = reopen(cx).err();
                view.error_grant = Some(Grant::ScreenRecording);
                cx.notify();
            }),
        )
    }
}
impl Render for Setup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        let owner = cx.weak_entity();
        let reopen = Grant::ScreenRecording.row_state(self.grants, self.initial_screen)
            == RowState::ReopenPending;
        Dialog::new("computer-use-permissions").open(true)
            .title("Set up computer use")
            .text_size(px(SMALL_TEXT))
            .w(px(520.)).max_w_full()
            .child(div().flex().flex_col().min_w_0()
                .child(div().mb(px(SPACE_2)).text_size(px(SMALL_TEXT)).text_color(rgb(MUTED)).whitespace_normal()
                    .child("Allow Treadle to capture and control app windows. You choose the grants in System Settings."))
                .child(self.row(Grant::ScreenRecording,cx))
                .child(self.row(Grant::Accessibility,cx))
                .when(reopen, |content| content.child(div().mt(px(SPACE_2)).text_size(px(SMALL_TEXT)).text_color(rgb(MUTED)).whitespace_normal()
                    .child("Reopen Treadle after granting Screen Recording. Your daemon and agents keep running.")))
                )
            .footer(Button::new("permissions-not-now").ghost().label(self.grants.footer_label()).accessibility_label("Close permission setup")
                .on_click(cx.listener(|view,_,_,cx|{ view.open=false;cx.notify(); })))
            .on_open_change(move |open,_,cx| { if !open { let _=owner.update(cx,|view,cx|{view.open=false;cx.notify();}); } })
            .into_any_element()
    }
}
pub fn show(cx: &mut App) {
    let Some(handle) = cx.try_global::<Handle>() else {
        return;
    };
    let view = handle.view.clone();
    let window = handle.window;
    cx.defer(move |cx| {
        let _ = window.update(cx, |_, window, cx| {
            window.activate_window();
            let _ = view.update(cx, |view, cx| {
                view.open = true;
                view.error = None;
                view.grants = state();
                view.refresh = true;
                cx.notify();
            });
        });
    });
}
pub fn observe(endpoint: &Endpoint, state: &daemon::State, cx: &mut App) {
    crate::agent_cursor::observe(&endpoint.url(), &state.cua_points, cx);
    let Some(handle) = cx.try_global::<Handle>() else {
        return;
    };
    let setup = handle.view.clone();
    let endpoint = endpoint.clone();
    let at = state.permission_required_at;
    let requests = state.cua_captures.clone();
    let _ = setup.update(cx, |view, cx| {
        if view.endpoint.is_none() {
            view.endpoint = Some(endpoint.clone());
            view.refresh = true;
        }
        if view.session.failure(at) {
            view.endpoint = Some(endpoint.clone());
            view.refresh = true;
            view.open = true;
            if !native::frontmost() && std::env::var_os("TREADLE_FIXTURE_RUN").is_none() {
                crate::notifications::deliver(vec![crate::notifications::Notification {
                    task_id: "permissions".into(),
                    task_title: "Computer use needs permission".into(),
                    body: "Open Treadle to set up Screen Recording and Accessibility.".into(),
                }]);
            }
            cx.notify();
        }
        for request in requests {
            if !view.captures.insert(request.id.clone()) {
                continue;
            }
            let endpoint = endpoint.clone();
            let id = request.id.clone();
            let result = crate::settings::background(move || {
                let error = if native::screen_recording_preflight() {
                    crate::window_capture::capture(request.window, &request.path).err()
                } else {
                    Some("Screen Recording permission is missing for Treadle.app".into())
                };
                daemon::request_json::<serde_json::Value>(
                    &endpoint,
                    "POST",
                    &format!("/api/cua/captures/{}", request.id),
                    Some(serde_json::json!({"error":error})),
                )
            });
            cx.spawn(async move |view, cx| {
                let _ = result.recv().await;
                let _ = view.update(cx, |view, _| {
                    view.captures.remove(&id);
                    view.refresh = true;
                });
            })
            .detach();
        }
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui_kit::test::TestWindowExt as _;
    #[gpui_kit::test]
    fn capture_failure_row_exposes_status_and_both_recovery_actions(cx: &mut TestAppContext) {
        struct Row;
        impl Render for Row {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                grant_row(
                    Grant::ScreenRecording,
                    RowState::NotWorking,
                    "capture-test",
                    |_, _, _| {},
                    |_, _, _| {},
                )
            }
        }
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_cn::init(cx);
            crate::theme::init(cx);
        });
        let window = cx.open_window(size(px(800.), px(300.)), |window, cx| {
            let row = cx.new(|_| Row);
            gpui_kit::base::Root::new(row, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                window.find("capture-test-Screen Recording").label(),
                Some("Screen Recording: Not working")
            );
            assert_eq!(
                window.find("screen-recording-capture-failure").label(),
                Some("Capture fails for this bundle")
            );
            assert_eq!(
                window.find("screen-recording-system-settings").label(),
                Some("Open Screen Recording in System Settings")
            );
            assert_eq!(
                window.find("screen-recording-reopen").label(),
                Some("Reopen Treadle to restore Screen Recording")
            );
        })
        .unwrap();
    }
    #[test]
    fn running_bundle_needs_its_own_successful_capture_and_broken_grants_have_recovery_steps() {
        let allowed = Grants {
            screen_recording: true,
            screen_recording_state: ScreenRecordingState::Granted,
            accessibility: true,
        };
        let broken = capture_grants(allowed, || false);
        assert_eq!(
            Grant::ScreenRecording.row_state(broken, true),
            RowState::NotWorking
        );
        assert!(!broken.complete());
        let working = capture_grants(allowed, || true);
        assert_eq!(
            Grant::ScreenRecording.row_state(working, true),
            RowState::Granted
        );
        assert!(working.complete());
        assert_eq!(
            capture_grants(Grants::default(), || panic!(
                "denied grants must not capture"
            )),
            Grants::default()
        );
        for text in [
            "Allowed in System Settings",
            "captures fail",
            "System Settings",
            "Turn Treadle off and on",
            "reopen Treadle",
        ] {
            assert!(NOT_WORKING_HELP.contains(text), "{text}");
        }
    }
    #[test]
    fn broken_capture_is_not_granted_or_complete() {
        let grants: Grants = serde_json::from_value(serde_json::json!({"screen_recording":false,"screen_recording_state":"not_working","accessibility":true})).unwrap();
        assert_eq!(
            Grant::ScreenRecording.row_state(grants, true),
            RowState::NotWorking
        );
        assert!(!grants.complete());
        assert_eq!(grants.footer_label(), "Not now");
        assert_eq!(
            Grant::Accessibility.row_state(grants, true),
            RowState::Granted
        );
    }
    #[test]
    fn grant_controls_follow_the_grant_and_session_state() {
        for screen_recording in [false, true] {
            for accessibility in [false, true] {
                let grants = Grants {
                    screen_recording,
                    screen_recording_state: if screen_recording {
                        ScreenRecordingState::Granted
                    } else {
                        ScreenRecordingState::Denied
                    },
                    accessibility,
                };
                for initial_screen in [false, true] {
                    assert_eq!(
                        Grant::ScreenRecording.row_state(grants, initial_screen),
                        match (screen_recording, initial_screen) {
                            (false, _) => RowState::Missing,
                            (true, false) => RowState::ReopenPending,
                            (true, true) => RowState::Granted,
                        }
                    );
                    assert_eq!(
                        Grant::Accessibility.row_state(grants, initial_screen),
                        if accessibility {
                            RowState::Granted
                        } else {
                            RowState::Missing
                        }
                    );
                }
            }
        }
    }
    #[test]
    fn footer_is_done_only_when_both_grants_are_present() {
        for (screen_recording, accessibility, label) in [
            (false, false, "Not now"),
            (true, false, "Not now"),
            (false, true, "Not now"),
            (true, true, "Done"),
        ] {
            assert_eq!(
                Grants {
                    screen_recording,
                    screen_recording_state: if screen_recording {
                        ScreenRecordingState::Granted
                    } else {
                        ScreenRecordingState::Denied
                    },
                    accessibility
                }
                .footer_label(),
                label
            );
        }
    }
    #[test]
    fn failure_popup_is_once_per_session_and_old_events_are_ignored() {
        let mut session = Session {
            started_at: 100,
            failure_shown: false,
        };
        assert!(!session.failure(0));
        assert!(!session.failure(99));
        assert!(session.failure(100));
        assert!(!session.failure(101));
    }
    #[test]
    fn grant_rows_link_to_the_exact_system_panes() {
        assert!(
            Grant::ScreenRecording
                .pane()
                .ends_with("?Privacy_ScreenCapture")
        );
        assert!(
            Grant::Accessibility
                .pane()
                .ends_with("?Privacy_Accessibility")
        );
        assert!(!Grants::default().complete());
        assert!(
            Grants {
                screen_recording: true,
                screen_recording_state: ScreenRecordingState::Granted,
                accessibility: true
            }
            .complete()
        );
    }
}
