//! Stroke vertices are in framebuffer pixels relative to the camera target.
//! Never add tiny normal offsets to large world coordinates.
use crate::document::{Point, Stroke};
use crate::geometry::{rvec2, Camera2D};
use raylib::drawing::RaylibDraw;
use raylib::math::{Rectangle, Vector2 as V};
use std::f32::consts::FRAC_PI_2;

mod wide;
pub(super) use wide::WideMesh;
#[cfg(test)]
mod tests;

const ERROR: f32 = 0.25; // pixels

pub(super) struct Ink {
    pub(super) camera: Camera2D,
    pub(super) logical_zoom: f32,
    view: Rectangle,
    path: Vec<V>,
    strip: Vec<V>,
}

impl Ink {
    pub fn new(camera: Camera2D, view: Rectangle, logical_zoom: f32) -> Self {
        Self {
            camera,
            logical_zoom,
            view,
            path: Vec::new(),
            strip: Vec::new(),
        }
    }

    pub fn project(&self, pos: V, offset: V) -> V {
        (pos - self.camera.target + offset) * self.camera.zoom
    }

    pub fn rebased_camera(&self) -> Camera2D {
        Camera2D {
            target: V::zero(),
            zoom: 1.,
            ..self.camera
        }
    }

    pub fn draw(&mut self, drawing: &mut impl RaylibDraw, stroke: &Stroke, offset: V) {
        self.mesh(stroke, offset, |vertices| {
            drawing.draw_triangle_strip(vertices, stroke.color)
        });
    }

    fn mesh(&mut self, stroke: &Stroke, offset: V, mut emit: impl FnMut(&[V])) {
        let Camera2D { target, zoom, .. } = self.camera;
        let r = stroke.brush_size * zoom * 0.5;
        if !r.is_finite() || r <= 0. {
            return;
        }
        let project = |p: &Point| {
            rvec2(
                p.x as f64 - target.x as f64 + offset.x as f64,
                p.y as f64 - target.y as f64 + offset.y as f64,
            ) * zoom
        };
        let margin = r + 2.;
        let min = (V::new(self.view.x, self.view.y) - target) * zoom - V::new(margin, margin);
        let max = min
            + V::new(self.view.width, self.view.height) * zoom
            + V::new(2. * margin, 2. * margin);
        let mut builder = Builder {
            min,
            max,
            radius: r,
            path: &mut self.path,
            strip: &mut self.strip,
            emit: &mut emit,
        };
        let points = &stroke.points;
        if stroke.straight || points.len() < 3 {
            for p in points {
                builder.push(project(p));
            }
        } else if points.len() == 3 {
            let a = project(&points[0]);
            let b = project(&points[1]);
            let c = project(&points[2]);
            builder.curve(
                [a, (a + b * 2.) * (1. / 3.), (c + b * 2.) * (1. / 3.), c],
                0,
            );
        } else {
            // Convert each uniform cubic B-spline span to a Bezier, preserving
            // the original Raylib centerline (including its endpoint convention).
            // Reject whole blocks before converting individual spans. Adjacent
            // blocks share three controls, but never draw the same span twice.
            const BLOCK: usize = 64;
            for start in (0..points.len() - 3).step_by(BLOCK) {
                let block = &points[start..points.len().min(start + BLOCK + 3)];
                if block.len() > 16
                    && (block.iter().all(|p| project(p).x < min.x)
                        || block.iter().all(|p| project(p).x > max.x)
                        || block.iter().all(|p| project(p).y < min.y)
                        || block.iter().all(|p| project(p).y > max.y))
                {
                    builder.flush();
                    continue;
                }
                let (mut a, mut b, mut c) =
                    (project(&block[0]), project(&block[1]), project(&block[2]));
                for d in block[3..].iter().map(project) {
                    builder.curve(
                        [
                            (a + b * 4. + c) * (1. / 6.),
                            (b * 2. + c) * (1. / 3.),
                            (b + c * 2.) * (1. / 3.),
                            (b + c * 4. + d) * (1. / 6.),
                        ],
                        0,
                    );
                    (a, b, c) = (b, c, d);
                }
            }
        }
        builder.flush();
    }
}

struct Builder<'a, F> {
    min: V,
    max: V,
    radius: f32,
    path: &'a mut Vec<V>,
    strip: &'a mut Vec<V>,
    emit: &'a mut F,
}

fn dot(a: V, b: V) -> f32 {
    a.x * b.x + a.y * b.y
}
fn length2(v: V) -> f32 {
    dot(v, v)
}

impl<F: FnMut(&[V])> Builder<'_, F> {
    fn push(&mut self, p: V) {
        if self
            .path
            .last()
            .is_some_and(|&q| length2(p - q) <= 0.001 * 0.001)
        {
            return;
        }
        // Long ruler-straight runs need just their endpoints. Keep reversals.
        if let [.., a, b] = self.path.as_mut_slice() {
            let u = *b - *a;
            let v = p - *b;
            if u.x * v.y == u.y * v.x && dot(u, v) > 0. {
                *b = p;
                return;
            }
        }
        self.path.push(p);
    }

    fn curve(&mut self, controls: [V; 4], depth: u8) {
        // The curve stays inside its control hull. Break the strip across
        // rejected spans so re-entry never draws a chord across the viewport.
        if controls.iter().all(|p| p.x < self.min.x)
            || controls.iter().all(|p| p.y < self.min.y)
            || controls.iter().all(|p| p.x > self.max.x)
            || controls.iter().all(|p| p.y > self.max.y)
        {
            self.flush();
            return;
        }
        let [a, b, c, d] = controls;
        // Linear interpolation error <= max |B''| / 8. Also catches loops
        // and reversals where the distance to the chord alone would be zero.
        let bend = length2(a - b * 2. + c).max(length2(b - c * 2. + d));
        if depth >= 16 || bend <= ERROR * ERROR {
            self.push(a);
            self.push(d);
            return;
        }
        let ab = (a + b) * 0.5;
        let bc = (b + c) * 0.5;
        let cd = (c + d) * 0.5;
        let left = (ab + bc) * 0.5;
        let right = (bc + cd) * 0.5;
        let mid = (left + right) * 0.5;
        self.curve([a, ab, left, mid], depth + 1);
        self.curve([mid, right, cd, d], depth + 1);
    }

    fn flush(&mut self) {
        if self.path.is_empty() {
            return;
        }
        let r = self.radius;
        // Bound the sagitta of circular arcs, with a hard ceiling for huge brushes.
        let step = (8. * ERROR / r)
            .sqrt()
            .clamp(FRAC_PI_2 / 256., FRAC_PI_2 / 2.);
        let mut normal = V::new(0., -1.);
        let mut previous_len: f32 = 0.;
        for (i, pair) in self.path.windows(2).enumerate() {
            let p = pair[0];
            let v = pair[1] - p;
            let len = length2(v).sqrt();
            let next = V::new(v.y, -v.x) * len.recip();
            if i == 0 {
                cap(self.strip, p, next, r, step, true);
            } else {
                let cos = dot(normal, next).clamp(-1., 1.);
                let sin = normal.x * next.y - normal.y * next.x;
                // Share the inner intersection unless it would extend past
                // half a segment. At tight reversals pivot around p instead.
                let tight =
                    cos < -0.9999 || 2. * r * sin.abs() > previous_len.min(len) * (1. + cos);
                let miter = if tight {
                    V::zero()
                } else {
                    (normal + next) * (r / (1. + cos))
                };
                if !tight && length2(miter) <= (r + ERROR) * (r + ERROR) {
                    self.strip.extend([p + miter, p - miter]);
                } else {
                    if tight {
                        self.strip.extend([p + normal * r, p - normal * r]);
                    }
                    let angle = sin.atan2(cos);
                    let n = ((angle.abs() / step).ceil() as usize).max(1);
                    for j in 0..=n {
                        let (s, c) = (angle * j as f32 / n as f32).sin_cos();
                        let arc = (normal * c + V::new(-normal.y, normal.x) * s) * r;
                        self.strip.extend(if angle > 0. {
                            [p + arc, p - miter]
                        } else {
                            [p + miter, p - arc]
                        });
                    }
                    if tight {
                        self.strip.extend([p + next * r, p - next * r]);
                    }
                }
            }
            normal = next;
            previous_len = len;
        }
        if self.path.len() == 1 {
            cap(self.strip, self.path[0], normal, r, step, true);
        }
        cap(
            self.strip,
            *self.path.last().unwrap(),
            normal,
            r,
            step,
            false,
        );
        (self.emit)(self.strip);
        self.path.clear();
        self.strip.clear();
    }
}

fn cap(strip: &mut Vec<V>, p: V, normal: V, r: f32, step: f32, start: bool) {
    let n = (FRAC_PI_2 / step).ceil() as usize;
    let tangent = V::new(-normal.y, normal.x) * if start { -r } else { r };
    for i in 0..=n {
        let j = if start { n - i } else { i };
        let (s, c) = (FRAC_PI_2 * j as f32 / n as f32).sin_cos();
        let center = p + tangent * s;
        let side = normal * (r * c);
        strip.extend([center + side, center - side]);
    }
}
