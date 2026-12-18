//! The site's own static files under `/static`, with cache headers and versioned URLs.
//!
//! Templates link a file with `static_url("x.js")`, which adds `?v=` and the file's
//! modification time. A versioned URL can be cached for a year: when the file changes,
//! its URL changes too, so the browser fetches the new one at once.

use axum::{
    Router,
    extract::Request,
    http::{
        HeaderValue, StatusCode,
        header::{CACHE_CONTROL, COOKIE, SET_COOKIE},
    },
    middleware::Next,
    response::Response,
};
use minijinja::Value;
use std::{path::Path, time::UNIX_EPOCH};
use tower_http::services::ServeDir;

/// Directory the static files are served from, relative to the working directory.
#[cfg(not(test))]
pub const STATIC_DIR: &str = "static";

/// Tests run in `vzdv-site/`, which has no `static/`, so tests through the real router
/// serve the repo's own files.
#[cfg(test)]
pub const STATIC_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../static");

/// A versioned URL never changes its content, so any cache may keep it for a year.
const VERSIONED_PUBLIC: &str = "public, max-age=31536000, immutable";

/// The same, kept out of shared caches, for a response that could carry a cookie.
const VERSIONED_PRIVATE: &str = "private, max-age=31536000, immutable";

/// An unversioned URL is revalidated every time (`If-Modified-Since`, then a 304),
/// so an old link never shows a stale file.
const UNVERSIONED: &str = "no-cache";

/// Routes serving the files in `dir` under `/static`, with their `Cache-Control`.
pub fn router<S: Clone + Send + Sync + 'static>(dir: impl AsRef<Path>) -> Router<S> {
    Router::new()
        .nest_service("/static", ServeDir::new(dir))
        .layer(axum::middleware::from_fn(cache_control))
}

/// Whether the query string has a non-empty `v=` pair.
fn is_versioned(query: Option<&str>) -> bool {
    query.is_some_and(|query| {
        query
            .split('&')
            .any(|pair| pair.strip_prefix("v=").is_some_and(|v| !v.is_empty()))
    })
}

/// Set `Cache-Control` on successful (2xx) and 304 responses; anything else is left alone.
///
/// Since #70, `/static` sits outside the session layers (`endpoints::static_files` in
/// `load_router`), so no response here sets a cookie. A request `Cookie` or a response
/// `Set-Cookie` still makes a versioned response `private`, as a cheap guard: should a
/// layer outside this one ever add a cookie, no shared cache may store it.
async fn cache_control(request: Request, next: Next) -> Response {
    let versioned = is_versioned(request.uri().query());
    let has_cookie = request.headers().contains_key(COOKIE);
    let mut response = next.run(request).await;
    let status = response.status();
    if !(status.is_success() || status == StatusCode::NOT_MODIFIED) {
        return response;
    }
    let policy = if !versioned {
        UNVERSIONED
    } else if has_cookie || response.headers().contains_key(SET_COOKIE) {
        VERSIONED_PRIVATE
    } else {
        VERSIONED_PUBLIC
    };
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static(policy));
    response
}

/// The URL of a static file, versioned by its modification time.
///
/// One `stat` per link per render, with no cache, so `just deploy-static` takes effect
/// at once without restarting the site.
pub fn static_url(path: String) -> String {
    static_url_in(Path::new(STATIC_DIR), &path)
}

/// Template function `static_url`: [`static_url`] as a safe string, so templates that
/// escape HTML (the `ids/` ones) keep its slashes instead of writing `&#x2f;`. The paths
/// are the templates' own literals.
pub fn static_url_function(path: String) -> Value {
    Value::from_safe_string(static_url(path))
}

/// `/static/{path}?v={mtime}`, the modification time in seconds since the epoch, in hex.
/// If the file or its time cannot be read, plain `/static/{path}` (then sent `no-cache`).
fn static_url_in(dir: &Path, path: &str) -> String {
    let modified = std::fs::metadata(dir.join(path))
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    match modified {
        Some(since_epoch) => format!("/static/{path}?v={:x}", since_epoch.as_secs()),
        None => format!("/static/{path}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        UNVERSIONED, VERSIONED_PRIVATE, VERSIONED_PUBLIC, router, static_url_function,
        static_url_in,
    };
    use axum::{
        body::Body,
        http::{
            Request, Response, StatusCode,
            header::{CACHE_CONTROL, COOKIE, ETAG, HeaderName, IF_MODIFIED_SINCE, LAST_MODIFIED},
        },
    };
    use std::{
        fs::{self, File},
        path::{Path, PathBuf},
        time::{Duration, UNIX_EPOCH},
    };
    use tower::ServiceExt;

    /// A temporary directory holding `ids_page.js`, removed when dropped.
    struct TempStatic(PathBuf);

    impl TempStatic {
        fn new(test: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("vzdv-static-{}-{test}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("ids_page.js"), "console.log('ids');\n").unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempStatic {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    async fn get(dir: &Path, uri: &str, header: Option<(&str, &str)>) -> Response<Body> {
        let mut request = Request::builder().uri(uri);
        if let Some((name, value)) = header {
            request = request.header(name, value);
        }
        router::<()>(dir)
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap()
    }

    fn header(response: &Response<Body>, name: HeaderName) -> Option<&str> {
        response.headers().get(name).map(|v| v.to_str().unwrap())
    }

    #[tokio::test]
    async fn versioned_url_is_cached_for_a_year() {
        let dir = TempStatic::new("versioned");
        let url = static_url_in(dir.path(), "ids_page.js");
        assert!(url.starts_with("/static/ids_page.js?v="), "{url}");

        let response = get(dir.path(), &url, None).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(header(&response, CACHE_CONTROL), Some(VERSIONED_PUBLIC));
        assert!(
            response.headers().contains_key(LAST_MODIFIED) || response.headers().contains_key(ETAG)
        );

        // a request with a cookie stays out of shared caches (the guard in `cache_control`)
        let response = get(dir.path(), &url, Some((COOKIE.as_str(), "id=abc"))).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(header(&response, CACHE_CONTROL), Some(VERSIONED_PRIVATE));
    }

    #[tokio::test]
    async fn unversioned_url_is_revalidated() {
        let dir = TempStatic::new("unversioned");
        let response = get(dir.path(), "/static/ids_page.js", None).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(header(&response, CACHE_CONTROL), Some(UNVERSIONED));
        let last_modified = header(&response, LAST_MODIFIED).unwrap().to_string();

        let response = get(
            dir.path(),
            "/static/ids_page.js",
            Some((IF_MODIFIED_SINCE.as_str(), &last_modified)),
        )
        .await;
        assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(header(&response, CACHE_CONTROL), Some(UNVERSIONED));

        let response = get(dir.path(), "/static/missing.js", None).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(header(&response, CACHE_CONTROL), None);
    }

    #[test]
    fn version_follows_the_modification_time() {
        let dir = TempStatic::new("version");
        let file = File::options()
            .write(true)
            .open(dir.path().join("ids_page.js"))
            .unwrap();

        file.set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000))
            .unwrap();
        let before = static_url_in(dir.path(), "ids_page.js");
        assert_eq!(before, "/static/ids_page.js?v=f4240");

        file.set_modified(UNIX_EPOCH + Duration::from_secs(1_000_060))
            .unwrap();
        let after = static_url_in(dir.path(), "ids_page.js");
        assert_eq!(after, "/static/ids_page.js?v=f427c");
        assert_ne!(before, after);

        assert_eq!(
            static_url_in(dir.path(), "missing.js"),
            "/static/missing.js"
        );
    }

    /// A template that escapes HTML still gets a plain URL, not `&#x2f;static&#x2f;`.
    #[test]
    fn static_url_is_not_escaped_in_html_templates() {
        let mut env = minijinja::Environment::new();
        env.set_auto_escape_callback(|_| minijinja::AutoEscape::Html);
        env.add_function("static_url", static_url_function);
        let html = env
            .render_str(
                r#"<script src="{{ static_url('missing.js') }}"></script>"#,
                (),
            )
            .unwrap();
        assert_eq!(html, r#"<script src="/static/missing.js"></script>"#);
    }

    /// Every template links its static files through `static_url`, so every link is
    /// versioned: no line of a template may hold `/static/` itself.
    #[test]
    fn every_template_links_static_files_through_static_url() {
        fn walk(root: &Path, dir: &Path, found: &mut Vec<String>) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(root, &path, found);
                    continue;
                }
                let text = fs::read_to_string(&path).unwrap();
                for (i, line) in text.lines().enumerate() {
                    if line.contains("/static/") {
                        let file = path.strip_prefix(root).unwrap().display();
                        found.push(format!("{file}:{}: {}", i + 1, line.trim()));
                    }
                }
            }
        }
        let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/templates"));
        let mut found = Vec::new();
        walk(root, root, &mut found);
        assert!(
            found.is_empty(),
            "link these through static_url:\n{}",
            found.join("\n")
        );
    }
}
