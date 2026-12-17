use crate::geometry::rvec2;
use raylib::{
    color::Color,
    drawing::RaylibDraw,
    math::Vector2,
};

/// Chrome icons are drawn from paths, not magnified from Raygui's 16px bitmap.
#[derive(Clone, Copy)]
pub(crate) enum Icon {
    Pencil,
    Eraser,
    Text,
    Cursor,
    Eyedropper,
    Undo,
    Redo,
    Tools,
    Target,
    Help,
    Clean,
    ZoomOut,
    ZoomIn,
    AddLocation,
    Star,
    StarFilled,
    Close,
}

impl Icon {
    pub(crate) fn draw<D: RaylibDraw>(self, d: &mut D, center: Vector2, ink: Color) {
        let line = |d: &mut D, points: &[(f32, f32)]| {
            for pair in points.windows(2) {
                let [from, to] = pair else { unreachable!() };
                d.draw_line_ex(
                    center + rvec2(from.0, from.1),
                    center + rvec2(to.0, to.1),
                    2.0,
                    ink,
                );
            }
        };
        let ring = |d: &mut D, x: f32, y: f32, radius: f32| {
            d.draw_ring(
                center + rvec2(x, y),
                radius - 1.0,
                radius + 1.0,
                0.0,
                360.0,
                32,
                ink,
            );
        };
        use Icon::*;
        match self {
            Star | StarFilled => {
                let points = [
                    (0., -8.), (-2.5, -2.5), (-8.5, -2.), (-4., 2.), (-5.5, 8.),
                    (0., 5.), (5.5, 8.), (4., 2.), (8.5, -2.), (2.5, -2.5), (0., -8.),
                ];
                if matches!(self, StarFilled) {
                    let vertices: Vec<_> = std::iter::once(center)
                        .chain(points.map(|(x, y)| center + rvec2(x, y)))
                        .collect();
                    d.draw_triangle_fan(&vertices, ink);
                }
                line(d, &points);
            }
            Pencil => {
                line(
                    d,
                    &[
                        (-9., 9.),
                        (-7., 2.),
                        (4., -9.),
                        (9., -4.),
                        (-2., 7.),
                        (-9., 9.),
                    ],
                );
                line(d, &[(1., -6.), (6., -1.)]);
            }
            Eraser => {
                line(
                    d,
                    &[
                        (-3., 8.),
                        (-9., 2.),
                        (1., -8.),
                        (9., 0.),
                        (1., 8.),
                        (-3., 8.),
                        (9., 8.),
                    ],
                );
                line(d, &[(-5., -2.), (3., 6.)]);
            }
            Text => {
                line(d, &[(-8., -8.), (8., -8.)]);
                line(d, &[(0., -8.), (0., 8.)]);
                line(d, &[(-4., 8.), (4., 8.)]);
            }
            Cursor => line(
                d,
                &[
                    (-7., -10.),
                    (8., 2.),
                    (2., 3.),
                    (4., 9.),
                    (1., 10.),
                    (-2., 4.),
                    (-7., 8.),
                    (-7., -10.),
                ],
            ),
            Eyedropper => {
                line(
                    d,
                    &[
                        (-7., 7.),
                        (-6., 3.),
                        (1., -4.),
                        (5., 0.),
                        (-2., 7.),
                        (-7., 7.),
                    ],
                );
                line(d, &[(-1., -6.), (7., 2.)]);
                line(
                    d,
                    &[
                        (1., -4.),
                        (4., -8.),
                        (7., -9.),
                        (10., -6.),
                        (9., -3.),
                        (5., 0.),
                    ],
                );
                d.draw_circle_v(center + rvec2(-9., 9.), 1.3, ink);
            }
            Undo | Redo => {
                let sign = if matches!(self, Undo) { 1.0 } else { -1.0 };
                line(d, &[(-4. * sign, -9.), (-9. * sign, -4.), (-4. * sign, 1.)]);
                line(
                    d,
                    &[
                        (-9. * sign, -4.),
                        (3. * sign, -4.),
                        (7. * sign, -2.),
                        (9. * sign, 2.),
                        (8. * sign, 6.),
                        (4. * sign, 8.),
                        (-4. * sign, 8.),
                    ],
                );
            }
            Tools => {
                for (y, x) in [(-7., 3.), (0., -4.), (7., 3.)] {
                    line(d, &[(-9., y), (9., y)]);
                    line(d, &[(x, y - 3.), (x, y + 3.)]);
                }
            }
            Target => {
                ring(d, 0., 0., 8.);
                ring(d, 0., 0., 3.);
            }
            Help => {
                ring(d, 0., 0., 9.);
                line(
                    d,
                    &[
                        (-3., -3.),
                        (-1., -5.),
                        (2., -5.),
                        (4., -3.),
                        (3., 0.),
                        (0., 2.),
                    ],
                );
                d.draw_circle_v(center + rvec2(0., 5.), 1.1, ink);
            }
            Clean => {
                for (x, y) in [(-1., -1.), (1., -1.), (-1., 1.), (1., 1.)] {
                    line(d, &[(x * 4., y * 9.), (x * 9., y * 9.), (x * 9., y * 4.)]);
                }
            }
            ZoomIn | ZoomOut => {
                ring(d, -2., -2., 6.5);
                line(d, &[(3., 3.), (9., 9.)]);
                line(d, &[(-5., -2.), (1., -2.)]);
                if matches!(self, ZoomIn) {
                    line(d, &[(-2., -5.), (-2., 1.)]);
                }
            }
            AddLocation => {
                ring(d, 0., 0., 9.);
                line(d, &[(-4., 0.), (4., 0.)]);
                line(d, &[(0., -4.), (0., 4.)]);
            }
            Close => {
                line(d, &[(-6., -6.), (6., 6.)]);
                line(d, &[(6., -6.), (-6., 6.)]);
            }
        }
    }
}
