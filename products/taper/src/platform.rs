//! The public API host (api.sntiq.com without /kerf) as one Rust server: the service index,
//! health, documentation pages and assets, and the Taper routes under /taper. It answers like
//! the retired Python service (FastAPI/Starlette): the same paths, methods, status codes, error
//! bodies, redirects, CORS preflight and cache headers.
//! The static pages are the Python renderer's output (src/platform/, see manifest.json).
use crate::GraphCache;
use sntiq_taper::{ROUTES, query_scope, request, store::Store};
use std::{borrow::Cow, io, path::Path, sync::Arc, sync::OnceLock};
use tiny_http::{Header, Method, Request, Response, StatusCode};
mod cors;
use cors::header;

const CSS_HREF: &str = "/assets/sntiq-api.8b3a03c8bb.css";
const PREVIOUS_CSS_HREF: &str = "/assets/sntiq-api.368e603c02.css";
const JS_HREF: &str = "/assets/sntiq-api.8b3a03c8bb.js";
const PREVIOUS_JS_HREF: &str = "/assets/sntiq-api.368e603c02.js";
const FACTS: &str = "@@TAPER_FACTS@@";
const UNAVAILABLE: &str = "Dataset counts are currently unavailable.";
const NOT_FOUND: &[u8] = br#"{"detail":"Not Found"}"#;
const NOT_ALLOWED: &[u8] = br#"{"detail":"Method Not Allowed"}"#;
const JSON: &str = "application/json";
const HTML: &str = "text/html; charset=utf-8";
/// The services this host answers for itself, as /health names them.
const SERVICES: &str = r#"{"status":"ok","services":{"taper":"ok"}}"#;
const IMMUTABLE: &str = "public, max-age=31536000, immutable";
/// (file name, bytes, ETag and Last-Modified the Python FileResponse sent for the deployed file)
const FONTS: [(&str, &[u8], &str, &str); 4] = [
    (
        "InterVariable.woff2",
        include_bytes!("platform/fonts/InterVariable.woff2"),
        "\"1b8132d803a4e8647e963e8f917be42f\"",
        "Tue, 24 Nov 2026 19:05:58 GMT",
    ),
    (
        "InterVariable-Italic.woff2",
        include_bytes!("platform/fonts/InterVariable-Italic.woff2"),
        "\"8e4a5bf542bf6b5663d972738123a146\"",
        "Tue, 24 Nov 2026 19:05:58 GMT",
    ),
    (
        "IBMPlexMono-Regular-latin.woff2",
        include_bytes!("platform/fonts/IBMPlexMono-Regular-latin.woff2"),
        "\"b3257c497295e2a642032ece488955fd\"",
        "Tue, 24 Nov 2026 19:05:58 GMT",
    ),
    (
        "IBMPlexMono-Regular-cyrillic.woff2",
        include_bytes!("platform/fonts/IBMPlexMono-Regular-cyrillic.woff2"),
        "\"e83b73e7b2f9c30528d3827a5695f857\"",
        "Tue, 24 Nov 2026 19:05:58 GMT",
    ),
];
const FAVICON: &[u8] = include_bytes!("platform/favicon.svg");
const FAVICON_ETAG: &str = "\"6ab87b295303eaf1637ae17f1d159a519751200b9725c590d156bb084ef23272\"";
const FAVICON_MODIFIED: &str = "Wed, 02 Dec 2026 15:44:08 GMT";

/// Host for absolute redirect URLs when a request carries no Host header.
pub static LISTEN: OnceLock<String> = OnceLock::new();

struct Reply {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: Arc<[u8]>,
}
impl Reply {
    fn new(status: u16, mime: &str, body: impl Into<Arc<[u8]>>) -> Self {
        Self {
            status,
            headers: vec![("Content-Type", mime.to_owned())],
            body: body.into(),
        }
    }
    fn with(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }
    fn empty(status: u16) -> Self {
        Self {
            status,
            headers: vec![],
            body: Arc::from(&b""[..]),
        }
    }
}

/// The methods a path accepts, or None when no route has this path.
fn allowed(path: &str) -> Option<&'static str> {
    match path {
        "/" | "/health" | "/docs" | "/redoc" | "/taper" | "/taper/" | "/taper/docs"
        | "/taper/redoc" | "/favicon.svg" | "/favicon.ico" | CSS_HREF | JS_HREF
        | "/taper/icon.svg" | "/taper/favicon.svg" | "/taper/favicon.ico" | PREVIOUS_CSS_HREF
        | PREVIOUS_JS_HREF => Some("GET"),
        // FastAPI's own OpenAPI and OAuth redirect routes are plain Starlette routes (GET, HEAD)
        "/openapi.json" | "/taper/openapi.json" | "/taper/docs/oauth2-redirect" => {
            Some("GET, HEAD")
        }
        _ => {
            if let Some(name) = path.strip_prefix("/assets/fonts/") {
                return (!name.is_empty() && !name.contains('/')).then_some("GET");
            }
            let sub = path.strip_prefix("/taper")?;
            ROUTES
                .iter()
                .any(|r| {
                    r.path == sub
                        || r.path_param().is_some_and(|(base, _)| {
                            sub.strip_prefix(base)
                                .is_some_and(|v| !v.is_empty() && !v.contains('/'))
                        })
                })
                .then_some("GET")
        }
    }
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(c),
        }
    }
    out
}
fn grouped(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// The dataset counts on the overview pages, read from the served database (never hard-coded).
fn facts(db: &Path) -> String {
    let read = || -> Option<Vec<String>> {
        let store = Store::open(db).ok()?;
        let one = |sql: &str| store.count(sql, &[]).ok();
        let nodes = one("SELECT COUNT(*) FROM authority WHERE valid_to IS NULL")?;
        let links = one("SELECT COUNT(*) FROM court_chain")?;
        let built = store
            .db
            .query_row(
                "SELECT value FROM build_info WHERE key='built_at'",
                [],
                |r| r.get::<_, String>(0),
            )
            .ok()?;
        let courts = one("SELECT COUNT(*) FROM court WHERE status='active' AND unit_type='court'");
        let mut out = vec![
            format!("{} active nodes", grouped(nodes)),
            format!("{} court-chain links", grouped(links)),
        ];
        if let Some(courts) = courts {
            out.push(format!("{} active courts", grouped(courts)));
        }
        let built: String = built.chars().take(10).collect();
        if !built.is_empty() {
            out.push(format!("build {built}"));
        }
        Some(out)
    };
    escape(&read().map_or_else(|| UNAVAILABLE.to_owned(), |f| f.join(" · ")))
}

fn negotiated(req: &Request, db: &Path, page: &str, json: &'static [u8]) -> Reply {
    let html = header(req, "accept").is_some_and(|a| a.contains("text/html"));
    let reply = if html {
        Reply::new(200, HTML, page.replace(FACTS, &facts(db)).into_bytes())
    } else {
        Reply::new(200, JSON, json)
    };
    reply.with("Vary", "Accept").with("Cache-Control", "no-cache")
}

fn health(db: &Path, body: &'static [u8]) -> Reply {
    let check = || -> rusqlite::Result<()> {
        let conn = rusqlite::Connection::open_with_flags(
            db,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.query_row("SELECT 1 FROM build_info LIMIT 1", [], |_| Ok(()))
    };
    match check() {
        Ok(()) => Reply::new(200, JSON, body),
        Err(err) => {
            let detail = match &err {
                rusqlite::Error::SqliteFailure(_, Some(msg)) => msg.clone(),
                rusqlite::Error::QueryReturnedNoRows => "no row in build_info".into(),
                other => other.to_string(),
            };
            Reply::new(
                503,
                JSON,
                serde_json::to_vec(&serde_json::json!({
                    "detail": format!("database unavailable: {detail}")
                }))
                .unwrap(),
            )
        }
    }
}

fn redirect_slash(req: &Request, raw_path: &str, query: &str) -> Option<Reply> {
    let stripped = raw_path.strip_suffix('/')?;
    if raw_path == "/" || allowed(&decode(stripped)).is_none() {
        return None;
    }
    let scheme = header(req, "x-forwarded-proto")
        .map(|v| v.split(',').next().unwrap_or("").trim().to_owned())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "http".into());
    let host = header(req, "host")
        .map(str::to_owned)
        .or_else(|| LISTEN.get().cloned())
        .unwrap_or_default();
    let query = if query.is_empty() {
        String::new()
    } else {
        format!("?{query}")
    };
    Some(Reply::empty(307).with("location", format!("{scheme}://{host}{stripped}{query}")))
}

fn decode(raw: &str) -> Cow<'_, str> {
    percent_encoding::percent_decode_str(raw).decode_utf8_lossy()
}

fn dispatch(req: &mut Request, db: &Path, graph: &GraphCache) -> Reply {
    let url = req.url().to_owned();
    let (raw_path, query) = url.split_once('?').unwrap_or((&url, ""));
    let path = decode(raw_path).into_owned();
    let method = req.method().clone();
    let Some(allow) = allowed(&path) else {
        return redirect_slash(req, raw_path, query)
            .unwrap_or_else(|| Reply::new(404, JSON, NOT_FOUND));
    };
    let fits = match &method {
        Method::Get => allow.contains("GET"),
        Method::Head => allow.contains("HEAD"),
        _ => false,
    };
    if !fits {
        return Reply::new(405, JSON, NOT_ALLOWED).with("allow", allow);
    }
    match path.as_str() {
        "/" => negotiated(
            req,
            db,
            include_str!("platform/overview.html"),
            include_bytes!("platform/index.json"),
        ),
        "/taper/" => negotiated(
            req,
            db,
            include_str!("platform/taper-overview.html"),
            include_bytes!("platform/taper-index.json"),
        ),
        "/taper" => Reply::empty(308).with("location", "/taper/"),
        "/health" => health(db, SERVICES.as_bytes()),
        "/taper/health" => health(db, br#"{"status":"ok"}"#),
        "/docs" => Reply::new(200, HTML, &include_bytes!("platform/docs.html")[..]),
        "/redoc" => Reply::new(200, HTML, &include_bytes!("platform/redoc.html")[..]),
        "/taper/docs" => Reply::new(200, HTML, &include_bytes!("platform/taper-docs.html")[..]),
        "/taper/redoc" => {
            Reply::new(200, HTML, &include_bytes!("platform/taper-redoc.html")[..])
        }
        "/taper/docs/oauth2-redirect" => {
            Reply::new(200, HTML, &include_bytes!("platform/oauth2-redirect.html")[..])
        }
        "/openapi.json" => Reply::new(200, JSON, &include_bytes!("platform/openapi.json")[..]),
        "/taper/openapi.json" => {
            Reply::new(200, JSON, &include_bytes!("platform/taper-openapi.json")[..])
        }
        "/favicon.svg" | "/favicon.ico" => Reply::new(200, "image/svg+xml", FAVICON)
            .with("Cache-Control", "public, max-age=604800")
            .with("ETag", FAVICON_ETAG)
            .with("Last-Modified", FAVICON_MODIFIED),
        "/taper/icon.svg" | "/taper/favicon.svg" | "/taper/favicon.ico" => Reply::new(
            200,
            "image/svg+xml",
            &include_bytes!("platform/taper-mark.svg")[..],
        )
        .with("Cache-Control", "public, max-age=604800"),
        CSS_HREF => Reply::new(
            200,
            "text/css; charset=utf-8",
            &include_bytes!("platform/sntiq-api.css")[..],
        )
        .with("Cache-Control", IMMUTABLE),
        PREVIOUS_CSS_HREF => Reply::new(
            200,
            "text/css; charset=utf-8",
            &include_bytes!("platform/sntiq-api.368e603c02.css")[..],
        )
        .with("Cache-Control", IMMUTABLE),
        JS_HREF | PREVIOUS_JS_HREF => Reply::new(
            200,
            "application/javascript; charset=utf-8",
            &include_bytes!("platform/sntiq-api.js")[..],
        )
        .with("Cache-Control", IMMUTABLE),
        p if p.starts_with("/assets/fonts/") => {
            let name = &p["/assets/fonts/".len()..];
            match FONTS.iter().find(|f| f.0 == name) {
                Some((_, bytes, etag, modified)) => Reply::new(200, "font/woff2", *bytes)
                    .with("Cache-Control", IMMUTABLE)
                    .with("Access-Control-Allow-Origin", "*")
                    .with("ETag", *etag)
                    .with("Last-Modified", *modified),
                None => Reply::new(404, JSON, &br#"{"detail":"not found"}"#[..]),
            }
        }
        _ => {
            let (status, body, cacheable) = if path == "/taper/graph" {
                graph.fetch(db, query)
            } else {
                let (code, value) = request(db, raw_path, query_scope(query));
                (code, Arc::from(serde_json::to_vec(&value).unwrap()), false)
            };
            let reply = Reply::new(status, JSON, body);
            if cacheable {
                reply.with("Cache-Control", "public, max-age=3600")
            } else {
                reply
            }
        }
    }
}

pub fn respond(mut req: Request, db: &Path, graph: &GraphCache) {
    if let Some(response) = cors::preflight(&req) {
        let _ = req.respond(response);
        return;
    }
    let mut reply = dispatch(&mut req, db, graph);
    // CORSMiddleware on every non-preflight answer: echo an allowed Origin and vary by it.
    if let Some(origin) =
        header(&req, "origin").filter(|o| cors::ALLOWED_ORIGINS.contains(o))
    {
        reply
            .headers
            .retain(|(k, _)| !k.eq_ignore_ascii_case("Access-Control-Allow-Origin"));
        reply
            .headers
            .push(("Access-Control-Allow-Origin", origin.to_owned()));
        match reply
            .headers
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case("Vary"))
        {
            Some((_, v)) => *v = format!("{v}, Origin"),
            None => reply.headers.push(("Vary", "Origin".into())),
        }
    }
    let len = reply.body.len();
    let headers = reply
        .headers
        .into_iter()
        .filter_map(|(k, v)| Header::from_bytes(k, v).ok())
        .collect();
    let response = Response::new(
        StatusCode(reply.status),
        headers,
        io::Cursor::new(reply.body),
        Some(len),
        None,
    );
    let _ = req.respond(response);
}

#[cfg(test)]
mod tests {
    use super::*;
    /// sntiq.com puts letters together in the browser. LibreOffice is gone from the server, and nginx
    /// answers 410 for the old address.
    #[test]
    fn the_letter_export_is_neither_served_nor_described() {
        assert_eq!(allowed("/chamfer/letter"), None);
        let pages = [include_str!("platform/index.json"), include_str!("platform/openapi.json"), include_str!("platform/overview.html"), SERVICES];
        for page in pages {
            assert!(!page.to_lowercase().contains("chamfer") && !page.contains("LetterPayload"), "{page}");
        }
        let index: serde_json::Value = serde_json::from_str(pages[0]).unwrap();
        assert_eq!(index["services"].as_object().unwrap().keys().collect::<Vec<_>>(), ["kerf", "taper"]);
        let api: serde_json::Value = serde_json::from_str(pages[1]).unwrap();
        assert_eq!(api["paths"].as_object().unwrap().keys().collect::<Vec<_>>(), ["/", "/health"]);
    }
    #[test]
    fn the_site_reads_the_api_from_the_browser_and_others_do_not() {
        let (status, headers, body) = cors::preflight_parts("https://sntiq.com", "GET", Some("Content-Type, accept"));
        assert_eq!((status, body.as_str()), (200, "OK"));
        assert!(headers.contains(&("Access-Control-Allow-Origin", "https://sntiq.com".to_owned())));
        let (status, headers, body) = cors::preflight_parts("https://evil.example", "POST", Some("x-custom"));
        assert_eq!((status, body.as_str()), (400, "Disallowed CORS origin, method, headers"));
        assert!(headers.iter().all(|(name, _)| *name != "Access-Control-Allow-Origin"));
    }
}
