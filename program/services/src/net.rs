//! The relayer's HTTP server: the maker's small server (`maker_run::http`) with two things
//! more. It reads a request's headers, because an API key arrives in one. And it can hand a
//! connection over as a WebSocket, for the stream.
//!
//! It is still one thread on the standard library: the run loop asks for waiting connections
//! between its other work, and each request is read, answered and closed. A request is
//! bounded in size and in the time it may take to arrive. It listens on the loopback address
//! behind the web server, which sets the limits on who may ask and how often.

use std::collections::BTreeMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

use maker_run::http::{parse, Request, Response};

use crate::ws;

const MAX_HEAD: usize = 8 * 1024;
/// The most bytes a request's body may be, where the screen asks.
pub const BODY: usize = 8 * 1024;
/// The same for a request that carries many orders at once.
pub const LARGE_BODY: usize = 96 * 1024;
const READ_TIMEOUT: Duration = Duration::from_millis(300);
const WRITE_TIMEOUT: Duration = Duration::from_millis(1_000);

/// A request and its headers, their names in lower case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub request: Request,
    pub headers: BTreeMap<String, String>,
}

impl Asked {
    /// A request with no headers, as a test or a caller in process makes one.
    pub fn plain(request: Request) -> Self {
        Asked {
            request,
            headers: BTreeMap::new(),
        }
    }

    pub fn with(mut self, name: &str, value: &str) -> Self {
        self.headers
            .insert(name.to_ascii_lowercase(), value.to_string());
        self
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }

    /// The API key of `Authorization: Bearer KEY`, if the request carries one.
    pub fn bearer(&self) -> Option<&str> {
        let value = self.header("authorization")?;
        let (scheme, key) = value.split_once(' ')?;
        (scheme.eq_ignore_ascii_case("bearer") && !key.trim().is_empty()).then(|| key.trim())
    }

    /// Whether the request asks to become a WebSocket, as a browser's `new WebSocket` does.
    pub fn wants_stream(&self) -> bool {
        self.request.method == "GET"
            && self
                .header("upgrade")
                .is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
            && self.header("sec-websocket-key").is_some()
    }
}

/// What a request is answered with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Answer(Response),
    /// The connection becomes a WebSocket, and is handed back by [`Server::poll`].
    Stream,
}

/// What one look at the listener did.
#[derive(Debug, Default)]
pub struct Polled {
    /// How many connections were waiting.
    pub served: usize,
    /// Those that are WebSockets now: the handshake is done, and they do not block.
    pub streams: Vec<TcpStream>,
}

fn reason(status: u16) -> &'static str {
    match status {
        101 => "Switching Protocols",
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        410 => "Gone",
        413 => "Payload Too Large",
        422 => "Unprocessable Content",
        426 => "Upgrade Required",
        429 => "Too Many Requests",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

/// A request's headers, from its head: the names in lower case, the last of a name kept.
pub fn headers_of(head: &str) -> BTreeMap<String, String> {
    head.lines()
        .skip(1)
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_string()))
        .collect()
}

fn read_request(stream: &mut TcpStream, large: &dyn Fn(&str) -> bool) -> Result<Asked, Response> {
    let bad = || Response::error(400, "bad_request", "The request could not be read.");
    let mut data = Vec::with_capacity(1024);
    let mut chunk = [0u8; 4096];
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
    let headers = headers_of(&head);
    let length = match headers.get("content-length") {
        Some(text) => text.parse::<usize>().map_err(|_| bad())?,
        None => 0,
    };
    let path = head
        .split(' ')
        .nth(1)
        .and_then(|target| target.split('?').next())
        .unwrap_or("");
    let most = if large(path) { LARGE_BODY } else { BODY };
    if length > most {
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
    let request = parse(&head, body).ok_or_else(bad)?;
    Ok(Asked { request, headers })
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

/// Answer a request to become a WebSocket. True if the connection is one now.
fn upgrade(stream: &mut TcpStream, asked: &Asked) -> bool {
    let key = match (asked.wants_stream(), asked.header("sec-websocket-key")) {
        (true, Some(key)) if asked.header("sec-websocket-version") == Some("13") => key,
        _ => {
            write_response(
                stream,
                &Response::error(
                    426,
                    "upgrade",
                    "This address is a WebSocket: open it as one, version 13.",
                ),
            );
            return false;
        }
    };
    let head = format!(
        "HTTP/1.1 101 {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Accept: {}\r\n\r\n",
        reason(101),
        ws::accept_key(key)
    );
    stream.write_all(head.as_bytes()).is_ok()
        && stream.flush().is_ok()
        && stream.set_nonblocking(true).is_ok()
        && stream.set_nodelay(true).is_ok()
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

    /// Answer up to `most` waiting connections. `large` says of a path whether its requests
    /// may carry a large body.
    pub fn poll(
        &self,
        most: usize,
        large: &dyn Fn(&str) -> bool,
        handle: &mut dyn FnMut(&Asked) -> Reply,
    ) -> Polled {
        let mut polled = Polled::default();
        while polled.served < most {
            let mut stream = match self.listener.accept() {
                Ok((stream, _)) => stream,
                Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                Err(_) => break,
            };
            polled.served += 1;
            let ready = stream.set_nonblocking(false).is_ok()
                && stream.set_read_timeout(Some(READ_TIMEOUT)).is_ok()
                && stream.set_write_timeout(Some(WRITE_TIMEOUT)).is_ok();
            if !ready {
                continue;
            }
            match read_request(&mut stream, large) {
                Ok(asked) => match handle(&asked) {
                    Reply::Answer(response) => write_response(&mut stream, &response),
                    Reply::Stream => {
                        if upgrade(&mut stream, &asked) {
                            polled.streams.push(stream);
                        }
                    }
                },
                Err(response) => write_response(&mut stream, &response),
            }
        }
        polled
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use maker_log::serde_json::json;

    fn client(address: SocketAddr, bytes: &[u8]) -> TcpStream {
        let mut stream = TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream.write_all(bytes).unwrap();
        stream
    }

    /// Look at the listener until it has served `wanted` connections.
    fn serve(
        server: &Server,
        wanted: usize,
        handle: &mut dyn FnMut(&Asked) -> Reply,
    ) -> Vec<TcpStream> {
        let (mut served, mut streams) = (0, Vec::new());
        for _ in 0..500 {
            let polled = server.poll(8, &|path| path.starts_with("/big/"), handle);
            served += polled.served;
            streams.extend(polled.streams);
            if served >= wanted {
                return streams;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the server was not asked {wanted} time(s)");
    }

    fn read_all(mut stream: TcpStream) -> String {
        let mut text = String::new();
        let _ = stream.read_to_string(&mut text);
        text
    }

    #[test]
    fn a_request_is_read_with_its_headers_and_answered() {
        let server = Server::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let address = server.address().unwrap();
        let body = r#"{"lots":2000}"#;
        let stream = client(
            address,
            format!(
                "POST /perps/api/prepare?x=1 HTTP/1.1\r\nHost: test\r\nAuthorization: Bearer  wk_abc \r\n\
                 Content-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        );
        let mut seen = None;
        serve(&server, 1, &mut |asked| {
            seen = Some(asked.clone());
            Reply::Answer(Response::json(401, &json!({"error": "key"})))
        });
        let asked = seen.unwrap();
        assert_eq!(asked.request.method, "POST");
        assert_eq!(asked.request.path, "/perps/api/prepare");
        assert_eq!(asked.request.query["x"], "1");
        assert_eq!(asked.request.body, body.as_bytes());
        assert_eq!(asked.bearer(), Some("wk_abc"));
        assert_eq!(asked.header("host"), Some("test"));
        assert!(!asked.wants_stream());
        let answer = read_all(stream);
        assert!(
            answer.starts_with("HTTP/1.1 401 Unauthorized\r\n"),
            "{answer}"
        );
        assert!(answer.ends_with("{\"error\":\"key\"}\n"), "{answer}");
    }

    #[test]
    fn a_key_is_read_only_from_a_bearer_header() {
        let request = parse("GET / HTTP/1.1", Vec::new()).unwrap();
        let asked = |value: &str| Asked::plain(request.clone()).with("Authorization", value);
        assert_eq!(asked("Bearer k").bearer(), Some("k"));
        assert_eq!(asked("bearer k").bearer(), Some("k"));
        assert_eq!(asked("Basic k").bearer(), None);
        assert_eq!(asked("Bearer ").bearer(), None);
        assert_eq!(asked("k").bearer(), None);
        assert_eq!(Asked::plain(request).bearer(), None);
    }

    #[test]
    fn a_body_is_bounded_by_where_it_is_sent() {
        let server = Server::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let address = server.address().unwrap();
        let body = "x".repeat(BODY + 1);
        let post = |path: &str| {
            format!(
                "POST {path} HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
        };
        let small = client(address, post("/perps/api/prepare").as_bytes());
        let large = client(address, post("/big/orders").as_bytes());
        let mut lengths = Vec::new();
        serve(&server, 2, &mut |asked| {
            lengths.push(asked.request.body.len());
            Reply::Answer(Response::json(200, &json!({})))
        });
        assert_eq!(
            lengths,
            [BODY + 1],
            "only the large one reached the handler"
        );
        assert!(read_all(small).starts_with("HTTP/1.1 413 "));
        assert!(read_all(large).starts_with("HTTP/1.1 200 "));
        // and no body is taken past the larger limit anywhere
        let huge = client(
            address,
            format!(
                "POST /big/orders HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
                LARGE_BODY + 1
            )
            .as_bytes(),
        );
        serve(&server, 1, &mut |_| panic!("it was handed on"));
        assert!(read_all(huge).starts_with("HTTP/1.1 413 "));
    }

    #[test]
    fn a_connection_becomes_a_websocket_when_it_asks_as_one() {
        let server = Server::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let address = server.address().unwrap();
        let mut stream = client(
            address,
            b"GET /perps/api/stream HTTP/1.1\r\nHost: test\r\nUpgrade: websocket\r\n\
              Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
              Sec-WebSocket-Version: 13\r\n\r\n",
        );
        let mut streams = serve(&server, 1, &mut |asked| {
            assert!(asked.wants_stream());
            Reply::Stream
        });
        assert_eq!(streams.len(), 1);
        let mut head = [0u8; 129];
        stream.read_exact(&mut head).unwrap();
        let head = String::from_utf8_lossy(&head).into_owned();
        assert!(
            head.starts_with("HTTP/1.1 101 Switching Protocols\r\n"),
            "{head}"
        );
        assert!(
            head.contains("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\r\n"),
            "{head}"
        );
        // and it is one both ways: a frame from the server, and a masked one back
        let mut ours = streams.pop().unwrap();
        ours.write_all(&ws::text("hello")).unwrap();
        let mut frame = [0u8; 7];
        stream.read_exact(&mut frame).unwrap();
        assert_eq!(frame, [0x81, 5, b'h', b'e', b'l', b'l', b'o']);
        stream
            .write_all(&ws::frame(ws::TEXT, b"hi", Some([1, 2, 3, 4])))
            .unwrap();
        let mut reader = ws::Reader::new(true, 1_024);
        let mut chunk = [0u8; 64];
        let said = loop {
            match ours.read(&mut chunk) {
                Ok(count) => {
                    reader.push(&chunk[..count]);
                    if let Some(message) = reader.message().unwrap() {
                        break message;
                    }
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("{error}"),
            }
        };
        assert_eq!(said, ws::Message::Text("hi".into()));

        // a plain request to the same address is told what it is
        let plain = client(
            address,
            b"GET /perps/api/stream HTTP/1.1\r\nHost: test\r\n\r\n",
        );
        assert!(serve(&server, 1, &mut |_| Reply::Stream).is_empty());
        assert!(read_all(plain).starts_with("HTTP/1.1 426 Upgrade Required\r\n"));
    }
}
