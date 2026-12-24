//! A local HTTP server with scripted replies, for tests without a network
//! connection or API key.
//!
//! The server listens on `127.0.0.1` and answers each connection with the
//! next scripted [`Reply`] (with `Connection: close`, so every request uses
//! a new connection). It records the requests it receives and reports when
//! a client closes a connection that it holds open.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// How long the server waits for a client before it gives up.
const CLIENT_TIMEOUT: Duration = Duration::from_secs(10);

/// The answer to one connection.
#[derive(Debug, Clone)]
pub enum Reply {
    /// A complete response.
    Full {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    },
    /// A `200` response of server-sent events: the chunks are sent one by
    /// one, with a short pause between them. If `hold` is true, the
    /// connection is then kept open until the client closes it; otherwise
    /// the server closes it.
    Events { chunks: Vec<Vec<u8>>, hold: bool },
    /// A `200` response of newline-delimited JSON, sent like
    /// [`Reply::Events`].
    Lines { chunks: Vec<Vec<u8>>, hold: bool },
}

impl Reply {
    /// A JSON response.
    pub fn json(status: u16, body: &str) -> Self {
        Self::Full {
            status,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: body.as_bytes().to_vec(),
        }
    }

    /// A JSON response with extra headers.
    pub fn json_with(status: u16, headers: &[(&str, &str)], body: &str) -> Self {
        let mut reply = Self::json(status, body);
        if let Self::Full { headers: all, .. } = &mut reply {
            all.extend(
                headers
                    .iter()
                    .map(|(n, v)| ((*n).to_owned(), (*v).to_owned())),
            );
        }
        reply
    }

    /// A stream of events with the given JSON data, each sent as one chunk,
    /// closed by the server at the end.
    pub fn events(data: &[&str]) -> Self {
        Self::Events {
            chunks: data
                .iter()
                .map(|d| format!("data: {d}\n\n").into_bytes())
                .collect(),
            hold: false,
        }
    }

    /// A stream of JSON lines, each sent as one chunk, closed by the server
    /// at the end.
    pub fn lines(lines: &[&str]) -> Self {
        Self::Lines {
            chunks: lines
                .iter()
                .map(|l| format!("{l}\n").into_bytes())
                .collect(),
            hold: false,
        }
    }
}

/// A request that the server received.
#[derive(Debug, Clone)]
pub struct Recorded {
    pub method: String,
    pub path: String,
    /// Header names in lower case, with their values.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Recorded {
    /// The value of a header.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    /// The body as JSON.
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).expect("the request body is JSON")
    }
}

/// A running test server. It stops accepting connections when it is
/// dropped.
pub struct TestServer {
    url: String,
    requests: Arc<Mutex<Vec<Recorded>>>,
    closed: Mutex<Receiver<()>>,
}

impl TestServer {
    /// Starts a server that answers its connections with `replies`, in
    /// order. Connections beyond them are closed without an answer.
    pub fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a local port is free");
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (closed_tx, closed) = channel();
        let recorded = Arc::clone(&requests);
        thread::spawn(move || {
            for reply in replies {
                let Ok((stream, _)) = listener.accept() else {
                    return;
                };
                let recorded = Arc::clone(&recorded);
                let closed_tx = closed_tx.clone();
                thread::spawn(move || serve(stream, reply, &recorded, &closed_tx));
            }
        });
        Self {
            url,
            requests,
            closed: Mutex::new(closed),
        }
    }

    /// The base URL, such as `http://127.0.0.1:49152/v1`.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The requests received so far.
    pub fn requests(&self) -> Vec<Recorded> {
        self.requests.lock().unwrap().clone()
    }

    /// Whether a client has closed a connection that the server held open
    /// (each closed connection is reported once).
    pub fn has_closed(&self) -> bool {
        self.closed.lock().unwrap().try_recv().is_ok()
    }
}

fn serve(stream: TcpStream, reply: Reply, recorded: &Mutex<Vec<Recorded>>, closed: &Sender<()>) {
    stream.set_read_timeout(Some(CLIENT_TIMEOUT)).ok();
    let mut reader = BufReader::new(stream.try_clone().expect("the stream can be cloned"));
    let Some(request) = read_request(&mut reader) else {
        return;
    };
    recorded.lock().unwrap().push(request);
    let mut stream = stream;
    let content_type = if matches!(reply, Reply::Events { .. }) {
        "text/event-stream"
    } else {
        "application/x-ndjson"
    };
    match reply {
        Reply::Full {
            status,
            headers,
            body,
        } => {
            let mut head = format!(
                "HTTP/1.1 {status} Test\r\ncontent-length: {}\r\nconnection: close\r\n",
                body.len()
            );
            for (name, value) in headers {
                head.push_str(&format!("{name}: {value}\r\n"));
            }
            head.push_str("\r\n");
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
        }
        Reply::Events { chunks, hold } | Reply::Lines { chunks, hold } => {
            // Without a length, the body ends when the connection closes.
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\nconnection: close\r\n\r\n"
            );
            if stream.write_all(head.as_bytes()).is_err() {
                return;
            }
            for chunk in chunks {
                if stream
                    .write_all(&chunk)
                    .and_then(|()| stream.flush())
                    .is_err()
                {
                    return;
                }
                thread::sleep(Duration::from_millis(5));
            }
            if hold {
                // The client sends nothing more, so a read returns when it
                // closes the connection (or after the timeout).
                let mut byte = [0; 1];
                if matches!(reader.read(&mut byte), Ok(0)) {
                    let _ = closed.send(());
                }
                return;
            }
        }
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

fn read_request(reader: &mut BufReader<TcpStream>) -> Option<Recorded> {
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_owned();
    let path = parts.next()?.to_owned();
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        let (name, value) = line.split_once(':')?;
        headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
    }
    let length = headers
        .iter()
        .find(|(n, _)| n == "content-length")
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    Some(Recorded {
        method,
        path,
        headers,
        body,
    })
}
