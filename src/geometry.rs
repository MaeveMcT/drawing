use raylib::{
    ffi,
    math::{Rectangle, Vector2},
};

// raylib-rs 6 omits its Camera2D wrapper when linking a prebuilt library.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Camera2D {
    pub offset: Vector2,
    pub target: Vector2,
    pub rotation: f32,
    pub zoom: f32,
}

impl From<Camera2D> for ffi::Camera2D {
    fn from(camera: Camera2D) -> Self {
        Self {
            offset: camera.offset,
            target: camera.target,
            rotation: camera.rotation,
            zoom: camera.zoom,
        }
    }
}

// App geometry mixes integer screen pixels and floating-point world coordinates.
pub(crate) fn rvec2(x: impl Into<f64>, y: impl Into<f64>) -> Vector2 {
    Vector2::new(x.into() as f32, y.into() as f32)
}

pub(crate) fn rrect(
    x: impl Into<f64>,
    y: impl Into<f64>,
    width: impl Into<f64>,
    height: impl Into<f64>,
) -> Rectangle {
    Rectangle::new(
        x.into() as f32,
        y.into() as f32,
        width.into() as f32,
        height.into() as f32,
    )
}
