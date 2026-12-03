use super::ActionPoint;
use std::collections::HashMap;

pub const GLIDE_MS: u64 = 150;
pub const FADE_MS: u64 = 300;
pub const HOLD_MS: u64 = 5000;

pub struct Track {
    pub point: ActionPoint,
    from: (f64, f64),
    started: u64,
    expires: u64,
}
impl Track {
    fn new(point: ActionPoint, now: u64) -> Self {
        Self {
            from: (point.x, point.y),
            expires: point.until.min(now.saturating_add(HOLD_MS)),
            point,
            started: now,
        }
    }
    pub fn sample(&self, now: u64) -> Frame {
        let age = now.saturating_sub(self.started);
        let t = (age as f64 / GLIDE_MS as f64).clamp(0., 1.);
        let t = t * t * (3. - 2. * t);
        let pulse = if self.point.click {
            (age as f64 / 450.).clamp(0., 1.)
        } else {
            1.
        };
        Frame {
            task: self.point.task.clone(),
            label: self.point.label.clone(),
            window: self.point.window,
            pid: self.point.pid,
            action_point: (self.point.x, self.point.y),
            x: self.from.0 + (self.point.x - self.from.0) * t,
            y: self.from.1 + (self.point.y - self.from.1) * t,
            opacity: (self.expires.saturating_sub(now) as f64 / FADE_MS as f64).clamp(0., 1.),
            pulse,
        }
    }
}
#[derive(Clone, Debug)]
pub struct Frame {
    pub task: String,
    pub label: String,
    pub window: u32,
    pub pid: u32,
    pub action_point: (f64, f64),
    pub x: f64,
    pub y: f64,
    pub opacity: f64,
    pub pulse: f64,
}
#[derive(Default)]
pub struct Model {
    tracks: HashMap<(String, String), Track>,
}
impl Model {
    pub fn observe(&mut self, session: &str, points: &[ActionPoint], now: u64) {
        self.tracks
            .retain(|(owner, task), _| owner != session || points.iter().any(|p| &p.task == task));
        for point in points
            .iter()
            .filter(|p| p.x.is_finite() && p.y.is_finite() && p.until > now)
        {
            let key = (session.into(), point.task.clone());
            if let Some(track) = self.tracks.get_mut(&key) {
                if track.point.sequence != point.sequence {
                    let frame = track.sample(now);
                    track.from = (frame.x, frame.y);
                    track.started = now;
                }
                track.expires = point.until.min(now.saturating_add(HOLD_MS));
                track.point = point.clone();
            } else {
                self.tracks.insert(key, Track::new(point.clone(), now));
            }
        }
    }
    pub fn frames(&mut self, now: u64) -> Vec<Frame> {
        self.tracks.retain(|_, track| track.expires > now);
        self.tracks
            .values()
            .map(|track| track.sample(now))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn point(sequence: u64, x: f64, until: u64) -> ActionPoint {
        ActionPoint {
            task: "t141".into(),
            label: "cursor-overlay".into(),
            window: 10,
            pid: 20,
            sequence,
            x,
            y: 40.,
            click: true,
            until,
        }
    }
    #[test]
    fn cursor_glides_from_its_last_position_and_repeated_state_does_not_restart_it() {
        let mut model = Model::default();
        model.observe("session", &[point(0, 10., 10000)], 0);
        model.observe("session", &[point(1, 110., 10000)], 100);
        assert_eq!(model.frames(100)[0].x, 10.);
        assert_eq!(model.frames(100)[0].y, 40.);
        assert_eq!(model.frames(100)[0].task, "t141");
        assert_eq!(model.frames(100)[0].label, "cursor-overlay");
        assert_eq!(model.frames(175)[0].x, 60.);
        model.observe("session", &[point(1, 110., 10000)], 175);
        assert_eq!(model.frames(250)[0].x, 110.);
    }
    #[test]
    fn cursor_pulses_then_fades_and_expiry_survives_a_disconnected_daemon() {
        let mut model = Model::default();
        model.observe("session", &[point(0, 10., u64::MAX)], 100);
        assert_eq!(model.frames(100)[0].pulse, 0.);
        assert_eq!(model.frames(550)[0].pulse, 1.);
        assert_eq!(model.frames(4950)[0].opacity, 0.5);
        assert!(model.frames(5100).is_empty());
    }
    #[test]
    fn sessions_and_tasks_are_independent_and_stop_removes_the_cursor() {
        let mut model = Model::default();
        model.observe("a", &[point(0, 10., 10000)], 100);
        model.observe("b", &[point(0, 20., 10000)], 100);
        assert_eq!(model.frames(100).len(), 2);
        model.observe("a", &[], 100);
        assert_eq!(model.frames(100).len(), 1);
        model.observe("b", &[], 100);
        assert!(model.frames(100).is_empty());
    }

    #[test]
    fn switching_windows_keeps_the_delivered_target_and_point_during_a_glide() {
        let mut model = Model::default();
        model.observe("a", &[point(0, 10., 10000)], 0);
        let mut next = point(1, 110., 10000);
        next.window = 30;
        next.pid = 40;
        model.observe("a", &[next], 100);
        let frame = &model.frames(100)[0];
        assert_eq!((frame.window, frame.pid), (30, 40));
        assert_eq!(frame.action_point, (110., 40.));
        assert_eq!(frame.x, 10.);
    }
}

#[path = "visibility.rs"]
pub mod visibility;

#[path = "label.rs"]
pub mod label;
