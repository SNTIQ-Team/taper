use crate::{Format, Letter};
use serde_json::{Value, json};
use std::{
    io::Read,
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Condvar, Mutex},
    time::Duration,
};
use tiny_http::{Header, Method, Request, Response, Server};
pub struct Output {
    pub status: u16,
    pub mime: &'static str,
    pub filename: Option<String>,
    pub bytes: Vec<u8>,
}
fn error(status: u16, detail: Value) -> Output {
    Output {
        status,
        mime: "application/json",
        filename: None,
        bytes: json!({"detail":detail}).to_string().into_bytes(),
    }
}
static POOL: (Mutex<u8>, Condvar) = (Mutex::new(0), Condvar::new());
struct Slot;
impl Slot {
    fn acquire() -> Option<Self> {
        let available = POOL.0.lock().unwrap_or_else(|e| e.into_inner());
        let (mut running, _) = POOL
            .1
            .wait_timeout_while(available, Duration::from_secs(5), |v| *v >= 2)
            .unwrap_or_else(|e| e.into_inner());
        if *running >= 2 {
            return None;
        }
        *running += 1;
        Some(Self)
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        *POOL.0.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        POOL.1.notify_one();
    }
}
/// The deployed FastAPI service read a JSON body only under application/json or
/// application/*+json; a body without or with another declared type failed validation (422).
pub fn json_content_type(content_type: Option<&str>) -> bool {
    let Some(value) = content_type else {
        return false;
    };
    let essence = value.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    match essence.split_once('/') {
        Some(("application", sub)) => sub == "json" || sub.ends_with("+json"),
        _ => false,
    }
}
/// The letter route as the platform serves it: declared body type, then payload, then render.
pub fn letter(content_type: Option<&str>, body: &[u8]) -> Output {
    if body.is_empty() || !json_content_type(content_type) {
        return error(422, json!("invalid letter payload"));
    }
    post(body)
}
pub fn post(body: &[u8]) -> Output {
    let letter = match serde_json::from_slice::<Letter>(body) {
        Ok(v) => v,
        Err(_) => return error(422, json!("invalid letter payload")),
    };
    if let Err(e) = letter.validate() {
        return error(422, json!(e.to_string()));
    }
    let Some(_slot) = Slot::acquire() else {
        return error(503, json!("render pool busy — retry shortly"));
    };
    match letter.export() {
        Ok(bytes) => Output {
            status: 200,
            mime: letter.content_type(),
            filename: Some(letter.filename()),
            bytes,
        },
        Err(_) => {
            if matches!(letter.format, Format::Docx) {
                error(503, json!("docx template unavailable"))
            } else {
                error(503, json!("PDF conversion unavailable"))
            }
        }
    }
}
pub const ALLOWED_ORIGINS: [&str; 4] = [
    "https://sntiq.com",
    "https://www.sntiq.com",
    "http://localhost:3000",
    "http://127.0.0.1:3000",
];
pub fn header<'a>(req: &'a Request, name: &str) -> Option<&'a str> {
    req.headers()
        .iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str())
}
pub fn cors(req: &Request) -> Vec<Header> {
    let mut result = vec![];
    if let Some(origin) = header(req, "origin").filter(|v| ALLOWED_ORIGINS.contains(v)) {
        result.push(Header::from_bytes("Access-Control-Allow-Origin", origin).unwrap());
        result.push(Header::from_bytes("Vary", "Origin").unwrap());
    }
    result
}
const ALLOWED_HEADERS: [&str; 4] = ["accept", "accept-language", "content-language", "content-type"];
/// CORS preflight exactly as Starlette's CORSMiddleware answered it for the Python service:
/// only OPTIONS with Origin and Access-Control-Request-Method is a preflight; failures are
/// named ("Disallowed CORS origin, method, headers") and answered with 400.
pub fn preflight_parts(
    origin: &str,
    method: &str,
    request_headers: Option<&str>,
) -> (u16, Vec<(&'static str, String)>, String) {
    let mut headers = vec![
        ("Vary", "Origin".to_owned()),
        ("Access-Control-Allow-Methods", "GET, POST".to_owned()),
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
    if !matches!(method, "GET" | "POST") {
        failures.push("method");
    }
    if let Some(list) = request_headers
        && list
            .to_ascii_lowercase()
            .split(',')
            .any(|h| !ALLOWED_HEADERS.contains(&h.trim()))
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
    let (status, headers, body) =
        preflight_parts(origin, method, header(req, "Access-Control-Request-Headers"));
    let mut resp = Response::from_string(body)
        .with_status_code(status)
        .with_header(Header::from_bytes("Content-Type", "text/plain; charset=utf-8").unwrap());
    for (k, v) in headers {
        resp.add_header(Header::from_bytes(k, v).unwrap())
    }
    Some(resp)
}
pub fn respond(mut req: Request) {
    if let Some(response) = preflight(&req) {
        let _ = req.respond(response);
        return;
    }
    let out = if req.url().split('?').next() != Some("/chamfer/letter") {
        error(404, json!("Not Found"))
    } else if req.method() != &Method::Post {
        error(405, json!("Method Not Allowed"))
    } else {
        let mut buf = vec![];
        if req
            .as_reader()
            .take(512 * 1024 + 1)
            .read_to_end(&mut buf)
            .is_err()
            || buf.len() > 512 * 1024
        {
            error(413, json!("request body too large"))
        } else {
            letter(header(&req, "content-type"), &buf)
        }
    };
    let mut res = Response::from_data(out.bytes)
        .with_status_code(out.status)
        .with_header(Header::from_bytes("Content-Type", out.mime).unwrap())
        .with_header(Header::from_bytes("Cache-Control", "no-store").unwrap());
    if let Some(f) = out.filename {
        res.add_header(
            Header::from_bytes(
                "Content-Disposition",
                format!("attachment; filename=\"{f}\""),
            )
            .unwrap(),
        );
    }
    for h in cors(&req) {
        res.add_header(h)
    }
    let _ = req.respond(res);
}
pub fn serve(port: u16) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let server = Arc::new(Server::http(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            let server = server.clone();
            scope.spawn(move || {
                for req in server.incoming_requests() {
                    respond(req)
                }
            });
        }
    });
    Ok(())
}
