use super::{Camera2D, Ink, Stroke, V};
use raylib::{color::Color, drawing::RaylibDraw, math::Rectangle};

// Cache in camera-relative framebuffer pixels. A small pan only translates
// the clipped vertices; never round them back through world coordinates.
const PAD: f32 = 256.;
pub(crate) struct WideMesh {
    target: V,
    zoom: f32,
    region: Rectangle,
    pub(super) solid: bool,
    pub(super) triangles: Vec<[V; 3]>,
}

impl WideMesh {
    pub(crate) fn build(ink: &mut Ink, stroke: &Stroke, frame: Rectangle) -> Self {
        let region = Rectangle::new(
            frame.x - PAD,
            frame.y - PAD,
            frame.width + 2. * PAD,
            frame.height + 2. * PAD,
        );
        let mut mesh = Self {
            target: ink.camera.target,
            zoom: ink.camera.zoom,
            region,
            solid: false,
            triangles: Vec::new(),
        };
        let view = ink.view;
        ink.view = Rectangle::new(
            mesh.target.x + region.x / mesh.zoom,
            mesh.target.y + region.y / mesh.zoom,
            region.width / mesh.zoom,
            region.height / mesh.zoom,
        );
        ink.mesh(stroke, V::zero(), |strip| {
            if mesh.solid {
                return;
            }
            if stroke.color.a == 255 && covers(strip, region) {
                mesh.solid = true;
                mesh.triangles.clear();
                return;
            }
            for (i, t) in strip.windows(3).enumerate() {
                // Match DrawTriangleStrip's alternating winding.
                let tri = [t[i % 2], t[1 - i % 2], t[2]];
                clip(tri, region, &mut mesh.triangles);
            }
        });
        ink.view = view;
        mesh
    }

    pub(crate) fn reusable(&self, camera: Camera2D, frame: Rectangle) -> bool {
        let d = (camera.target - self.target) * camera.zoom;
        self.zoom == camera.zoom
            && frame.x + d.x >= self.region.x
            && frame.y + d.y >= self.region.y
            && frame.x + frame.width + d.x <= self.region.x + self.region.width
            && frame.y + frame.height + d.y <= self.region.y + self.region.height
    }

    pub(crate) fn opaque(&self) -> bool {
        self.solid
    }

    pub(crate) fn draw(&self, drawing: &mut impl RaylibDraw, camera: Camera2D, color: Color) {
        let d = (self.target - camera.target) * camera.zoom;
        if self.solid {
            let mut r = self.region;
            r.x += d.x;
            r.y += d.y;
            drawing.draw_rectangle_rec(r, color);
        } else {
            for triangle in &self.triangles {
                drawing.draw_triangle_strip(&triangle.map(|p| p + d), color);
            }
        }
    }
}

// Internal strip edges cancel in pairs. If no boundary edge can touch the
// rectangle, signed coverage is constant throughout it. Negative winding
// guarantees at least one front-facing triangle, even at a self-intersection.
fn covers(strip: &[V], r: Rectangle) -> bool {
    if strip.len() < 4 {
        return false;
    }
    let half = V::new(r.width, r.height) * 0.5;
    let center = V::new(r.x, r.y) + half;
    let edge = |a: V, b: V| -> Option<i32> {
        let a = a - center;
        let b = b - center;
        let d = b - a;
        let cross = a.x * b.y - a.y * b.x;
        let outside = a.x.min(b.x) > half.x
            || a.x.max(b.x) < -half.x
            || a.y.min(b.y) > half.y
            || a.y.max(b.y) < -half.y
            || cross.abs() > d.x.abs() * half.y + d.y.abs() * half.x;
        outside.then_some({
            if a.y <= 0. && b.y > 0. && cross > 0. {
                1
            } else if b.y <= 0. && a.y > 0. && cross < 0. {
                -1
            } else {
                0
            }
        })
    };
    // Any contiguous substrip suffices. Tight turns can cross the frame
    // even when an earlier part of this same stroke already covers it.
    let mut winding = edge(strip[0], strip[1]);
    for i in (2..strip.len()).step_by(2) {
        let (a, b) = (strip[i], strip[i + 1]);
        winding = winding.and_then(|w| Some(w + edge(a, strip[i - 2])? + edge(strip[i - 1], b)?));
        // Closing this run reverses the new start edge, so subtract its
        // winding. A nonnegative closed run can't help any later run.
        if let Some(start) = edge(a, b) {
            if winding.is_some_and(|w| w < start) {
                return true;
            }
            winding = Some(start);
        }
    }
    false
}

// Sutherland-Hodgman: clipping a triangle against four planes adds at
// most four vertices. Intersect shared edges in a consistent direction.
fn clip(t: [V; 3], r: Rectangle, out: &mut Vec<[V; 3]>) {
    // Reject wholly offscreen triangles before running the polygon clipper.
    if t.iter().all(|p| p.x < r.x)
        || t.iter().all(|p| p.x > r.x + r.width)
        || t.iter().all(|p| p.y < r.y)
        || t.iter().all(|p| p.y > r.y + r.height)
    {
        return;
    }
    let mut src = [V::zero(); 7];
    let mut dst = src;
    src[..3].copy_from_slice(&t);
    let mut n = 3;
    for (x, bound, lower) in [
        (true, r.x, true),
        (true, r.x + r.width, false),
        (false, r.y, true),
        (false, r.y + r.height, false),
    ] {
        let axis = |v: V| if x { v.x } else { v.y };
        let inside = |v: V| {
            if lower {
                axis(v) >= bound
            } else {
                axis(v) <= bound
            }
        };
        let mut count = 0;
        let mut a = src[n - 1];
        for &b in &src[..n] {
            if inside(a) != inside(b) {
                let (p, q) = if inside(a) { (a, b) } else { (b, a) };
                // Long edges can span millions of framebuffer pixels.
                let f = (bound as f64 - axis(p) as f64) / (axis(q) as f64 - axis(p) as f64);
                let lerp = |a: f32, b: f32| (a as f64 + (b as f64 - a as f64) * f) as f32;
                dst[count] = if x {
                    V::new(bound, lerp(p.y, q.y))
                } else {
                    V::new(lerp(p.x, q.x), bound)
                };
                count += 1;
            }
            if inside(b) {
                dst[count] = b;
                count += 1;
            }
            a = b;
        }
        if count < 3 {
            return;
        }
        n = count;
        std::mem::swap(&mut src, &mut dst);
    }
    for i in 2..n {
        out.push([src[0], src[i - 1], src[i]]);
    }
}
