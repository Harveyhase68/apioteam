//! Serves received contents to isolated frames and images of the interface:
//! `content://localhost/page/<id>` and `content://localhost/image/<id>`.

use crate::commands::AppState;
use apioteam_core::http;
use tauri::http::{Request, Response, StatusCode, header};
use tauri::{Manager, Runtime, UriSchemeContext, UriSchemeResponder};
use uuid::Uuid;

/// Nothing in a page can run, submit, navigate or reach the application.
const ISOLATED: &str =
    "sandbox; default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:";
/// After the user allowed it, pictures, styles and fonts may come from the network.
const WITH_EXTERNAL: &str = "sandbox; default-src 'none'; style-src 'unsafe-inline' https: http:; \
                             img-src data: https: http:; font-src data: https: http:; media-src https: http:";

pub fn serve<R: Runtime>(
    context: UriSchemeContext<'_, R>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let app = AppState::clone(&context.app_handle().state::<AppState>());
    tauri::async_runtime::spawn(async move {
        let uri = request.uri();
        let mut path = uri.path().trim_start_matches('/').split('/');
        let (kind, id) =
            (path.next().unwrap_or_default(), path.next().and_then(|id| id.parse::<Uuid>().ok()));
        let answer = match (kind, id) {
            ("page", Some(id)) => {
                let policy = if uri.query() == Some("external") { WITH_EXTERNAL } else { ISOLATED };
                let page = app.read(move |db| http::page(db, id)).await.ok();
                page.map(|page| (page.into_bytes(), "text/html; charset=utf-8", policy))
            }
            ("image", Some(id)) => {
                let image = app.read(move |db| http::image(db, id)).await.ok();
                image.map(|(data, kind)| (data, kind, ISOLATED))
            }
            _ => None,
        };
        let (status, (data, kind, policy)) = match answer {
            Some(answer) => (StatusCode::OK, answer),
            None => (StatusCode::NOT_FOUND, (Vec::new(), "text/plain", ISOLATED)),
        };
        let response = Response::builder()
            .status(status)
            .header(header::CONTENT_TYPE, kind)
            .header(header::CONTENT_SECURITY_POLICY, policy)
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
            .header(header::REFERRER_POLICY, "no-referrer")
            .header(header::CACHE_CONTROL, "no-store")
            .body(data)
            .unwrap_or_default();
        responder.respond(response);
    });
}
