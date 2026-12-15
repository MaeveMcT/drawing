use super::super::preview_files::asset_path;
use super::Source;
use raw_window_handle::{HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle};
use raylib::prelude::*;
use std::{
    borrow::Cow,
    fs::File,
    io::Read,
    num::NonZeroIsize,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        Arc,
    },
};
use url::Url;
use wry::{
    dpi::{PhysicalPosition, PhysicalSize},
    http::{Request, Response},
    NewWindowResponse, PermissionResponse, WebContext, WebView, WebViewBuilder,
    WebViewBuilderExtWindows,
};

// WebView2 maps each Wry protocol to a separate HTTPS origin. Don't share
// browser storage between previews of different local folders.
static NEXT_ORIGIN: AtomicU64 = AtomicU64::new(0);
const MAX_ASSET_BYTES: u64 = 32 * 1024 * 1024;

struct Parent(Win32WindowHandle);
impl HasWindowHandle for Parent {
    fn window_handle(&self) -> Result<WindowHandle<'_>, raw_window_handle::HandleError> {
        // The Raylib window owns this HWND and outlives the webview.
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(self.0)) })
    }
}

pub(super) struct Browser {
    web: WebView,
    frame: Option<Rectangle>,
    zoom: f32,
    measure: Arc<AtomicBool>,
    fit: Arc<AtomicU32>,
}

impl Browser {
    pub fn open(source: Source<'_>, rl: &mut RaylibHandle) -> Result<Self, &'static str> {
        let hwnd = NonZeroIsize::new(unsafe { rl.get_window_handle() } as isize)
            .ok_or("The whiteboard window is not available")?;
        let parent = Parent(Win32WindowHandle::new(hwnd));
        let local = matches!(source, Source::Html(_));
        let profile = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("Draw-app")
            .join(if local { "HtmlPreview" } else { "WebViews" });
        let mut context = WebContext::new(Some(profile));
        let builder = WebViewBuilder::new_with_web_context(&mut context)
            .with_incognito(local)
            // Keep WebView2's default security features enabled.
            .with_additional_browser_args("")
            .with_https_scheme(true)
            .with_visible(false)
            .with_focused(false)
            .with_devtools(false)
            .with_autoplay(false)
            .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
            .with_permission_handler(|_| PermissionResponse::Deny)
            .with_download_started_handler(|_, _| false);
        let measure = Arc::new(AtomicBool::new(false));
        let builder = match source {
            Source::Web(address) => {
                let url = crate::card::CardTarget::web_url(address).ok_or("Invalid link")?;
                builder
                    .with_navigation_handler(|url| crate::card::CardTarget::web_url(&url).is_some())
                    .with_url(url.as_str())
            }
            Source::Html(file) => {
                let root = file.parent().ok_or("Invalid HTML folder")?.to_owned();
                let id = NEXT_ORIGIN.fetch_add(1, Ordering::Relaxed);
                let scheme = format!("draw-preview-{}-{id}", std::process::id());
                let host = format!("{scheme}.localhost");
                let mut url =
                    Url::parse(&format!("{scheme}://localhost/")).expect("valid preview URL");
                url.path_segments_mut()
                    .expect("preview URL has a path")
                    .pop_if_empty()
                    .push(
                        file.file_name()
                            .and_then(|name| name.to_str())
                            .ok_or("Invalid HTML filename")?,
                    );
                let loaded = measure.clone();
                builder
                    .with_on_page_load_handler(move |event, _| {
                        loaded.store(
                            matches!(event, wry::PageLoadEvent::Finished),
                            Ordering::Relaxed,
                        );
                    })
                    .with_navigation_handler(move |url| {
                        Url::parse(&url).is_ok_and(|url| {
                            url.scheme() == "https"
                                && url.host_str() == Some(host.as_str())
                                && url.port().is_none()
                        })
                    })
                    .with_custom_protocol(scheme, move |_, req| serve(&root, req))
                    .with_url(url.as_str())
            }
        };
        let web = builder.build_as_child(&parent).map_err(|error| {
            log::warn!("Could not start WebView2: {error}");
            "Could not start the preview. Check that Microsoft Edge WebView2 Runtime is installed."
        })?;
        Ok(Self {
            web,
            frame: None,
            zoom: 1.,
            measure,
            fit: Arc::new(AtomicU32::new(1f32.to_bits())),
        })
    }

    pub fn reload(&mut self) -> Result<(), &'static str> {
        self.web
            .reload()
            .map_err(|_| "Could not reload the HTML preview")
    }

    pub fn position(
        &mut self,
        _rl: &mut RaylibHandle,
        frame: Option<Rectangle>,
        zoom: f32,
        fit: bool,
    ) -> bool {
        let measure = fit && frame.is_some() && self.measure.swap(false, Ordering::Relaxed);
        if measure {
            self.fit = Arc::new(AtomicU32::new(1f32.to_bits()));
        }
        let zoom = if fit {
            (zoom * f32::from_bits(self.fit.load(Ordering::Relaxed))).max(0.25)
        } else {
            zoom
        };
        if frame.is_some() && self.zoom != zoom {
            if self.web.zoom(zoom as f64).is_err() {
                return false;
            }
            self.zoom = zoom;
        }
        let result = if self.frame == frame {
            Ok(())
        } else if let Some(rect) = frame {
            self.web
                .set_bounds(wry::Rect {
                    position: PhysicalPosition::new(rect.x as i32, rect.y as i32).into(),
                    size: PhysicalSize::new(rect.width as u32, rect.height as u32).into(),
                })
                .and_then(|()| self.web.set_visible(true))
        } else {
            self.web.set_visible(false)
        };
        self.frame = frame;
        if measure {
            let factor = self.fit.clone();
            let _ = self
                .web
                .evaluate_script_with_callback(include_str!("fit.js"), move |value| {
                    if let Ok(scale) = value.parse::<f32>() {
                        if (0.4..=1.).contains(&scale) {
                            factor.store(scale.to_bits(), Ordering::Relaxed);
                        }
                    }
                });
        }
        result.is_ok()
    }
}

fn serve(root: &std::path::Path, req: Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let response = Response::builder()
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header("Content-Security-Policy", "default-src 'self' data: blob:; script-src 'self' 'unsafe-inline' 'unsafe-eval' blob:; style-src 'self' 'unsafe-inline'; object-src 'none'; worker-src 'none'; frame-ancestors 'self'; form-action 'self'");
    let missing = || {
        Response::builder()
            .status(404)
            .body(Cow::Borrowed(&b"File not found"[..]))
            .unwrap()
    };
    if req.method() != wry::http::Method::GET || req.uri().host() != Some("localhost") {
        return missing();
    }
    let Some(path) = asset_path(root, req.uri().path()) else {
        return missing();
    };
    let mut bytes = Vec::new();
    if File::open(&path)
        .and_then(|file| file.take(MAX_ASSET_BYTES + 1).read_to_end(&mut bytes))
        .is_err()
    {
        return missing();
    }
    if bytes.len() as u64 > MAX_ASSET_BYTES {
        return response
            .status(413)
            .body(Cow::Borrowed(&b"Preview asset is too large"[..]))
            .unwrap();
    }
    response
        .header(
            "Content-Type",
            mime_guess::from_path(path)
                .first_or_octet_stream()
                .essence_str(),
        )
        .body(Cow::Owned(bytes))
        .unwrap()
}
