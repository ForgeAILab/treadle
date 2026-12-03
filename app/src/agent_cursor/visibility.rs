#[derive(Clone, Debug)]
pub struct Window {
    pub id: u32,
    pub pid: u32,
    pub bounds: (f64, f64, f64, f64),
    pub occluding: bool,
}
impl Window {
    fn contains(&self, (x, y): (f64, f64)) -> bool {
        let (left, top, width, height) = self.bounds;
        x >= left && y >= top && x < left + width && y < top + height
    }
}

/// `windows` is the on-screen, front-to-back list, excluding our cursor panels.
pub fn visible(windows: &[Window], id: u32, pid: u32, point: (f64, f64)) -> bool {
    let Some(target) = windows.iter().position(|w| w.id == id && w.pid == pid) else {
        return false;
    };
    windows[target].contains(point)
        && !windows[..target]
            .iter()
            .any(|w| w.occluding && w.contains(point))
}

pub fn occluding(layer: Option<u32>, dock: bool, alpha: f64) -> bool {
    // The Dock's level-20 desktop host has display-sized transparent bounds.
    alpha > 0. && !(dock && layer == Some(20))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(id: u32, x: f64) -> Window {
        Window {
            id,
            pid: id * 10,
            bounds: (x, 0., 100., 100.),
            occluding: true,
        }
    }

    #[test]
    fn cover_hides_and_uncover_restores_before_expiry() {
        let target = window(1, 0.);
        let cover = window(2, 0.);
        assert!(visible(std::slice::from_ref(&target), 1, 10, (50., 50.)));
        assert!(!visible(
            &[cover.clone(), target.clone()],
            1,
            10,
            (50., 50.)
        ));
        assert!(visible(&[target, cover], 1, 10, (50., 50.)));
    }

    #[test]
    fn closed_minimized_or_other_space_target_is_hidden() {
        assert!(!visible(&[], 1, 10, (50., 50.)));
        assert!(!visible(&[window(2, 0.)], 1, 10, (50., 50.)));
        // Window numbers can be reused by another process.
        assert!(!visible(&[window(1, 0.)], 1, 99, (50., 50.)));
    }

    #[test]
    fn only_windows_above_the_target_and_covering_the_point_hide_it() {
        assert!(visible(
            &[window(2, 100.), window(1, 0.)],
            1,
            10,
            (50., 50.)
        ));
        assert!(visible(&[window(1, 0.), window(2, 0.)], 1, 10, (50., 50.)));
        assert!(!visible(&[window(1, 100.)], 1, 10, (50., 50.)));
        assert!(!visible(&[window(1, 0.)], 1, 10, (100., 50.)));
    }

    #[test]
    fn transparent_desktop_hosts_do_not_cover_but_menus_and_floating_apps_do() {
        let mut desktop = window(3, 0.);
        desktop.occluding = occluding(Some(20), true, 1.);
        assert!(visible(&[desktop, window(1, 0.)], 1, 10, (50., 50.)));
        assert!(!occluding(Some(0), false, 0.));
        assert!(occluding(Some(20), false, 1.));
        assert!(occluding(Some(101), true, 1.));
        assert!(occluding(Some(0), false, 1.));
    }

    #[test]
    fn covering_one_target_does_not_hide_another_or_extend_the_fade() {
        let mut model = super::super::Model::default();
        let point = |task: &str, window, pid, x| super::super::ActionPoint {
            task: task.into(),
            label: task.into(),
            window,
            pid,
            sequence: 0,
            x,
            y: 50.,
            click: true,
            until: 5000,
        };
        model.observe(
            "session",
            &[point("a", 1, 10, 50.), point("b", 2, 20, 150.)],
            0,
        );
        let covered = [window(3, 0.), window(1, 0.), window(2, 100.)];
        let shown = model
            .frames(100)
            .into_iter()
            .filter(|f| visible(&covered, f.window, f.pid, f.action_point))
            .count();
        assert_eq!(shown, 1);
        let uncovered = [window(1, 0.), window(2, 100.)];
        assert!(model.frames(4000).iter().all(|f| visible(
            &uncovered,
            f.window,
            f.pid,
            f.action_point
        )));
        assert!(model.frames(5000).is_empty());
    }
}
