use super::*;
use raylib::color::Color;

fn ink(origin: f32, zoom: f32) -> Ink {
    Ink::new(
        Camera2D {
            target: V::new(origin, origin),
            zoom,
            ..Camera2D::default()
        },
        Rectangle::new(
            origin - 128. / zoom,
            origin - 128. / zoom,
            256. / zoom,
            256. / zoom,
        ),
        zoom,
    )
}

fn stroke(points: &[(f32, f32)]) -> Stroke {
    let mut stroke = Stroke::new(Color::BLACK, 10.);
    stroke
        .points
        .extend(points.iter().map(|&(x, y)| Point { x, y }));
    stroke
}

fn mesh(ink: &mut Ink, stroke: &Stroke, offset: V) -> Vec<V> {
    let mut vertices = Vec::new();
    ink.mesh(stroke, offset, |strip| {
        assert!(vertices.is_empty(), "expected one continuous strip");
        assert!(strip.iter().all(|v| v.x.is_finite() && v.y.is_finite()));
        vertices.extend_from_slice(strip);
    });
    vertices
}

// Test the same alternating winding as Raylib's DrawTriangleStrip. Back-facing
// and degenerate triangles cannot cover a missing piece of the stroke.
fn covered(strip: &[V], p: V) -> bool {
    let cross = |a: V, b: V| a.x * b.y - a.y * b.x;
    strip.windows(3).enumerate().any(|(i, t)| {
        let (a, b, c) = if i % 2 == 0 {
            (t[0], t[1], t[2])
        } else {
            (t[1], t[0], t[2])
        };
        cross(b - a, c - a) < 0.
            && [(a, b), (b, c), (c, a)]
                .iter()
                .all(|&(u, v)| cross(v - u, p - u) <= 0.0001)
    })
}

#[test]
fn max_zoom_remote_diagonal_has_continuous_ink_and_matches_move_preview() {
    let zoom = 4096.;
    let mut line = stroke(&[(0., 0.), (8., 8.), (16., 16.), (24., 24.)]);
    let expected = mesh(&mut ink(0., 1.), &line, V::zero());
    line.brush_size /= zoom;
    for p in &mut line.points {
        p.x /= zoom;
        p.y /= zoom;
    }
    let mut remote = ink(4096., zoom);
    assert_eq!(mesh(&mut remote, &line, V::new(4096., 4096.)), expected);
    for p in &mut line.points {
        p.x += 4096.;
        p.y += 4096.;
    }
    let strip = mesh(&mut remote, &line, V::zero());
    assert_eq!(strip, expected);
    for i in 0..=100 {
        let t = 8. + i as f32 * 0.08;
        for s in [-3., 0., 3.] {
            assert!(covered(&strip, V::new(t + s, t - s)));
        }
    }
}

#[test]
fn dots_duplicates_short_strokes_and_reversals_have_round_coverage() {
    let mut view = ink(0., 1.);
    for n in 1..=5 {
        let dot = mesh(&mut view, &stroke(&vec![(0., 0.); n]), V::zero());
        assert!(covered(&dot, V::new(0., 4.5)) && covered(&dot, V::new(4.5, 0.)));
        assert!(!covered(&dot, V::new(4., 4.)));
    }
    for y in [-20., 20.] {
        let mut turn = stroke(&[(-20., 0.), (0., 0.), (0., 0.), (0., y)]);
        turn.straight = true;
        let strip = mesh(&mut view, &turn, V::zero());
        assert!(covered(&strip, V::new(3., -3. * y.signum())));
        assert!(!covered(&strip, V::new(4., -4. * y.signum())));
    }
    let line = stroke(&[(-10., 0.), (10., 0.)]);
    let strip = mesh(&mut view, &line, V::zero());
    assert!(covered(&strip, V::new(-14., 0.)) && covered(&strip, V::new(14., 0.)));
    let mut turn = stroke(&[(-10., 0.), (10., 0.), (-10., 0.)]);
    turn.straight = true;
    assert!(covered(&mesh(&mut view, &turn, V::zero()), V::new(14., 0.)));
}

#[test]
fn curvature_drives_detail_and_offscreen_spans_emit_nothing() {
    let curve = stroke(&[(-10., 0.), (0., 10.), (10., 0.)]);
    let coarse = mesh(&mut ink(0., 1.), &curve, V::zero());
    let mut thin = curve.clone();
    thin.brush_size /= 10.;
    let fine = mesh(&mut ink(0., 10.), &thin, V::zero());
    assert!(fine.len() > coarse.len());
    for i in 0..=100 {
        let t = i as f32 / 100.;
        assert!(covered(&fine, V::new(200. * t - 100., 200. * t * (1. - t))));
    }
    let long = stroke(&(0..100_000).map(|x| (x as f32, 0.)).collect::<Vec<_>>());

    let mut view = ink(0., 1.);
    let visible = mesh(&mut view, &long, V::zero());
    assert!(visible.len() < 32);
    for x in 1..=128 {
        assert!(covered(&visible, V::new(x as f32, 0.)));
    }
    assert!(mesh(&mut view, &long, V::new(0., 500.)).is_empty());
}

#[test]
fn leaving_and_reentering_the_view_does_not_connect_disjoint_runs() {
    let path = stroke(&[
        (-100., 0.),
        (-100., 0.),
        (-100., 0.),
        (-100., 800.),
        (100., 800.),
        (100., 0.),
        (100., 0.),
        (100., 0.),
    ]);
    let mut runs = 0;
    ink(0., 1.).mesh(&path, V::zero(), |strip| {
        runs += 1;
        assert!(!covered(strip, V::new(0., 127.)));
        assert!(strip.iter().all(|v| v.x.abs() > 90.));
    });
    assert_eq!(runs, 2);
}
