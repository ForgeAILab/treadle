use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
use objc2_foundation::NSString;
use std::cell::Cell;

thread_local! {
    static APPLIED: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn apply() {
    if std::env::var_os("TREADLE_FIXTURE_RUN").is_none() {
        return;
    }
    let name = match std::env::var("TREADLE_SPEC_GRAPH_APPEARANCE").as_deref() {
        Ok("light") => "NSAppearanceNameAqua",
        Ok("dark") => "NSAppearanceNameDarkAqua",
        _ => return,
    };
    if APPLIED.with(|applied| applied.replace(true)) {
        return;
    }
    // The fixture changes its own AppKit appearance, leaving system preferences alone.
    unsafe {
        let name = NSString::from_str(name);
        let appearance: Option<Retained<AnyObject>> =
            msg_send![class!(NSAppearance), appearanceNamed: &*name];
        if let Some(appearance) = appearance {
            let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
            let _: () = msg_send![&app, setAppearance: &*appearance];
        }
    }
}
