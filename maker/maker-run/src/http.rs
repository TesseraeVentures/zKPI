//! A small HTTP server for the demo's trades, on the standard library alone.
//!
//! One thread, no async: the run loop asks it for waiting connections between
//! its other work, and each is read, answered and closed. It listens on the
//! loopback address behind the web server, which sets the limits on who may
//! ask and how often. A request is bounded in size and in the time it may take
//! to arrive, so a slow client cannot hold the loop.

use std::collections::BTreeMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::time::Duration;

use crate::files::safe_relative;

const MAX_HEAD: usize = 8 * 1024;
const MAX_BODY: usize = 8 * 1024;
const READ_TIMEOUT: Duration = Duration::from_millis(300);
const WRITE_TIMEOUT: Duration = Duration::from_millis(1_000);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub query: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

impl Response {
    pub fn json(status: u16, value: &maker_log::serde_json::Value) -> Self {
        let mut body = maker_log::serde_json::to_vec(value).expect("a JSON value serialises");
        body.push(b'\n');
        Response {
            status,
            content_type: "application/json; charset=utf-8",
            body,
        }
    }

    /// An error as the page and an agent read it: a code to act on and a
    /// sentence to show.
    pub fn error(status: u16, code: &str, message: &str) -> Self {
        Response::json(
            status,
            &maker_log::serde_json::json!({"error": code, "message": message}),
        )
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        422 => "Unprocessable Content",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = text.get(i + 1..i + 3)?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// Parse a request's head and body. `None` for anything that is not a plain
/// HTTP/1.x request this server answers.
pub fn parse(head: &str, body: Vec<u8>) -> Option<Request> {
    let line = head.lines().next()?;
    let mut parts = line.split(' ');
    let (method, target, version) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || !version.starts_with("HTTP/1.") || !target.starts_with('/') {
        return None;
    }
    let (path, query_text) = target.split_once('?').unwrap_or((target, ""));
    let mut query = BTreeMap::new();
    for pair in query_text.split('&').filter(|pair| !pair.is_empty()) {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        query.insert(percent_decode(name)?, percent_decode(value)?);
    }
    Some(Request {
        method: method.to_string(),
        path: percent_decode(path)?,
        query,
        body,
    })
}

fn content_length(head: &str) -> Option<usize> {
    for line in head.lines().skip(1) {
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            return value.trim().parse().ok();
        }
    }
    Some(0)
}

fn read_request(stream: &mut TcpStream) -> Result<Request, Response> {
    let bad = || Response::error(400, "bad_request", "The request could not be read.");
    let mut data = Vec::with_capacity(1024);
    let mut chunk = [0u8; 2048];
    let head_end = loop {
        if let Some(at) = data.windows(4).position(|window| window == b"\r\n\r\n") {
            break at;
        }
        if data.len() > MAX_HEAD {
            return Err(bad());
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return Err(bad()),
            Ok(count) => data.extend_from_slice(&chunk[..count]),
        }
    };
    let head = std::str::from_utf8(&data[..head_end])
        .map_err(|_| bad())?
        .to_string();
    let length = content_length(&head).ok_or_else(bad)?;
    if length > MAX_BODY {
        return Err(Response::error(
            413,
            "too_large",
            "The request is too large.",
        ));
    }
    let mut body = data.split_off(head_end + 4);
    while body.len() < length {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return Err(bad()),
            Ok(count) => body.extend_from_slice(&chunk[..count]),
        }
    }
    body.truncate(length);
    parse(&head, body).ok_or_else(bad)
}

fn write_response(stream: &mut TcpStream, response: &Response) {
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        response.status,
        reason(response.status),
        response.content_type,
        response.body.len()
    );
    // a client that has gone away is its own loss: nothing to do about a failed write
    let _ = stream
        .write_all(head.as_bytes())
        .and_then(|()| stream.write_all(&response.body));
    let _ = stream.flush();
}

pub struct Server {
    listener: TcpListener,
}

impl Server {
    pub fn bind(address: SocketAddr) -> Result<Self, String> {
        let listener = TcpListener::bind(address)
            .map_err(|error| format!("cannot listen on {address}: {error}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|error| error.to_string())?;
        Ok(Server { listener })
    }

    pub fn address(&self) -> Result<SocketAddr, String> {
        self.listener
            .local_addr()
            .map_err(|error| error.to_string())
    }

    /// Answer up to `most` waiting connections and return how many there were.
    pub fn poll(&self, most: usize, handle: &mut dyn FnMut(Request) -> Response) -> usize {
        let mut served = 0;
        while served < most {
            let mut stream = match self.listener.accept() {
                Ok((stream, _)) => stream,
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(_) => break,
            };
            served += 1;
            let ready = stream.set_nonblocking(false).is_ok()
                && stream.set_read_timeout(Some(READ_TIMEOUT)).is_ok()
                && stream.set_write_timeout(Some(WRITE_TIMEOUT)).is_ok();
            if !ready {
                continue;
            }
            let response = match read_request(&mut stream) {
                Ok(request) => handle(request),
                Err(response) => response,
            };
            write_response(&mut stream, &response);
        }
        served
    }
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|ext| ext.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "md" => "text/markdown; charset=utf-8",
        "svg" => "image/svg+xml",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        "png" => "image/png",
        _ => "application/octet-stream",
    }
}

/// A file under a folder, for running the page straight from the maker with
/// no web server in front: `/` is `index.html`. Hidden names and any step out
/// of the folder are not found.
pub fn serve_file(folder: &Path, path: &str) -> Response {
    let not_found = || Response::error(404, "not_found", "There is nothing at this address.");
    let relative = if path.is_empty() || path == "/" {
        "index.html"
    } else {
        path.trim_start_matches('/')
    };
    let Some(relative) = safe_relative(relative) else {
        return not_found();
    };
    let full = folder.join(relative);
    match std::fs::read(&full) {
        Ok(body) if full.is_file() => Response {
            status: 200,
            content_type: content_type(&full),
            body,
        },
        _ => not_found(),
    }
}
