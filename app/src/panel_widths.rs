use crate::theme::{INSPECTOR_WIDTH, PROJECT_WIDTH};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelWidths {
    pub projects: f32,
    pub inspector: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Projects,
    Inspector,
}

impl Default for PanelWidths {
    fn default() -> Self {
        Self {
            projects: PROJECT_WIDTH,
            inspector: INSPECTOR_WIDTH,
        }
    }
}

impl PanelWidths {
    pub fn effective(
        self,
        viewport: f32,
        projects: bool,
        inspector: bool,
        terminal_min: f32,
    ) -> (f32, f32) {
        let mut left = if projects {
            self.projects.clamp(160., 480.)
        } else {
            0.
        };
        let mut right = if inspector {
            self.inspector.clamp(240., 640.)
        } else {
            0.
        };
        let available = (viewport - terminal_min.max(320.)).max(0.);
        if inspector {
            right = right.min((available - left).max(240.));
        }
        if projects {
            left = left.min((available - right).max(160.));
        }
        (left, right)
    }
    pub fn resize(
        &mut self,
        side: Side,
        desired: f32,
        viewport: f32,
        other: f32,
        terminal_min: f32,
    ) {
        let (minimum, maximum): (f32, f32) = match side {
            Side::Projects => (160., 480.),
            Side::Inspector => (240., 640.),
        };
        let value = desired.clamp(
            minimum,
            maximum.min((viewport - other - terminal_min.max(320.)).max(minimum)),
        );
        match side {
            Side::Projects => self.projects = value,
            Side::Inspector => self.inspector = value,
        }
    }
    pub fn reset(&mut self, side: Side) {
        match side {
            Side::Projects => self.projects = PROJECT_WIDTH,
            Side::Inspector => self.inspector = INSPECTOR_WIDTH,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_dividers_stop_at_limits_and_reserve_the_terminal() {
        let mut widths = PanelWidths::default();
        for (side, min, max) in [(Side::Projects, 160., 480.), (Side::Inspector, 240., 640.)] {
            widths.resize(side, 0., 1600., 240., 320.);
            assert_eq!(
                if side == Side::Projects {
                    widths.projects
                } else {
                    widths.inspector
                },
                min
            );
            widths.resize(side, 5000., 1600., 240., 320.);
            assert_eq!(
                if side == Side::Projects {
                    widths.projects
                } else {
                    widths.inspector
                },
                max
            );
        }
        widths.resize(Side::Projects, 480., 900., 380., 320.);
        assert_eq!(widths.projects, 200.);
        widths.resize(Side::Inspector, 640., 900., 250., 320.);
        assert_eq!(widths.inspector, 330.);
    }
    #[test]
    fn collapse_restores_saved_width_and_double_click_resets_one_side() {
        let mut widths = PanelWidths {
            projects: 420.,
            inspector: 580.,
        };
        assert_eq!(widths.effective(1440., false, false, 320.), (0., 0.));
        assert_eq!(widths.effective(1440., true, true, 320.), (420., 580.));
        let (left, right) = widths.effective(800., true, true, 320.);
        assert_eq!((left, right), (240., 240.));
        assert!(800. - left - right >= 320.);
        assert_eq!(widths.projects, 420.);
        widths.reset(Side::Projects);
        assert_eq!(
            widths,
            PanelWidths {
                projects: PROJECT_WIDTH,
                inspector: 580.
            }
        );
        widths.reset(Side::Inspector);
        assert_eq!(widths, PanelWidths::default());
    }
}
