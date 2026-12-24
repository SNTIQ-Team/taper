//! Which sites may read the API from a browser. The answers are those of Starlette's CORSMiddleware.
use tiny_http::{Header, Method, Request, Response};

pub const ALLOWED_ORIGINS: [&str; 4] = [
    "https://sntiq.com",
    "https://www.sntiq.com",
    "http://localhost:3000",
    "http://127.0.0.1:3000",
];
const ALLOWED_HEADERS: [&str; 4] = ["accept", "accept-language", "content-language", "content-type"];

pub fn header<'a>(req: &'a Request, name: &str) -> Option<&'a str> {
    req.headers()
        .iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str())
}
/// Only OPTIONS with Origin and Access-Control-Request-Method is a preflight; failures are named
/// ("Disallowed CORS origin, method, headers") and answered with 400.
pub fn preflight_parts(
    origin: &str,
    method: &str,
    request_headers: Option<&str>,
) -> (u16, Vec<(&'static str, String)>, String) {
    let mut headers = vec![
        ("Vary", "Origin".to_owned()),
        ("Access-Control-Allow-Methods", "GET".to_owned()),
        ("Access-Control-Max-Age", "86400".to_owned()),
        (
            "Access-Control-Allow-Headers",
            "Accept, Accept-Language, Content-Language, Content-Type".to_owned(),
        ),
    ];
    let mut failures = vec![];
    if ALLOWED_ORIGINS.contains(&origin) {
        headers.push(("Access-Control-Allow-Origin", origin.to_owned()));
    } else {
        failures.push("origin");
    }
    if method != "GET" {
        failures.push("method");
    }
    if let Some(list) = request_headers
        && list.to_ascii_lowercase().split(',').any(|h| !ALLOWED_HEADERS.contains(&h.trim()))
    {
        failures.push("headers");
    }
    if failures.is_empty() {
        (200, headers, "OK".to_owned())
    } else {
        (400, headers, format!("Disallowed CORS {}", failures.join(", ")))
    }
}
pub fn preflight(req: &Request) -> Option<Response<std::io::Cursor<Vec<u8>>>> {
    if req.method() != &Method::Options {
        return None;
    }
    let origin = header(req, "origin")?;
    let method = header(req, "Access-Control-Request-Method")?;
    let (status, headers, body) = preflight_parts(origin, method, header(req, "Access-Control-Request-Headers"));
    let mut resp = Response::from_string(body)
        .with_status_code(status)
        .with_header(Header::from_bytes("Content-Type", "text/plain; charset=utf-8").unwrap());
    for (k, v) in headers {
        resp.add_header(Header::from_bytes(k, v).unwrap())
    }
    Some(resp)
}
