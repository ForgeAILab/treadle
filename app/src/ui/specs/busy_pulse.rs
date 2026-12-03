use super::*;
use std::{
    cell::RefCell,
    collections::HashMap,
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 15);

pub(super) fn breathes(mark: &str, color: u32) -> bool {
    mark == "●" && matches!(color, ACCENT | GREEN)
}

fn opacity(elapsed: Duration) -> f32 {
    0.7 + 0.3 * (elapsed.as_secs_f32() * std::f32::consts::PI).cos()
}

#[derive(Default)]
struct Clocks(HashMap<WindowId, Weak<RefCell<Pulse>>>);
impl Global for Clocks {}

struct Pulse {
    epoch: Instant,
    alpha: f32,
    dots: HashMap<EntityId, WeakEntity<BusyDot>>,
    timer: Option<Task<()>>,
    reduced: bool,
    _visibility: Option<Subscription>,
    #[cfg(target_os = "macos")]
    _motion: Option<motion::Observer>,
}

impl Pulse {
    fn get(window: &mut Window, cx: &mut App) -> Rc<RefCell<Self>> {
        let id = window.window_handle().window_id();
        if let Some(pulse) = cx
            .default_global::<Clocks>()
            .0
            .get(&id)
            .and_then(Weak::upgrade)
        {
            return pulse;
        }
        let pulse = Rc::new(RefCell::new(Self {
            epoch: cx.background_executor().now(),
            alpha: 1.,
            dots: HashMap::new(),
            timer: None,
            reduced: motion::reduced(),
            _visibility: None,
            #[cfg(target_os = "macos")]
            _motion: None,
        }));
        let weak = Rc::downgrade(&pulse);
        pulse.borrow_mut()._visibility =
            Some(window.observe_window_visibility(move |_, window, cx| {
                if let Some(pulse) = weak.upgrade() {
                    Self::sync(&pulse, window, cx);
                }
            }));
        #[cfg(target_os = "macos")]
        {
            pulse.borrow_mut()._motion =
                Some(motion::Observer::new(Rc::downgrade(&pulse), window, cx));
        }
        cx.default_global::<Clocks>()
            .0
            .retain(|_, pulse| pulse.strong_count() > 0);
        cx.default_global::<Clocks>()
            .0
            .insert(id, Rc::downgrade(&pulse));
        pulse
    }

    fn animated(&self, window: &Window, cx: &App) -> bool {
        window.is_visible() && !self.reduced && !cx.reduce_motion() && !self.dots.is_empty()
    }

    fn sync(clock: &Rc<RefCell<Self>>, window: &Window, cx: &mut App) {
        let mut pulse = clock.borrow_mut();
        pulse.dots.retain(|_, dot| dot.is_upgradable());
        if !pulse.animated(window, cx) {
            pulse.timer = None;
        } else if pulse.timer.is_none() {
            let weak = Rc::downgrade(clock);
            pulse.timer = Some(window.spawn(cx, async move |cx| {
                loop {
                    cx.background_executor().timer(INTERVAL).await;
                    let keep = cx
                        .update(|window, cx| {
                            weak.upgrade()
                                .is_some_and(|pulse| pulse.borrow_mut().tick(window, cx))
                        })
                        .unwrap_or(false);
                    if !keep {
                        break;
                    }
                }
            }));
        }
    }

    fn tick(&mut self, window: &Window, cx: &mut App) -> bool {
        self.dots.retain(|_, dot| dot.is_upgradable());
        if !self.animated(window, cx) {
            self.timer = None;
            return false;
        }
        self.alpha = opacity(cx.background_executor().now().duration_since(self.epoch));
        // The clock never notifies its parent. GPUI can repaint these cached leaves.
        for id in self.dots.keys() {
            App::notify(cx, *id);
        }
        true
    }
}

struct BusyDot {
    pulse: Rc<RefCell<Pulse>>,
    color: u32,
    #[cfg(test)]
    last_alpha: f32,
}

pub(super) fn dot(id: String, color: u32, window: &mut Window, cx: &mut App) -> impl IntoElement {
    // Keep the leaf in a non-notifying slot: use_keyed_state otherwise observes
    // the animated entity and forwards every tick to the whole Project view.
    let slot = window.use_keyed_state(
        SharedString::from(format!("{id}-{color:x}")),
        cx,
        |window, cx| {
            let pulse = Pulse::get(window, cx);
            cx.new(|_| BusyDot {
                pulse,
                color,
                #[cfg(test)]
                last_alpha: 1.,
            })
        },
    );
    let dot = slot.read(cx).clone();
    dot.cached(StyleRefinement {
        size: SizeRefinement {
            width: Some(px(ICON).into()),
            height: Some(px(16.).into()),
        },
        flex_shrink: Some(0.),
        ..Default::default()
    })
}

impl Render for BusyDot {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pulse = self.pulse.clone();
        let state = pulse.borrow();
        let alpha = if state.reduced || cx.reduce_motion() {
            1.
        } else {
            state.alpha
        };
        drop(state);
        #[cfg(test)]
        {
            self.last_alpha = alpha;
        }
        let dot = cx.weak_entity();
        status_mark("●", self.color)
            .opacity(alpha)
            .relative()
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let clipped = bounds.intersect(&window.content_mask().bounds);
                        let visible = clipped.size.width > px(0.) && clipped.size.height > px(0.);
                        {
                            let mut state = pulse.borrow_mut();
                            if visible {
                                state.dots.insert(dot.entity_id(), dot);
                            } else {
                                state.dots.remove(&dot.entity_id());
                            }
                        }
                        Pulse::sync(&pulse, window, cx);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
    }
}

#[cfg(test)]
pub(super) fn drawn_opacities(window: &mut Window, cx: &mut App) -> Vec<f32> {
    Pulse::get(window, cx)
        .borrow()
        .dots
        .values()
        .filter_map(WeakEntity::upgrade)
        .map(|dot| dot.read(cx).last_alpha)
        .collect()
}

#[cfg(target_os = "macos")]
mod motion {
    use super::*;
    use ::objc2::{
        class, msg_send,
        rc::Retained,
        runtime::{AnyObject, Bool},
    };
    use block2::RcBlock;
    use objc2_foundation::NSString;

    pub fn reduced() -> bool {
        if cfg!(test) {
            return false;
        }
        unsafe {
            let workspace: Retained<AnyObject> = msg_send![class!(NSWorkspace), sharedWorkspace];
            let reduced: Bool = msg_send![&workspace, accessibilityDisplayShouldReduceMotion];
            reduced.as_bool()
        }
    }

    pub struct Observer {
        center: Retained<AnyObject>,
        token: Retained<AnyObject>,
    }
    impl Observer {
        pub fn new(pulse: Weak<RefCell<Pulse>>, window: &Window, cx: &App) -> Self {
            let handle = window.window_handle();
            let async_cx = std::cell::RefCell::new(cx.to_async());
            let callback = RcBlock::new(move |_: *mut AnyObject| {
                let _ = handle.update(&mut *async_cx.borrow_mut(), |_, window, cx| {
                    if let Some(pulse) = pulse.upgrade() {
                        pulse.borrow_mut().reduced = reduced();
                        Pulse::sync(&pulse, window, cx);
                        for id in pulse.borrow().dots.keys() {
                            cx.notify(*id);
                        }
                    }
                });
            });
            unsafe {
                let workspace: Retained<AnyObject> =
                    msg_send![class!(NSWorkspace), sharedWorkspace];
                let center: Retained<AnyObject> = msg_send![&workspace, notificationCenter];
                let queue: Retained<AnyObject> = msg_send![class!(NSOperationQueue), mainQueue];
                let name = NSString::from_str(
                    "NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification",
                );
                let token = msg_send![&center, addObserverForName: &*name, object: std::ptr::null::<AnyObject>(), queue: &*queue, usingBlock: &*callback];
                Self { center, token }
            }
        }
    }
    impl Drop for Observer {
        fn drop(&mut self) {
            unsafe {
                let _: () = msg_send![&self.center, removeObserver: &*self.token];
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod motion {
    pub fn reduced() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use std::cell::Cell;

    #[test]
    fn only_busy_marks_breathe_and_the_curve_has_a_two_second_period() {
        for definition in crate::workspace_status::DEFINITIONS {
            let status = crate::workspace_status::WorkspaceStatus::new(definition.key);
            let mark = if status.glyph().is_empty() {
                "●"
            } else {
                status.glyph()
            };
            assert_eq!(
                breathes(mark, status.color()),
                status.glyph().is_empty(),
                "{}",
                status.key
            );
        }
        assert!(!breathes("●", AMBER));
        for mark in ["◐", "!", "✓", "○"] {
            assert!(!breathes(mark, ACCENT));
        }
        for (millis, expected) in [(0, 1.), (500, 0.7), (1000, 0.4), (1500, 0.7), (2000, 1.)] {
            assert!((opacity(Duration::from_millis(millis)) - expected).abs() < 0.0001);
        }
    }

    struct Host {
        count: usize,
        top: f32,
        color: u32,
        renders: Rc<Cell<usize>>,
    }
    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.renders.set(self.renders.get() + 1);
            div().size_full().overflow_hidden().children(
                (0..self.count)
                    .map(|i| {
                        div()
                            .absolute()
                            .top(px(self.top + i as f32 * 20.))
                            .child(spec_status_mark(
                                format!("test-{i}"),
                                "●",
                                self.color,
                                window,
                                cx,
                            ))
                    })
                    .collect::<Vec<_>>(),
            )
        }
    }

    fn inspect(clock: &Rc<RefCell<Pulse>>, f: impl FnOnce(&Pulse)) {
        f(&clock.borrow());
    }

    fn frame(window: WindowHandle<Host>, cx: &mut TestAppContext) {
        cx.update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn one_clock_updates_only_dot_views_and_stops_for_hidden_clipped_or_removed_dots(
        cx: &mut TestAppContext,
    ) {
        cx.background_executor.allow_parking();
        let renders = Rc::new(Cell::new(0));
        let window = cx.add_window(|_, _| Host {
            count: 2,
            top: 0.,
            color: ACCENT,
            renders: renders.clone(),
        });
        frame(window, cx);
        let pulse = window
            .update(cx, |_, window, cx| Pulse::get(window, cx))
            .unwrap();
        inspect(&pulse, |pulse| {
            assert_eq!(pulse.dots.len(), 2);
            assert!(pulse.timer.is_some());
        });
        let parent_renders = renders.get();
        for tick in 1..=45 {
            cx.executor().advance_clock(INTERVAL);
            cx.run_until_parked();
            frame(window, cx);
            inspect(&pulse, |pulse| {
                assert_eq!(
                    pulse.dots.len(),
                    2,
                    "both dots stay registered at tick {tick}"
                );
                assert!(
                    pulse.timer.is_some(),
                    "the clock keeps running at tick {tick}"
                );
            });
            assert_eq!(
                renders.get(),
                parent_renders,
                "a pulse must not re-render the parent at tick {tick}"
            );
        }
        inspect(&pulse, |pulse| assert!(pulse.alpha < 0.41));

        cx.simulate_window_visibility_change(window.into(), WindowVisibility::Hidden);
        inspect(&pulse, |pulse| assert!(pulse.timer.is_none()));
        cx.simulate_window_visibility_change(window.into(), WindowVisibility::Visible);
        inspect(&pulse, |pulse| assert!(pulse.timer.is_some()));

        window
            .update(cx, |host, _, cx| {
                host.top = 50_000.;
                cx.notify();
            })
            .unwrap();
        frame(window, cx);
        inspect(&pulse, |pulse| assert!(pulse.timer.is_none()));
        window
            .update(cx, |host, _, cx| {
                host.top = 0.;
                cx.notify();
            })
            .unwrap();
        frame(window, cx);
        inspect(&pulse, |pulse| assert!(pulse.timer.is_some()));

        window
            .update(cx, |host, _, cx| {
                host.count = 0;
                cx.notify();
            })
            .unwrap();
        frame(window, cx);
        cx.executor().advance_clock(INTERVAL * 2);
        cx.run_until_parked();
        inspect(&pulse, |pulse| {
            assert!(pulse.dots.is_empty());
            assert!(pulse.timer.is_none());
        });
    }

    #[gpui_kit::test]
    fn reduced_motion_and_solid_amber_have_no_pulse_timer(cx: &mut TestAppContext) {
        cx.background_executor.allow_parking();
        cx.update(|cx| cx.set_reduce_motion(true));
        let window = cx.add_window(|_, _| Host {
            count: 2,
            top: 0.,
            color: ACCENT,
            renders: Rc::new(Cell::new(0)),
        });
        frame(window, cx);
        let pulse = window
            .update(cx, |_, window, cx| Pulse::get(window, cx))
            .unwrap();
        inspect(&pulse, |pulse| {
            assert_eq!(pulse.alpha, 1.);
            assert!(pulse.timer.is_none());
        });
        cx.update(|cx| cx.set_reduce_motion(false));
        frame(window, cx);
        inspect(&pulse, |pulse| assert!(pulse.timer.is_some()));
        cx.update(|cx| cx.set_reduce_motion(true));
        frame(window, cx);
        inspect(&pulse, |pulse| assert!(pulse.timer.is_none()));
        cx.update(|cx| cx.set_reduce_motion(false));
        window
            .update(cx, |host, _, cx| {
                host.color = AMBER;
                cx.notify();
            })
            .unwrap();
        frame(window, cx);
        cx.executor().advance_clock(INTERVAL * 2);
        cx.run_until_parked();
        inspect(&pulse, |pulse| {
            assert!(pulse.dots.is_empty());
            assert!(pulse.timer.is_none());
        });
    }
}
