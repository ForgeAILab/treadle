//! A nonactivating, click-through agent cursor; all native work stays on the UI thread.
use gpui_kit::*;
use std::time::Duration;
#[path = "../../src/cua/cursor.rs"]
mod wire;
pub use wire::ActionPoint;
#[path = "agent_cursor/model.rs"]
mod model;
#[cfg(target_os = "macos")]
#[path = "agent_cursor/native.rs"]
mod native;

struct Handle(Entity<Controller>);
impl Global for Handle {}
#[derive(Default)]
struct Controller {
    model: model::Model,
    running: bool,
    #[cfg(target_os = "macos")]
    overlay: Option<native::Overlay>,
}

pub fn observe(session: &str, points: &[ActionPoint], cx: &mut App) {
    if cx.try_global::<Handle>().is_none() {
        let controller = cx.new(|_| Controller::default());
        cx.set_global(Handle(controller));
    }
    let controller = cx.global::<Handle>().0.clone();
    controller.update(cx, |controller, cx| {
        controller.model.observe(session, points, now_ms());
        if controller.running {
            return;
        }
        if controller.model.frames(now_ms()).is_empty() {
            return;
        }
        controller.running = true;
        cx.spawn(async move |controller, cx| {
            loop {
                let keep_going = controller
                    .update(cx, |controller, _| {
                        let frames = controller.model.frames(now_ms());
                        #[cfg(target_os = "macos")]
                        {
                            if controller.overlay.is_none() && !frames.is_empty() {
                                controller.overlay = native::Overlay::new();
                            }
                            if let Some(overlay) = &controller.overlay {
                                overlay.draw(&frames);
                            }
                        }
                        controller.running = !frames.is_empty();
                        controller.running
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
            }
        })
        .detach();
    });
}
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
