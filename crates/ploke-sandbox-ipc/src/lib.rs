use std::{
    error::Error,
    fmt,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream, ToSocketAddrs},
    time::Duration,
};

pub const PROTOCOL: &str = "ploke-sandbox-ipc/1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ping {
    pub run_id: String,
    pub payload: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pong {
    pub server_id: String,
    pub run_id: String,
    pub payload: String,
}

#[derive(Debug)]
pub enum IpcError {
    Io(std::io::Error),
    MissingField(&'static str),
    InvalidField { field: &'static str, value: String },
    InvalidRequest(String),
    InvalidResponse(String),
    ResolveAddress(String),
}

impl fmt::Display for IpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(source) => write!(f, "{source}"),
            Self::MissingField(field) => write!(f, "missing field: {field}"),
            Self::InvalidField { field, value } => {
                write!(f, "invalid {field}: {value:?}")
            }
            Self::InvalidRequest(message) => write!(f, "invalid request: {message}"),
            Self::InvalidResponse(message) => write!(f, "invalid response: {message}"),
            Self::ResolveAddress(addr) => write!(f, "could not resolve address: {addr}"),
        }
    }
}

impl Error for IpcError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(source) => Some(source),
            _ => None,
        }
    }
}

impl From<std::io::Error> for IpcError {
    fn from(source: std::io::Error) -> Self {
        Self::Io(source)
    }
}

pub type Result<T> = std::result::Result<T, IpcError>;

pub fn request_path(run_id: &str, payload: &str) -> Result<String> {
    validate_token("run_id", run_id)?;
    validate_token("payload", payload)?;
    Ok(format!("/ping?run_id={run_id}&payload={payload}"))
}

pub fn format_response(pong: &Pong) -> Result<String> {
    validate_token("server_id", &pong.server_id)?;
    validate_token("run_id", &pong.run_id)?;
    validate_token("payload", &pong.payload)?;
    Ok(format!(
        "{PROTOCOL}\tok\tserver={}\trun={}\tpayload={}\n",
        pong.server_id, pong.run_id, pong.payload
    ))
}

pub fn parse_response(body: &str) -> Result<Pong> {
    let mut fields = body.trim_end_matches('\n').split('\t');
    let protocol = fields
        .next()
        .ok_or_else(|| IpcError::InvalidResponse("empty response".to_string()))?;
    if protocol != PROTOCOL {
        return Err(IpcError::InvalidResponse(format!(
            "unexpected protocol {protocol:?}"
        )));
    }
    let status = fields
        .next()
        .ok_or_else(|| IpcError::InvalidResponse("missing status".to_string()))?;
    if status != "ok" {
        return Err(IpcError::InvalidResponse(format!(
            "unexpected status {status:?}"
        )));
    }

    let mut server_id = None;
    let mut run_id = None;
    let mut payload = None;
    for field in fields {
        let Some((key, value)) = field.split_once('=') else {
            return Err(IpcError::InvalidResponse(format!(
                "malformed field {field:?}"
            )));
        };
        match key {
            "server" => server_id = Some(value.to_string()),
            "run" => run_id = Some(value.to_string()),
            "payload" => payload = Some(value.to_string()),
            _ => {}
        }
    }

    let pong = Pong {
        server_id: server_id.ok_or(IpcError::MissingField("server"))?,
        run_id: run_id.ok_or(IpcError::MissingField("run"))?,
        payload: payload.ok_or(IpcError::MissingField("payload"))?,
    };
    validate_token("server_id", &pong.server_id)?;
    validate_token("run_id", &pong.run_id)?;
    validate_token("payload", &pong.payload)?;
    Ok(pong)
}

pub fn serve_http_once(listener: &TcpListener, server_id: &str) -> Result<()> {
    validate_token("server_id", server_id)?;
    let (mut stream, _peer) = listener.accept()?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;

    let request = read_http_request(&mut stream)?;
    let (status, body) = match parse_ping_request(&request) {
        Ok(ping) => {
            let body = format_response(&Pong {
                server_id: server_id.to_string(),
                run_id: ping.run_id,
                payload: ping.payload,
            })?;
            ("200 OK", body)
        }
        Err(err) => ("400 Bad Request", format!("{PROTOCOL}\terror\t{err}\n")),
    };

    let response = format!(
        "HTTP/1.1 {status}\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes())?;
    stream.flush()?;
    Ok(())
}

pub fn send_plain_http_ping(
    connect: &str,
    run_id: &str,
    payload: &str,
    timeout: Duration,
) -> Result<Pong> {
    let addr = connect
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| IpcError::ResolveAddress(connect.to_string()))?;
    let mut stream = TcpStream::connect_timeout(&addr, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;

    let path = request_path(run_id, payload)?;
    let request = format!("GET {path} HTTP/1.1\r\nhost: {connect}\r\nconnection: close\r\n\r\n");
    stream.write_all(request.as_bytes())?;
    stream.flush()?;

    let mut response = String::new();
    stream.read_to_string(&mut response)?;
    parse_http_response_body(&response)
}

pub fn preview_ping_path(base_url: &str, run_id: &str, payload: &str) -> Result<String> {
    let path = request_path(run_id, payload)?;
    Ok(format!("{}{}", base_url.trim_end_matches('/'), path))
}

fn parse_ping_request(request: &str) -> Result<Ping> {
    let first_line = request
        .lines()
        .next()
        .ok_or_else(|| IpcError::InvalidRequest("empty request".to_string()))?;
    let mut parts = first_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| IpcError::InvalidRequest("missing method".to_string()))?;
    let path = parts
        .next()
        .ok_or_else(|| IpcError::InvalidRequest("missing path".to_string()))?;
    if method != "GET" {
        return Err(IpcError::InvalidRequest(format!(
            "unsupported method {method:?}"
        )));
    }
    if !path.starts_with("/ping?") {
        return Err(IpcError::InvalidRequest(format!(
            "unsupported path {path:?}"
        )));
    }

    let mut run_id = None;
    let mut payload = None;
    for part in path["/ping?".len()..].split('&') {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        match key {
            "run_id" => run_id = Some(value.to_string()),
            "payload" => payload = Some(value.to_string()),
            _ => {}
        }
    }
    let ping = Ping {
        run_id: run_id.ok_or(IpcError::MissingField("run_id"))?,
        payload: payload.ok_or(IpcError::MissingField("payload"))?,
    };
    validate_token("run_id", &ping.run_id)?;
    validate_token("payload", &ping.payload)?;
    Ok(ping)
}

fn parse_http_response_body(response: &str) -> Result<Pong> {
    let Some((head, body)) = response.split_once("\r\n\r\n") else {
        return Err(IpcError::InvalidResponse(
            "missing HTTP header terminator".to_string(),
        ));
    };
    let status = head
        .lines()
        .next()
        .ok_or_else(|| IpcError::InvalidResponse("missing status line".to_string()))?;
    if !status.contains(" 200 ") {
        return Err(IpcError::InvalidResponse(format!(
            "unexpected HTTP status {status:?}"
        )));
    }
    parse_response(body)
}

fn read_http_request(stream: &mut TcpStream) -> Result<String> {
    let mut reader = BufReader::new(stream);
    let mut request = String::new();
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            break;
        }
        request.push_str(&line);
        if line == "\r\n" || line == "\n" {
            break;
        }
        if request.len() > 16 * 1024 {
            return Err(IpcError::InvalidRequest("header too large".to_string()));
        }
    }
    Ok(request)
}

fn validate_token(field: &'static str, value: &str) -> Result<()> {
    if value.is_empty()
        || value.bytes().any(
            |byte| !matches!(byte, b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'_' | b'-'),
        )
    {
        return Err(IpcError::InvalidField {
            field,
            value: value.to_string(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn response_round_trips() {
        let pong = Pong {
            server_id: "parent-a".to_string(),
            run_id: "run-1".to_string(),
            payload: "hello_child".to_string(),
        };

        let wire = format_response(&pong).expect("format response");
        assert_eq!(parse_response(&wire).expect("parse response"), pong);
    }

    #[test]
    fn rejects_unsafe_payload() {
        let err = request_path("run-1", "hello world").expect_err("payload should be rejected");
        assert!(matches!(
            err,
            IpcError::InvalidField {
                field: "payload",
                ..
            }
        ));
    }

    #[test]
    fn serves_one_plain_http_ping() {
        let listener = match TcpListener::bind("127.0.0.1:0") {
            Ok(listener) => listener,
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                eprintln!("skipping loopback smoke: bind denied by environment");
                return;
            }
            Err(err) => panic!("bind local listener: {err}"),
        };
        let addr = listener.local_addr().expect("local addr");
        let handle = thread::spawn(move || {
            serve_http_once(&listener, "server-a").expect("serve one request");
        });

        let pong =
            send_plain_http_ping(&addr.to_string(), "run-1", "hello", Duration::from_secs(5))
                .expect("send ping");
        handle.join().expect("server thread");

        assert_eq!(
            pong,
            Pong {
                server_id: "server-a".to_string(),
                run_id: "run-1".to_string(),
                payload: "hello".to_string(),
            }
        );
    }
}
