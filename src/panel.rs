//! Panel API over its local socket.
//!
//! The Rust counterpart of Beacon's `LocalClient`: one request per
//! connection, a line of JSON each way.
//!
//! ```text
//! → {"cmd":"common_whoami","args":[]}\n
//! ← {"return":"admin","error":false,"messages":[{"severity":8,"message":"..."}]}\n
//! ```
//!
//! The panel takes identity from the calling process (no key is involved),
//! so a call always runs as whoever started this program.

use crate::json::{self, Value};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

pub const DEFAULT_SOCKET: &str = "/.socket/panel.sock";

/// Largest reply accepted.  The whole API with documentation is a few
/// megabytes; this only stops a runaway peer from exhausting memory.
const MAX_REPLY: u64 = 256 << 20;

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub severity: Option<i64>,
    pub text: String,
}

/// The panel's message classes: `Error_Reporter`'s constants.
pub const E_OK: i64 = 0x00;
pub const E_DEBUG: i64 = 0x01;
pub const E_DEPRECATED: i64 = 0x02;
pub const E_INFO: i64 = 0x04;
pub const E_WARNING: i64 = 0x08;
pub const E_ERROR: i64 = 0x10;
pub const E_REPORT: i64 = 0x20;
pub const E_FATAL: i64 = 0x40;
pub const E_EXCEPTION: i64 = 0x80;

impl Message {
    /// The name of the message's class; `None` for a number that is not one.
    pub fn label(&self) -> Option<&'static str> {
        match self.severity? {
            E_OK => Some("SUCCESS"),
            E_DEBUG => Some("DEBUG"),
            E_DEPRECATED => Some("DEPRECATED"),
            E_INFO => Some("INFO"),
            E_WARNING => Some("WARNING"),
            E_ERROR => Some("ERROR"),
            E_REPORT => Some("REPORT"),
            E_FATAL => Some("FATAL"),
            E_EXCEPTION => Some("EXCEPTION"),
            _ => None,
        }
    }

    /// An error: `E_ERROR`, `E_FATAL`, `E_EXCEPTION`, and anything that is
    /// not a class at all.  The rest (success, debug, deprecated, info,
    /// warning, report) accompany a result without being one.
    pub fn is_error(&self) -> bool {
        !matches!(self.severity, Some(E_OK | E_DEBUG | E_DEPRECATED | E_INFO | E_WARNING | E_REPORT))
    }
}

#[derive(Debug, PartialEq)]
pub struct Reply {
    pub value: Value,
    pub messages: Vec<Message>,
}

impl Reply {
    /// The messages that are not errors, each under its label.
    pub fn notices(&self) -> Vec<String> {
        notices(&self.messages)
    }
}

/// The messages that are not errors, as `LABEL: text`.  For the four classes
/// Beacon's `LocalClient` names this is what its `getMessages()` gives;
/// `SUCCESS` is here too, which that client counts among the errors.
pub fn notices(messages: &[Message]) -> Vec<String> {
    messages.iter().filter(|m| !m.is_error()).filter_map(|m| m.label().map(|l| format!("{}: {}", l, m.text))).collect()
}

#[derive(Debug, PartialEq)]
pub enum CallError {
    /// The socket could not be reached at all; nothing was sent.
    Connect(String),
    /// Connected, but no usable reply came back.
    NoReply(String),
    /// The panel ran the call and reported failure.
    Failed { error: String, messages: Vec<Message> },
}

impl CallError {
    pub fn text(&self) -> &str {
        match self {
            CallError::Connect(s) | CallError::NoReply(s) => s,
            CallError::Failed { error, .. } => error,
        }
    }
}

/// `module:function-name` or `module_function_name` to the wire spelling.
pub fn method_name(service: &str) -> String {
    service.replace([':', '-'], "_")
}

/// The command-line spelling of a command: `module:function-name`.
pub fn command_name(service: &str) -> String {
    match service.split_once(['_', ':']) {
        Some((module, func)) => format!("{}:{}", module, func.replace('_', "-")),
        None => service.to_string(),
    }
}

pub fn request_line(method: &str, args: &[Value]) -> String {
    let mut s = String::from("{\"cmd\":");
    json::encode_str(method, &mut s);
    s.push_str(",\"args\":");
    s.push_str(&json::encode(&Value::Arr(args.to_vec())));
    s.push_str("}\n");
    s
}

fn messages_of(reply: &Value) -> Vec<Message> {
    let items: Vec<&Value> = match reply.get("messages") {
        Some(Value::Arr(a)) => a.iter().collect(),
        Some(Value::Obj(o)) => o.iter().map(|(_, v)| v).collect(),
        _ => Vec::new(),
    };
    items
        .into_iter()
        .map(|m| Message {
            severity: m.get("severity").and_then(Value::as_i64),
            text: m.get("message").and_then(Value::scalar).unwrap_or_default(),
        })
        .collect()
}

/// Interpret one reply line.
pub fn read_reply(method: &str, line: &str, timed_out: bool) -> Result<Reply, CallError> {
    let reply = json::parse(line.trim()).ok().filter(|v| matches!(v, Value::Obj(_)));
    let (reply, value) = match reply.as_ref().and_then(|r| r.get("return").map(|v| (r, v.clone()))) {
        Some(found) => found,
        None => {
            let why = if timed_out { "Timed out waiting on panel" } else { "No reply from panel" };
            return Err(CallError::NoReply(why.to_string()));
        }
    };
    let messages = messages_of(reply);
    if reply.get("error").is_some_and(|e| !e.is_empty()) {
        let errors: Vec<&str> = messages.iter().filter(|m| m.is_error()).map(|m| m.text.as_str()).collect();
        let mut error = errors.join("\n");
        if error.is_empty() || error == "0" {
            error = format!("{} failed", method);
        }
        return Err(CallError::Failed { error, messages });
    }
    Ok(Reply { value, messages })
}

/// Send `method(args...)` to the panel and wait for its answer.
pub fn call(socket: &Path, method: &str, args: &[Value], timeout: Duration) -> Result<Reply, CallError> {
    let mut stream = UnixStream::connect(socket)
        .map_err(|e| CallError::Connect(format!("Cannot connect to {}: {}", socket.display(), e)))?;
    let timeout = Some(timeout.max(Duration::from_millis(1)));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);

    // A failed write is not the end: the panel may have refused the request
    // early (over the size limit, say) and the reason is in its reply.
    let _ = stream.write_all(request_line(method, args).as_bytes());

    let mut line = Vec::new();
    let timed_out = match BufReader::new(stream.take(MAX_REPLY)).read_until(b'\n', &mut line) {
        Ok(_) => false,
        Err(e) => matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut),
    };
    read_reply(method, &String::from_utf8_lossy(&line), timed_out)
}

/// Does `path` name a socket (whether or not anything is listening)?
pub fn present(path: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    std::fs::metadata(path).map(|m| m.file_type().is_socket()).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;

    /// One-shot server: answers the first connection with `reply` and
    /// returns the request line it received.
    fn serve(tag: &str, reply: &'static [u8], read_request: bool) -> (PathBuf, std::thread::JoinHandle<String>) {
        let path = std::env::temp_dir().join(format!("api-rt-{}-{}.sock", tag, std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let handle = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut request = String::new();
            if read_request {
                let _ = BufReader::new(conn.try_clone().unwrap()).read_line(&mut request);
            }
            let _ = conn.write_all(reply);
            if !read_request {
                // let the client run into a closed socket while still writing
                drop(conn);
            }
            request
        });
        (path, handle)
    }

    #[test]
    fn request_and_reply() {
        let (path, server) = serve("ok", b"{\"return\":{\"a\":1},\"error\":false,\"messages\":[]}\n", true);
        let args = [Value::Str("x/y".into()), Value::Int(3), Value::Null];
        let reply = call(&path, "file_stat", &args, Duration::from_secs(5)).unwrap();
        assert_eq!(server.join().unwrap(), "{\"cmd\":\"file_stat\",\"args\":[\"x\\/y\",3,null]}\n");
        assert_eq!(json::encode(&reply.value), r#"{"a":1}"#);
        assert!(reply.messages.is_empty());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn null_return_is_a_reply() {
        let r = read_reply("m", r#"{"return":null}"#, false).unwrap();
        assert_eq!(r.value, Value::Null);
    }

    #[test]
    fn messages_and_errors() {
        let line = r#"{"return":true,"messages":[{"severity":8,"message":"careful"},{"severity":4,"message":"fyi"},{"severity":2,"message":"old"},{"severity":1,"message":"dbg"}]}"#;
        let r = read_reply("m", line, false).unwrap();
        assert_eq!(r.notices(), ["WARNING: careful", "INFO: fyi", "DEPRECATED: old", "DEBUG: dbg"]);

        let line = r#"{"return":false,"error":true,"messages":[{"severity":8,"message":"w"},{"severity":16,"message":"no such file"},{"severity":64,"message":"and worse"}]}"#;
        match read_reply("file_stat", line, false) {
            Err(CallError::Failed { error, messages }) => {
                assert_eq!(error, "no such file\nand worse");
                assert_eq!(notices(&messages), ["WARNING: w"]);
            }
            other => panic!("{:?}", other),
        }
        // error flag without an error-class message
        match read_reply("file_stat", r#"{"return":null,"error":1,"messages":[]}"#, false) {
            Err(CallError::Failed { error, .. }) => assert_eq!(error, "file_stat failed"),
            other => panic!("{:?}", other),
        }
        // "error": false / 0 / "" / [] are not errors
        assert!(read_reply("m", r#"{"return":1,"error":0}"#, false).is_ok());
        assert!(read_reply("m", r#"{"return":1,"error":[]}"#, false).is_ok());
    }

    #[test]
    fn every_class() {
        let m = |severity: Option<i64>| Message { severity, text: String::new() };
        let classes = [
            (0x00, "SUCCESS", false),
            (0x01, "DEBUG", false),
            (0x02, "DEPRECATED", false),
            (0x04, "INFO", false),
            (0x08, "WARNING", false),
            (0x10, "ERROR", true),
            (0x20, "REPORT", false),
            (0x40, "FATAL", true),
            (0x80, "EXCEPTION", true),
        ];
        for (number, name, error) in classes {
            assert_eq!((m(Some(number)).label(), m(Some(number)).is_error()), (Some(name), error), "{:#x}", number);
        }
        // not a class: an error without a name
        for other in [Some(0x03), Some(0x18), Some(0xff), Some(0x100), Some(-1), None] {
            assert_eq!((m(other).label(), m(other).is_error()), (None, true), "{:?}", other);
        }

        // a success message is not an error, on a call that fails either
        // nor is a report
        let line = r#"{"return":false,"error":true,"messages":[{"severity":0,"message":"step one done"},{"severity":64,"message":"out of memory"},{"severity":128,"message":"boom"},{"severity":32,"message":"filed"}]}"#;
        match read_reply("m", line, false) {
            Err(CallError::Failed { error, messages }) => {
                assert_eq!(error, "out of memory\nboom");
                assert_eq!(notices(&messages), ["SUCCESS: step one done", "REPORT: filed"]);
            }
            other => panic!("{:?}", other),
        }
        match read_reply("file_stat", r#"{"return":false,"error":true,"messages":[{"severity":32,"message":"filed"}]}"#, false) {
            Err(CallError::Failed { error, .. }) => assert_eq!(error, "file_stat failed"),
            other => panic!("{:?}", other),
        }
        let line = r#"{"return":true,"messages":[{"severity":0,"message":"saved"}]}"#;
        assert_eq!(read_reply("m", line, false).unwrap().notices(), ["SUCCESS: saved"]);
    }

    #[test]
    fn unusable_replies() {
        for line in ["", "garbage", "[1,2]", "{\"error\":true}", "\"return\""] {
            assert_eq!(read_reply("m", line, false), Err(CallError::NoReply("No reply from panel".into())), "{:?}", line);
        }
        assert_eq!(read_reply("m", "", true), Err(CallError::NoReply("Timed out waiting on panel".into())));
    }

    #[test]
    fn connect_failure_is_distinct() {
        let missing = Path::new("/nonexistent/dir/panel.sock");
        assert!(matches!(call(missing, "m", &[], Duration::from_secs(1)), Err(CallError::Connect(_))));
        assert!(!present(missing));
    }

    #[test]
    fn early_refusal_still_yields_the_reason() {
        // The server answers without reading; the request is far larger
        // than a socket buffer, so the client's write fails midway.
        let (path, server) =
            serve("refuse", b"{\"return\":null,\"error\":true,\"messages\":[{\"severity\":16,\"message\":\"request too large\"}]}\n", false);
        let big = [Value::Str("x".repeat(4 << 20))];
        match call(&path, "m", &big, Duration::from_secs(5)) {
            Err(CallError::Failed { error, .. }) => assert_eq!(error, "request too large"),
            other => panic!("{:?}", other),
        }
        let _ = server.join();
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn times_out() {
        let path = std::env::temp_dir().join(format!("api-rt-slow-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut buf = [0u8; 64];
            let _ = conn.read(&mut buf);
            std::thread::sleep(Duration::from_millis(400));
        });
        let r = call(&path, "m", &[], Duration::from_millis(100));
        assert_eq!(r, Err(CallError::NoReply("Timed out waiting on panel".into())));
        let _ = server.join();
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn names() {
        assert_eq!(method_name("admin:add-site"), "admin_add_site");
        assert_eq!(method_name("admin_add_site"), "admin_add_site");
        assert_eq!(command_name("admin_add_site"), "admin:add-site");
        assert_eq!(command_name("admin:add-site"), "admin:add-site");
        assert_eq!(command_name("file:get_acls"), "file:get-acls");
        assert_eq!(command_name("whoami"), "whoami");
    }
}
