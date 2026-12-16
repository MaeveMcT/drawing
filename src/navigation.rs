//! Navigation stays in double precision across input frames. Only project to
//! Raylib's f32 camera for drawing, hit testing and the existing save format.
use crate::geometry::Camera2D;
use raylib::math::{Rectangle, Vector2};

const LIMIT: f64 = 12.; // 1/4096x through 4096x
const STEPS_PER_OCTAVE: f64 = 5.;

pub(crate) struct Navigation {
    center: [f64; 2],
    level: f64,
    rotation: f64,
}

impl Navigation {
    pub fn from_camera(camera: &Camera2D) -> Self {
        let level = if camera.zoom.is_finite() && camera.zoom > 0. {
            f64::from(camera.zoom).log2().clamp(-LIMIT, LIMIT)
        } else {
            0.
        };
        Self {
            center: [camera.target.x.into(), camera.target.y.into()],
            level,
            rotation: f64::from(camera.rotation).to_radians(),
        }
    }

    pub fn project(&self, camera: &mut Camera2D) {
        camera.target = Vector2::new(self.center[0] as f32, self.center[1] as f32);
        camera.zoom = self.level.exp2() as f32;
    }

    pub fn jump(&mut self, target: Vector2) {
        self.center = [target.x.into(), target.y.into()];
    }

    pub fn reset_zoom(&mut self) {
        self.level = 0.;
    }

    // Convert a screen-space displacement to an unrotated world displacement.
    fn shift(&mut self, pixels: Vector2, scale: f64) {
        let (s, c) = self.rotation.sin_cos();
        let (x, y) = (f64::from(pixels.x), f64::from(pixels.y));
        self.center[0] += (x * c + y * s) * scale;
        self.center[1] += (y * c - x * s) * scale;
    }

    pub fn pan(&mut self, pixels: Vector2) {
        self.shift(pixels, (-self.level).exp2());
    }

    /// `anchor` is measured in pixels from the camera's screen offset.
    pub fn zoom(&mut self, steps: f64, anchor: Vector2) {
        if !steps.is_finite() {
            return;
        }
        let next = (self.level + steps / STEPS_PER_OCTAVE).clamp(-LIMIT, LIMIT);
        // Solve for the new center directly instead of subtracting two rounded
        // world positions. At either limit further steps produce zero motion.
        self.shift(anchor, (-self.level).exp2() - (-next).exp2());
        self.level = next;
    }

    pub fn fit(&mut self, objects: impl Iterator<Item = Rectangle>, screen: Vector2) {
        let mut min = [f64::INFINITY; 2];
        let mut max = [f64::NEG_INFINITY; 2];
        for b in objects {
            let (x, y) = (f64::from(b.x), f64::from(b.y));
            min[0] = min[0].min(x);
            min[1] = min[1].min(y);
            max[0] = max[0].max(x + f64::from(b.width));
            max[1] = max[1].max(y + f64::from(b.height));
        }
        if !min[0].is_finite() {
            self.center = [0.; 2];
            self.reset_zoom();
            return;
        }
        self.center = [(min[0] + max[0]) * 0.5, (min[1] + max[1]) * 0.5];
        let (s, c) = self.rotation.sin_cos();
        let (w, h) = (max[0] - min[0], max[1] - min[1]);
        let zx = (f64::from(screen.x) - 96.).max(1.) / (c.abs() * w + s.abs() * h);
        let zy = (f64::from(screen.y) - 160.).max(1.) / (s.abs() * w + c.abs() * h);
        self.level = zx.min(zy).log2().clamp(-LIMIT, LIMIT);
    }
}

pub fn label(zoom: f32) -> String {
    let percent = zoom * 100.;
    if percent < 0.1 {
        format!("{percent:.3}%")
    } else if percent < 1. {
        format!("{percent:.2}%")
    } else if percent < 10. {
        format!("{percent:.1}%")
    } else if percent >= 10000. {
        format!("{zoom:.0}x")
    } else {
        format!("{percent:.0}%")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{rrect, rvec2};

    #[test]
    fn cursor_anchor_survives_a_full_round_trip_and_saturates_without_drifting() {
        let mut camera = Camera2D {
            zoom: 1.,
            target: rvec2(12.25, -3.75),
            ..Default::default()
        };
        let mut nav = Navigation::from_camera(&camera);
        let anchor = rvec2(317, -141);
        let point = camera.target + anchor;
        for step in [-1., 1., -1.] {
            let count = if step > 0. { 120 } else { 60 };
            for _ in 0..count {
                nav.zoom(step, anchor);
                nav.project(&mut camera);
                let error = (point - camera.target) * camera.zoom - anchor;
                assert!(error.length() < 0.25, "{error:?}");
            }
            if camera.zoom == 4096. || camera.zoom == 1. / 4096. {
                let center = camera.target;
                nav.zoom(step * 1000., anchor);
                nav.project(&mut camera);
                assert_eq!(camera.target, center);
            }
        }
        assert_eq!(camera.zoom, 1.);
        assert_eq!(camera.target, rvec2(12.25, -3.75));
    }

    #[test]
    fn fractional_steps_and_pan_are_relative_to_scale() {
        for zoom in [0.001, 1., 1024.] {
            let mut camera = Camera2D {
                zoom,
                ..Default::default()
            };
            let mut nav = Navigation::from_camera(&camera);
            for _ in 0..20 {
                nav.zoom(0.25, Vector2::zero());
            }
            nav.pan(rvec2(100, 0));
            nav.project(&mut camera);
            assert_eq!(camera.zoom, zoom * 2.);
            assert!((camera.target.x * camera.zoom - 100.).abs() < 0.001);
        }
    }

    #[test]
    fn fit_centers_the_whole_document_and_recovers_on_an_empty_canvas() {
        let mut camera = Camera2D::default();
        let mut nav = Navigation::from_camera(&camera);
        nav.fit(
            [rrect(-50000, 10, 500, 50), rrect(49000, 30, 1000, 30)].into_iter(),
            rvec2(1096, 720),
        );
        nav.project(&mut camera);
        assert_eq!(camera.target, rvec2(0, 35));
        assert_eq!(camera.zoom, 0.01);
        nav.fit(std::iter::empty(), rvec2(480, 360));
        nav.project(&mut camera);
        assert_eq!(camera.zoom, 1.);
        assert_eq!(camera.target, Vector2::zero());
        assert_eq!(label(1. / 4096.), "0.024%");
        assert_eq!(label(4096.), "4096x");
    }
}
