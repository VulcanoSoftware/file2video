//! Small servers on this computer, for tests that need a website.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};

pub struct Request {
    pub line: String,
    pub fields: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

fn read(from: &mut BufReader<TcpStream>) -> Option<Request> {
    let mut line = String::new();
    from.read_line(&mut line).ok().filter(|&count| count > 0)?;
    let mut fields = BTreeMap::new();
    loop {
        let mut field = String::new();
        from.read_line(&mut field).ok()?;
        let Some((name, value)) = field.trim().split_once(':') else {
            break;
        };
        fields.insert(name.to_ascii_lowercase(), value.trim().to_owned());
    }
    let length = fields.get("content-length");
    let mut body = vec![0; length.map_or(0, |length| length.parse().unwrap())];
    from.read_exact(&mut body).ok()?;
    Some(Request { line, fields, body })
}

pub fn answer(to: &mut TcpStream, status: &str, fields: &str, body: &str) {
    let _ = write!(
        to,
        "HTTP/1.1 {status}\r\n{fields}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
}

/// Answers every request with `handle`, which also gets the port. That gives
/// false when the connection breaks.
pub fn start(
    handle: impl Fn(&Request, u16, &mut TcpStream) -> bool + Send + Sync + 'static,
) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = std::sync::Arc::new(handle);
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let (client, handle) = (client.unwrap(), handle.clone());
            std::thread::spawn(move || {
                let mut to = client.try_clone().unwrap();
                let mut from = BufReader::new(client);
                while let Some(request) = read(&mut from) {
                    let handled = std::panic::AssertUnwindSafe(|| handle(&request, port, &mut to));
                    // The program would try again for an hour.
                    let Ok(open) = std::panic::catch_unwind(handled) else {
                        std::process::exit(1);
                    };
                    if !open {
                        let _ = to.shutdown(std::net::Shutdown::Both);
                        break;
                    }
                }
            });
        }
    });
    port
}

/// Bytes that nothing can make smaller.
pub fn noise(size: usize) -> Vec<u8> {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut data = Vec::with_capacity(size + 8);
    while data.len() < size {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        data.extend_from_slice(&state.to_le_bytes());
    }
    data.truncate(size);
    data
}
