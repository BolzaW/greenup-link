use axum::{http::header::CONTENT_TYPE, response::Html, routing::get, Router};
use std::sync::OnceLock;

const STATIC_ASSETS: &[(&str, &str, &[u8])] = &[
    (
        "/favicon.ico",
        "image/x-icon",
        include_bytes!("../web/favicon.ico"),
    ),
    (
        "/manifest.json",
        "application/manifest+json; charset=utf-8",
        include_bytes!("../web/manifest.json"),
    ),
    (
        "/icons/icon-192.png",
        "image/png",
        include_bytes!("../web/icons/icon-192.png"),
    ),
    (
        "/icons/icon-512.png",
        "image/png",
        include_bytes!("../web/icons/icon-512.png"),
    ),
    (
        "/icons/apple-touch-icon.png",
        "image/png",
        include_bytes!("../web/icons/apple-touch-icon.png"),
    ),
    (
        "/locales/fr.json",
        "application/json",
        include_bytes!("../locales/fr.json"),
    ),
    (
        "/locales/en.json",
        "application/json",
        include_bytes!("../locales/en.json"),
    ),
    (
        "/css/style.css",
        "text/css; charset=utf-8",
        include_bytes!("../web/css/style.css"),
    ),
    (
        "/js/dom.js",
        "application/javascript; charset=utf-8",
        include_bytes!("../web/js/dom.js"),
    ),
    (
        "/js/i18n.js",
        "application/javascript; charset=utf-8",
        include_bytes!("../web/js/i18n.js"),
    ),
    (
        "/js/linky.js",
        "application/javascript; charset=utf-8",
        include_bytes!("../web/js/linky.js"),
    ),
    (
        "/js/controls.js",
        "application/javascript; charset=utf-8",
        include_bytes!("../web/js/controls.js"),
    ),
    (
        "/js/visuals.js",
        "application/javascript; charset=utf-8",
        include_bytes!("../web/js/visuals.js"),
    ),
    (
        "/js/api.js",
        "application/javascript; charset=utf-8",
        include_bytes!("../web/js/api.js"),
    ),
    (
        "/js/console.js",
        "application/javascript; charset=utf-8",
        include_bytes!("../web/js/console.js"),
    ),
    (
        "/js/sessions.js",
        "application/javascript; charset=utf-8",
        include_bytes!("../web/js/sessions.js"),
    ),
    (
        "/js/config.js",
        "application/javascript; charset=utf-8",
        include_bytes!("../web/js/config.js"),
    ),
    (
        "/js/main.js",
        "application/javascript; charset=utf-8",
        include_bytes!("../web/js/main.js"),
    ),
];

/// GET /
pub(super) async fn serve_ui() -> Html<&'static str> {
    static RENDERED_HTML: OnceLock<String> = OnceLock::new();
    let html = RENDERED_HTML.get_or_init(|| {
        include_str!("../web/index.html").replace("__GREENUP_VER__", env!("CARGO_PKG_VERSION"))
    });
    Html(html.as_str())
}

pub(super) fn register_asset_routes(mut router: Router) -> Router {
    router = router.route("/", get(serve_ui));
    for &(path, content_type, bytes) in STATIC_ASSETS {
        router = router.route(
            path,
            get(move || async move { ([(CONTENT_TYPE, content_type)], bytes) }),
        );
    }
    router
}
