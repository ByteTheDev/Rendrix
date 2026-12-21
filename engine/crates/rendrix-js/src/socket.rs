//! Native WebSocket setup. Keep a shutdown handle in the host before doing a
//! blocking TLS or HTTP handshake. No lock is held during network I/O.
use crate::host::{ws_refusal, Permissions};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::{Mutex, Weak};
use std::time::Duration;
use tungstenite::{stream::MaybeTlsStream, ClientRequestBuilder, HandshakeError, WebSocket};

#[derive(Default)]
pub(crate) struct SocketOwner(Mutex<Option<TcpStream>>);

impl Drop for SocketOwner {
    fn drop(&mut self) {
        if let Some(stream) = self.0.get_mut().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

pub(crate) fn connect(
    owner: Weak<SocketOwner>,
    network: bool,
    mut url: String,
    protocols: Vec<String>,
    origin: Option<String>,
) -> Result<(WebSocket<MaybeTlsStream<TcpStream>>, String), String> {
    let permissions = Permissions {
        network,
        ..Default::default()
    };
    for _ in 0..=3 {
        if let Some(reason) = ws_refusal(&permissions, &url) {
            return Err(reason);
        }
        let uri = url
            .parse::<tungstenite::http::Uri>()
            .map_err(|e| e.to_string())?;
        let host = uri.host().ok_or("missing host")?.trim_matches(['[', ']']);
        let port = uri
            .port_u16()
            .unwrap_or(if url.starts_with("wss:") { 443 } else { 80 });
        let timeout = Duration::from_secs(10);
        let mut stream = None;
        for address in (host, port).to_socket_addrs().map_err(|e| e.to_string())? {
            if owner.strong_count() == 0 {
                return Err("socket closed".into());
            }
            if let Ok(tcp) = TcpStream::connect_timeout(&address, timeout) {
                stream = Some(tcp);
                break;
            }
        }
        let stream = stream.ok_or("connection failed")?;
        stream.set_nodelay(true).map_err(|e| e.to_string())?;
        stream
            .set_read_timeout(Some(timeout))
            .map_err(|e| e.to_string())?;
        stream
            .set_write_timeout(Some(timeout))
            .map_err(|e| e.to_string())?;
        {
            let owner = owner.upgrade().ok_or("socket closed")?;
            let handle = stream.try_clone().map_err(|e| e.to_string())?;
            *owner.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
        }
        let mut request = ClientRequestBuilder::new(uri);
        for protocol in &protocols {
            request = request.with_sub_protocol(protocol);
        }
        if let Some(origin) = &origin {
            request = request.with_header("Origin", origin.as_str());
        }
        match tungstenite::client_tls(request, stream) {
            Ok((socket, response)) => {
                let negotiated = response
                    .headers()
                    .get("Sec-WebSocket-Protocol")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_owned();
                return Ok((socket, negotiated));
            }
            Err(HandshakeError::Failure(tungstenite::Error::Http(response)))
                if response.status().is_redirection() =>
            {
                url = response
                    .headers()
                    .get("Location")
                    .and_then(|v| v.to_str().ok())
                    .ok_or("missing redirect location")?
                    .to_owned();
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("too many redirects".into())
}
