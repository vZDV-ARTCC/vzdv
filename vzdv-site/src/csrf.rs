//! The site's defence against cross-site request forgery.
//!
//! A request that can change something (every method but GET, HEAD, OPTIONS and TRACE)
//! must come from the site's own pages: its `Origin` must be the origin of the config's
//! `hosted_domain`. Without an `Origin`, the origin of its `Referer` must be. Without
//! either, it is refused if it carries the session cookie and accepted if it doesn't.
//!
//! Every browser the site supports sends `Origin` on a request that isn't a GET or HEAD,
//! form posts and htmx calls alike, so the site's own forms pass and a form or script on
//! another site (`training.zdvartcc.org` too, which `SameSite=Lax` treats as the same
//! site) is refused. A request with neither header and a session cookie can only come
//! from a browser too old to send `Origin` whose `Referer` was removed, so it is refused.
//! One with neither header and no session cookie is a client that isn't a browser, such
//! as vATIS posting to `/ids/vatis/submit`: it has no session to misuse.
//!
//! A per-session token in every form would do the same job, but needs every form, every
//! htmx call and every `fetch` on the site to carry it. This check covers every route,
//! including ones added later, with no change to the pages.

use axum::{
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use log::{error, warn};
use reqwest::Url;

/// The session cookie's name: tower-sessions' default, which `main` keeps.
const SESSION_COOKIE: &str = "id";

/// What a refused request gets.
const REFUSED_BODY: &str =
    "403 Forbidden: this request did not come from this site's own pages, so it was refused.";

/// The origin the site's pages are served from, such as `https://zdvartcc.org`, from the
/// config's `hosted_domain`. `None` when `hosted_domain` has no origin (it is empty or not
/// a URL); then only requests with neither header and no session cookie are accepted.
#[derive(Clone, Debug)]
pub struct SiteOrigin(Option<String>);

impl SiteOrigin {
    pub fn from_hosted_domain(hosted_domain: &str) -> Self {
        let origin = origin_of(hosted_domain);
        if origin.is_none() {
            error!(
                "hosted_domain {hosted_domain:?} is not a URL with a host, so every form on the site will be refused"
            );
        }
        Self(origin)
    }
}

/// The serialized origin of a URL (`scheme://host`, with the port if it isn't the
/// scheme's default), as browsers send it in `Origin`. `None` if it has none.
fn origin_of(url: &str) -> Option<String> {
    let origin = Url::parse(url.trim()).ok()?.origin();
    origin.is_tuple().then(|| origin.ascii_serialization())
}

/// Whether the request carries the session cookie.
fn has_session_cookie(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .any(|cookie| {
            cookie.trim().split_once('=').map(|(name, _)| name.trim()) == Some(SESSION_COOKIE)
        })
}

/// Why a request was refused.
#[derive(Debug, PartialEq)]
enum Refusal {
    /// Its `Origin` isn't the site's.
    Origin,
    /// It has no `Origin`, and its `Referer` isn't on the site.
    Referer,
    /// It has neither, and carries the session cookie.
    NoOriginOrReferer,
}

/// Whether a request may go on: `Err` says why not.
fn check(method: &Method, headers: &HeaderMap, site: &SiteOrigin) -> Result<(), Refusal> {
    if matches!(
        *method,
        Method::GET | Method::HEAD | Method::OPTIONS | Method::TRACE
    ) {
        return Ok(());
    }
    let is_site = |origin: Option<&str>| origin.is_some() && origin == site.0.as_deref();
    if let Some(origin) = headers.get(header::ORIGIN) {
        return if is_site(origin.to_str().ok()) {
            Ok(())
        } else {
            Err(Refusal::Origin)
        };
    }
    if let Some(referer) = headers.get(header::REFERER) {
        let origin = referer.to_str().ok().and_then(origin_of);
        return if is_site(origin.as_deref()) {
            Ok(())
        } else {
            Err(Refusal::Referer)
        };
    }
    if has_session_cookie(headers) {
        Err(Refusal::NoOriginOrReferer)
    } else {
        Ok(())
    }
}

/// Middleware: refuse, with 403, a request that can change something and didn't come
/// from the site's own pages (see the module's notes). It runs before the session is
/// loaded and before any body is read.
pub async fn same_origin_writes(
    State(site): State<SiteOrigin>,
    request: Request,
    next: Next,
) -> Response {
    match check(request.method(), request.headers(), &site) {
        Ok(()) => next.run(request).await,
        Err(refusal) => {
            let value_of = |name| request.headers().get(name).cloned();
            warn!(
                "Refused {} {} from outside the site ({refusal:?}): Origin {:?}, Referer {:?}",
                request.method(),
                request.uri().path(),
                value_of(header::ORIGIN),
                value_of(header::REFERER),
            );
            (StatusCode::FORBIDDEN, REFUSED_BODY).into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    const SITE: &str = "https://zdvartcc.org";

    fn site() -> SiteOrigin {
        SiteOrigin::from_hosted_domain("https://zdvartcc.org/")
    }

    fn headers(pairs: &[(header::HeaderName, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(name, HeaderValue::from_str(value).unwrap());
        }
        map
    }

    #[test]
    fn test_origin_of_hosted_domain() {
        for (hosted_domain, origin) in [
            ("https://zdvartcc.org", Some(SITE)),
            ("https://zdvartcc.org/", Some(SITE)),
            (" https://ZDVARTCC.org/some/path?x=1 ", Some(SITE)),
            ("https://zdvartcc.org:443/", Some(SITE)),
            ("http://localhost:3000/", Some("http://localhost:3000")),
            ("http://127.0.0.1:3157", Some("http://127.0.0.1:3157")),
            ("", None),
            ("zdvartcc.org", None),
            ("null", None),
            ("data:text/plain,x", None),
        ] {
            assert_eq!(
                SiteOrigin::from_hosted_domain(hosted_domain).0.as_deref(),
                origin,
                "{hosted_domain:?}"
            );
        }
    }

    #[test]
    fn test_safe_methods_always_pass() {
        let foreign = headers(&[
            (header::ORIGIN, "https://evil.example"),
            (header::COOKIE, "id=abc"),
        ]);
        for method in [Method::GET, Method::HEAD, Method::OPTIONS, Method::TRACE] {
            assert_eq!(check(&method, &foreign, &site()), Ok(()), "{method}");
            assert_eq!(
                check(&method, &HeaderMap::new(), &site()),
                Ok(()),
                "{method}"
            );
        }
    }

    #[test]
    fn test_origin_must_be_the_site() {
        let with_cookie = |origin| headers(&[(header::ORIGIN, origin), (header::COOKIE, "id=abc")]);
        for method in [Method::POST, Method::DELETE, Method::PUT, Method::PATCH] {
            assert_eq!(
                check(&method, &with_cookie(SITE), &site()),
                Ok(()),
                "{method}"
            );
            for origin in [
                "https://evil.example",
                "https://training.zdvartcc.org",
                "http://zdvartcc.org",
                "https://zdvartcc.org:8443",
                "https://zdvartcc.org.evil.example",
                "https://zdvartcc.org/",
                "null",
                "",
            ] {
                assert_eq!(
                    check(&method, &with_cookie(origin), &site()),
                    Err(Refusal::Origin),
                    "{method} {origin:?}"
                );
            }
        }
        // a foreign Origin isn't saved by a Referer on the site, or by having no cookie
        let foreign = headers(&[
            (header::ORIGIN, "https://evil.example"),
            (
                header::REFERER,
                "https://zdvartcc.org/admin/visitor_applications",
            ),
        ]);
        assert_eq!(
            check(&Method::POST, &foreign, &site()),
            Err(Refusal::Origin)
        );
    }

    #[test]
    fn test_referer_without_origin() {
        let with_referer =
            |referer| headers(&[(header::REFERER, referer), (header::COOKIE, "id=abc")]);
        for referer in [
            "https://zdvartcc.org/admin/visitor_applications",
            "https://zdvartcc.org/",
            "https://zdvartcc.org",
        ] {
            assert_eq!(
                check(&Method::POST, &with_referer(referer), &site()),
                Ok(()),
                "{referer}"
            );
        }
        for referer in [
            "https://training.zdvartcc.org/",
            "https://evil.example/https://zdvartcc.org/",
            "http://zdvartcc.org/",
            "not a url",
        ] {
            assert_eq!(
                check(&Method::POST, &with_referer(referer), &site()),
                Err(Refusal::Referer),
                "{referer}"
            );
        }
    }

    #[test]
    fn test_neither_header() {
        for cookie in ["id=abc", "theme=dark; id=abc", "theme=dark;id=abc ; x=1"] {
            let request = headers(&[(header::COOKIE, cookie)]);
            assert_eq!(
                check(&Method::POST, &request, &site()),
                Err(Refusal::NoOriginOrReferer),
                "{cookie}"
            );
        }
        // no session cookie: a client that isn't a browser, such as vATIS
        for request in [
            HeaderMap::new(),
            headers(&[(header::COOKIE, "theme=dark; idx=1; xid=2")]),
            headers(&[(header::AUTHORIZATION, "Bearer x")]),
        ] {
            assert_eq!(
                check(&Method::POST, &request, &site()),
                Ok(()),
                "{request:?}"
            );
        }
    }

    /// Without a usable `hosted_domain`, nothing with either header gets through.
    #[test]
    fn test_no_site_origin() {
        let nowhere = SiteOrigin::from_hosted_domain("");
        for origin in ["null", "", SITE] {
            let request = headers(&[(header::ORIGIN, origin)]);
            assert_eq!(
                check(&Method::POST, &request, &nowhere),
                Err(Refusal::Origin),
                "{origin:?}"
            );
        }
        let request = headers(&[(header::REFERER, "https://zdvartcc.org/")]);
        assert_eq!(
            check(&Method::POST, &request, &nowhere),
            Err(Refusal::Referer)
        );
        assert_eq!(check(&Method::POST, &HeaderMap::new(), &nowhere), Ok(()));
    }
}
