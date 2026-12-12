use std::io::Read;
use std::sync::OnceLock;
use std::time::Duration;

pub(crate) const USER_AGENT: &str = concat!("Veyra/", env!("CARGO_PKG_VERSION"));
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_READ_TIMEOUT: Duration = Duration::from_secs(12);

pub(crate) struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout_connect(CONNECT_TIMEOUT)
            .max_idle_connections(6)
            .max_idle_connections_per_host(2)
            .user_agent(USER_AGENT)
            .build()
    })
}

pub(crate) fn get(
    url: &str,
    query: &[(&str, &str)],
    read_timeout: Option<Duration>,
    max_bytes: usize,
) -> Result<HttpResponse, String> {
    let deadline = CONNECT_TIMEOUT + read_timeout.unwrap_or(DEFAULT_READ_TIMEOUT);
    let mut request = agent().get(url).timeout(deadline);
    for (key, value) in query {
        request = request.query(key, value);
    }
    let response = match request.call() {
        Ok(response) => response,
        Err(ureq::Error::Status(status, response)) => {
            let body =
                read_limited(response.into_reader(), max_bytes.min(64 * 1024)).unwrap_or_default();
            return Ok(HttpResponse { status, body });
        }
        Err(ureq::Error::Transport(error)) => {
            return Err(format!("Сетевая ошибка: {}", error.kind()));
        }
    };
    let status = response.status();
    let body = read_limited(response.into_reader(), max_bytes)?;
    Ok(HttpResponse { status, body })
}

fn read_limited(reader: impl Read, max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    let limit = (max_bytes as u64).saturating_add(1);
    reader
        .take(limit)
        .read_to_end(&mut body)
        .map_err(|error| format!("Не удалось прочитать HTTP-ответ: {error}"))?;
    if body.len() > max_bytes {
        return Err("Ответ сервера превышает допустимый размер.".into());
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    #[test]
    fn reuses_connection_and_preserves_rate_limit_status() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://{}/lyrics", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut socket = BufReader::new(socket);
            for status in ["200 OK", "429 Too Many Requests"] {
                let mut line = String::new();
                loop {
                    line.clear();
                    assert_ne!(socket.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                }
                write!(
                    socket.get_mut(),
                    "HTTP/1.1 {status}\r\nContent-Length: 2\r\n\r\nok"
                )
                .unwrap();
            }
        });
        let response = get(&url, &[], None, 2).unwrap();
        assert_eq!(response.body, b"ok");
        assert_eq!(get(&url, &[], None, 2).unwrap().status, 429);
        server.join().unwrap();
    }

    #[test]
    fn rejects_oversize_responses_without_reading_the_whole_stream() {
        let mut data = &b"123456789"[..];
        assert!(read_limited(&mut data, 4).is_err());
        assert_eq!(data, b"6789");
    }
}
