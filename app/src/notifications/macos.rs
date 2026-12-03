use super::Notification;
use block2::{DynBlock, RcBlock};
use gpui_kit::base::async_util::{Receiver, Sender, unbounded};
use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, define_class, msg_send, rc::Retained};
use objc2_foundation::{NSDictionary, NSError, NSString, NSUUID, ns_string};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotification,
    UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse,
    UNNotificationSettings, UNNotificationSound, UNUserNotificationCenter,
    UNUserNotificationCenterDelegate,
};
use std::{cell::OnceCell, ptr::NonNull};

// The delegate may be called on a framework queue; its only state is a thread-safe sender.
define_class!(
    #[unsafe(super = NSObject)]
    #[name = "TreadleNotificationDelegate"]
    #[ivars = Sender<String>]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            completion: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            completion.call((UNNotificationPresentationOptions::Banner
                | UNNotificationPresentationOptions::List
                | UNNotificationPresentationOptions::Sound,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            completion: &DynBlock<dyn Fn()>,
        ) {
            if let Some(id) = task_id(&response.notification().request().content().userInfo()) {
                let _ = self.ivars().try_send(id);
            }
            completion.call(());
        }
    }
);

struct NativeNotifications {
    _delegate: Retained<Delegate>,
    clicks: Receiver<String>,
}

thread_local! {
    // Notification Center's delegate property is weak, so retain it for the app's lifetime.
    static NATIVE: OnceCell<NativeNotifications> = const { OnceCell::new() };
}

pub(super) fn initialize() -> Receiver<String> {
    let _main_thread =
        MainThreadMarker::new().expect("notifications must initialize on main thread");
    NATIVE.with(|native| {
        let native = native.get_or_init(|| {
            let (sender, clicks) = unbounded();
            let delegate = Delegate::alloc().set_ivars(sender);
            // SAFETY: NSObject has no additional initialization requirements.
            let delegate: Retained<Delegate> = unsafe { msg_send![super(delegate), init] };
            let center = UNUserNotificationCenter::currentNotificationCenter();
            center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            let completion = RcBlock::new(|granted: Bool, error: *mut NSError| {
                eprintln!(
                    "[notifications] authorization: granted={}",
                    granted.as_bool()
                );
                // SAFETY: Notification Center provides a nullable error valid for this callback.
                if let Some(error) = unsafe { error.as_ref() } {
                    eprintln!(
                        "[notifications] authorization failed: {}",
                        error.localizedDescription()
                    );
                }
            });
            center.requestAuthorizationWithOptions_completionHandler(
                UNAuthorizationOptions::Alert
                    | UNAuthorizationOptions::Sound
                    | UNAuthorizationOptions::Badge,
                &completion,
            );
            NativeNotifications {
                _delegate: delegate,
                clicks,
            }
        });
        native.clicks.clone()
    })
}

fn task_id(user_info: &NSDictionary) -> Option<String> {
    user_info
        .objectForKey(ns_string!("task_id"))?
        .downcast::<NSString>()
        .ok()
        .map(|id| id.to_string())
        .filter(|id| !id.is_empty())
}

fn request(message: &Notification) -> Retained<UNNotificationRequest> {
    let content = UNMutableNotificationContent::new();
    content.setTitle(ns_string!("treadle"));
    content.setSubtitle(&NSString::from_str(&message.task_title));
    content.setBody(&NSString::from_str(&message.body));
    content.setSound(Some(&UNNotificationSound::defaultSound()));
    let id = NSString::from_str(&message.task_id);
    let user_info = NSDictionary::from_slices(&[ns_string!("task_id")], &[&*id]);
    // SAFETY: Erasing string types to AnyObject is valid; userInfo contains property-list strings.
    unsafe { content.setUserInfo(user_info.cast_unchecked()) };
    UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSUUID::UUID().UUIDString(),
        &content,
        None,
    )
}

const OFF: &str =
    "Notifications are off for Treadle: enable them in System Settings → Notifications";
const SENT: &str = "Sent to Notification Center";

fn authorized(status: UNAuthorizationStatus) -> bool {
    matches!(
        status,
        UNAuthorizationStatus::Authorized
            | UNAuthorizationStatus::Provisional
            | UNAuthorizationStatus::Ephemeral
    )
}

pub(super) fn deliver(messages: Vec<Notification>, reports: Sender<String>) {
    let center = UNUserNotificationCenter::currentNotificationCenter();
    let completion = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
        // SAFETY: Notification Center supplies non-null settings valid for this callback.
        let status = unsafe { settings.as_ref() }.authorizationStatus();
        if !authorized(status) {
            eprintln!("[notifications] authorization status={}: {OFF}", status.0);
            for _ in &messages {
                let _ = reports.try_send(OFF.into());
            }
            return;
        }
        for message in &messages {
            let request = request(message);
            let reports = reports.clone();
            let completion = RcBlock::new(move |error: *mut NSError| {
                // SAFETY: Notification Center provides a nullable error valid for this callback.
                let report = if let Some(error) = unsafe { error.as_ref() } {
                    eprintln!(
                        "[notifications] add request failed: {}",
                        error.localizedDescription()
                    );
                    "Notification failed. See stderr for details."
                } else {
                    eprintln!("[notifications] {SENT}");
                    SENT
                };
                let _ = reports.try_send(report.into());
            });
            UNUserNotificationCenter::currentNotificationCenter()
                .addNotificationRequest_withCompletionHandler(&request, Some(&completion));
        }
    });
    center.getNotificationSettingsWithCompletionHandler(&completion);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_payload_preserves_task_and_text_with_unique_immediate_requests() {
        let message = Notification {
            task_id: "task-123".into(),
            task_title: "Build 日本語".into(),
            body: "needs your input".into(),
        };
        let first = request(&message);
        let second = request(&message);
        assert_ne!(
            first.identifier().to_string(),
            second.identifier().to_string()
        );
        assert!(first.trigger().is_none());
        let content = first.content();
        assert_eq!(content.title().to_string(), "treadle");
        assert_eq!(content.subtitle().to_string(), message.task_title);
        assert_eq!(content.body().to_string(), message.body);
        assert_eq!(task_id(&content.userInfo()), Some(message.task_id));
        assert!(content.sound().is_some());
    }

    #[test]
    fn missing_or_non_string_task_ids_are_ignored() {
        assert_eq!(task_id(&NSDictionary::new()), None);
        let info = NSDictionary::from_slices(&[ns_string!("task_id")], &[&*NSUUID::UUID()]);
        // SAFETY: Both the string keys and UUID values are Objective-C objects.
        assert_eq!(task_id(unsafe { info.cast_unchecked() }), None);
        let info = NSDictionary::from_slices(&[ns_string!("task_id")], &[ns_string!("")]);
        // SAFETY: Both the keys and values are Objective-C strings.
        assert_eq!(task_id(unsafe { info.cast_unchecked() }), None);
    }

    #[test]
    fn denied_and_undetermined_authorization_are_not_reported_as_sent() {
        assert!(!authorized(UNAuthorizationStatus::Denied));
        assert!(!authorized(UNAuthorizationStatus::NotDetermined));
        assert!(authorized(UNAuthorizationStatus::Authorized));
        assert!(authorized(UNAuthorizationStatus::Provisional));
        assert!(authorized(UNAuthorizationStatus::Ephemeral));
        assert!(!authorized(UNAuthorizationStatus(-1)));
    }
}
