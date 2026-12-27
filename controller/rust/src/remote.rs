//! TLS 1.3 mutual authentication for the read-only remote inspection authority.

use crate::authority::{self, Inspection, Mode, Operation, remote_report, valid_receiver};
use crate::enrollment;
use crate::http::{self, DeadlineStream};
use crate::safe_fs::read_private;
use crate::{Error, Result, digest};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime, pem::PemObject};
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection, StreamOwned,
};
use serde_json::{Value, json};
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

const PATH: &str = "/v1/inspection";
const BODY_LIMIT: usize = 4096;
const TLS_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_DNS_RESOLUTIONS: usize = 16;
const MAX_DNS_ADDRESSES: usize = 32;
static ACTIVE_RESOLVERS: AtomicUsize = AtomicUsize::new(0);
const CERT_START: &str = "-----BEGIN CERTIFICATE-----";
const CERT_END: &str = "-----END CERTIFICATE-----";

#[derive(Clone, Debug)]
pub struct TlsFiles {
    pub ca: PathBuf,
    pub cert: PathBuf,
    pub key: PathBuf,
}

impl TlsFiles {
    fn load(
        &self,
    ) -> Result<(
        RootCertStore,
        Vec<CertificateDer<'static>>,
        PrivateKeyDer<'static>,
    )> {
        let mut roots = RootCertStore::empty();
        for root in certificates(&self.ca)? {
            roots
                .add(root)
                .map_err(|_| Error("invalid TLS trust root"))?;
        }
        let identity = certificates(&self.cert)?;
        let key_bytes = read_private(&self.key)?;
        let key = PrivateKeyDer::from_pem_slice(&key_bytes)
            .map_err(|_| Error("invalid TLS private key"))?;
        Ok((roots, identity, key))
    }
}

fn certificates(path: &Path) -> Result<Vec<CertificateDer<'static>>> {
    let bytes = read_private(path)?;
    let certificates = CertificateDer::pem_slice_iter(&bytes)
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| Error("invalid TLS certificate"))?;
    if certificates.is_empty() {
        return Err(Error("invalid TLS certificate"));
    }
    Ok(certificates)
}

fn fingerprint(path: &Path) -> Result<String> {
    let pem_bytes = read_private(path)?;
    let pem = std::str::from_utf8(&pem_bytes)
        .map_err(|_| Error("provide one leaf certificate"))?
        .trim();
    pem.strip_prefix(CERT_START)
        .and_then(|text| {
            text.strip_prefix("\r\n")
                .or_else(|| text.strip_prefix('\n'))
        })
        .and_then(|text| text.strip_suffix(CERT_END))
        .filter(|text| {
            !text.is_empty()
                && text.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric()
                        || matches!(byte, b'+' | b'/' | b'=' | b'\r' | b'\n')
                })
        })
        .ok_or(Error("provide one leaf certificate"))?;
    let certificate = CertificateDer::from_pem_slice(pem.as_bytes())
        .map_err(|_| Error("provide one leaf certificate"))?;
    let leaf = webpki::EndEntityCert::try_from(&certificate)
        .map_err(|_| Error("provide a valid TLS client leaf certificate"))?;
    // Enrollment receives the leaf only. Check its own validity and client
    // usage without a trust store; only the broker's handshake establishes trust.
    if !matches!(
        leaf.verify_for_usage(
            &[],
            &[],
            &[],
            UnixTime::now(),
            webpki::KeyUsage::client_auth(),
            None,
            None
        ),
        Err(webpki::Error::UnknownIssuer),
    ) {
        return Err(Error("provide a valid TLS client leaf certificate"));
    }
    Ok(digest(certificate.as_ref()))
}

pub fn enroll(path: &Path, grant: &str, host: &str, certificate: &Path) -> Result<()> {
    enrollment::enroll_digest(path, grant, host, &fingerprint(certificate)?, Mode::Remote)
}

pub fn rotate(path: &Path, grant: &str, certificate: &Path) -> Result<()> {
    enrollment::rotate_digest(path, grant, &fingerprint(certificate)?, Mode::Remote)
}

#[allow(
    deprecated,
    reason = "use the established TLS 1.3 provider compatible with the rc5 clients"
)]
fn crypto_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

fn server_configuration(files: &TlsFiles) -> Result<ServerConfig> {
    let (roots, certs, key) = files.load()?;
    let provider = Arc::new(crypto_provider());
    let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
        Arc::new(roots),
        provider.clone(),
    )
    .build()
    .map_err(|_| Error("invalid TLS client verifier"))?;
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| Error("invalid TLS server configuration"))?
        .with_client_cert_verifier(verifier)
        .with_single_cert(certs, key)
        .map_err(|_| Error("invalid TLS server identity"))?;
    config.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
    config.send_tls13_tickets = 0;
    Ok(config)
}

fn client_configuration(files: &TlsFiles) -> Result<ClientConfig> {
    let (roots, certs, key) = files.load()?;
    let mut config = ClientConfig::builder_with_provider(Arc::new(crypto_provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| Error("invalid TLS client configuration"))?
        .with_root_certificates(roots)
        .with_client_auth_cert(certs, key)
        .map_err(|_| Error("invalid TLS client identity"))?;
    config.resumption = rustls::client::Resumption::disabled();
    Ok(config)
}

fn handle(socket: TcpStream, root: &Path, config: Arc<ServerConfig>) -> Result<()> {
    let connection =
        ServerConnection::new(config).map_err(|_| Error("TLS handshake unavailable"))?;
    let socket = DeadlineStream::new(socket, TLS_TIMEOUT);
    let deadline = socket.deadline() - Duration::from_millis(500);
    let mut tls = StreamOwned::new(connection, socket);
    let request = http::read_request(&mut tls, BODY_LIMIT);
    let result = match request {
        Ok(request)
            if request.method == "POST"
                && request.path == PATH
                && request.is_json()
                && ![
                    "Authorization",
                    "X-Client-Cert",
                    "X-Forwarded-Client-Cert",
                    "Forwarded",
                ]
                .iter()
                .any(|name| request.has_header(name)) =>
        {
            let peer = tls.conn.peer_certificates().and_then(|certs| certs.first());
            match (serde_json::from_slice(&request.body), peer) {
                (Ok(payload), Some(peer)) => {
                    authority::inspect_remote(root, payload, peer.as_ref(), deadline)
                }
                _ => remote_report("refused"),
            }
        }
        _ => remote_report("refused"),
    };
    http::write_response(
        &mut tls,
        "200 OK",
        "application/json",
        result.to_string().as_bytes(),
    )?;
    tls.conn.send_close_notify();
    tls.flush()?;
    Ok(())
}

pub fn serve(path: &Path, files: &TlsFiles, host: Ipv4Addr, port: u16) -> Result<()> {
    if authority::authority_mode(path)? != Mode::Remote {
        return Err(Error("a remote-only authority is required"));
    }
    let root = std::path::absolute(path)?;
    let configuration = Arc::new(server_configuration(files)?);
    let listener = TcpListener::bind((host, port))?;
    println!(
        "{}",
        json!({"port": listener.local_addr()?.port(), "dry_run": true})
    );
    std::io::stdout().flush()?;
    http::serve(listener, None, move |socket| {
        let _ = handle(socket, &root, configuration.clone());
    })
}

// The system resolver has no deadline API. Bound both its share of the
// client deadline and the number of requests that can outlive the caller.
struct ResolverPermit;

impl ResolverPermit {
    fn acquire() -> Result<Self> {
        ACTIVE_RESOLVERS
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |active| {
                (active < MAX_DNS_RESOLUTIONS).then_some(active + 1)
            })
            .map_err(|_| Error("remote resolver is busy"))?;
        Ok(Self)
    }
}

impl Drop for ResolverPermit {
    fn drop(&mut self) {
        ACTIVE_RESOLVERS.fetch_sub(1, Ordering::Release);
    }
}

fn resolve(host: &str, port: u16, deadline: Instant) -> Result<Vec<SocketAddr>> {
    if let Ok(address) = host.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(address, port)]);
    }
    let permit = ResolverPermit::acquire()?;
    let host = host.to_owned();
    let (send, receive) = mpsc::sync_channel(1);
    std::thread::Builder::new().spawn(move || {
        let _permit = permit;
        let addresses = (host.as_str(), port)
            .to_socket_addrs()
            .map(|addresses| addresses.take(MAX_DNS_ADDRESSES).collect());
        let _ = send.send(addresses);
    })?;
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .ok_or(Error("remote endpoint unavailable"))?;
    let addresses = receive
        .recv_timeout(remaining)
        .map_err(|_| Error("remote endpoint unavailable"))??;
    Ok(addresses)
}

pub struct Client {
    hostname: String,
    host_header: String,
    port: u16,
    receiver: String,
    config: Arc<ClientConfig>,
}

impl Client {
    pub fn new(endpoint: &str, files: &TlsFiles, receiver: &str) -> Result<Self> {
        let invalid = Error("invalid remote inspection endpoint or receiver");
        let raw = endpoint.strip_prefix("https://").ok_or(Error(invalid.0))?;
        let raw_host = raw.strip_suffix('/').unwrap_or(raw);
        let (raw_name, port) = raw_host.rsplit_once(':').ok_or(Error(invalid.0))?;
        let port = port
            .parse::<u16>()
            .ok()
            .filter(|port| *port > 0)
            .ok_or(Error(invalid.0))?;
        let url = url::Url::parse(endpoint).map_err(|_| Error(invalid.0))?;
        let hostname = match url.host() {
            Some(url::Host::Domain(name)) => name.to_owned(),
            Some(url::Host::Ipv4(ip)) => ip.to_string(),
            Some(url::Host::Ipv6(ip)) => ip.to_string(),
            None => return Err(invalid),
        };
        if raw_name.contains(['@', '/', '\\', '?', '#', '\r', '\n', '\t'])
            || !valid_receiver(receiver)
            || url.path() != "/"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(invalid);
        }
        ServerName::try_from(hostname.clone()).map_err(|_| Error(invalid.0))?;
        let host_header = if matches!(url.host(), Some(url::Host::Ipv6(_))) {
            format!("[{hostname}]:{port}")
        } else {
            format!("{hostname}:{port}")
        };
        Ok(Self {
            hostname,
            host_header,
            port,
            receiver: receiver.to_owned(),
            config: Arc::new(client_configuration(files)?),
        })
    }

    fn call(&self, operation: Operation, grant: &str, deadline: Instant) -> Result<Value> {
        if !authority::valid_id(grant) {
            return Err(Error("invalid grant id"));
        }
        let deadline = deadline.min(Instant::now() + TLS_TIMEOUT);
        let addresses = resolve(&self.hostname, self.port, deadline)?;
        let socket = addresses
            .into_iter()
            .find_map(|address| {
                let remaining = deadline.checked_duration_since(Instant::now())?;
                TcpStream::connect_timeout(&address, remaining).ok()
            })
            .ok_or(Error("remote endpoint unavailable"))?;
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or(Error("remote endpoint unavailable"))?;
        let server_name = ServerName::try_from(self.hostname.clone())
            .map_err(|_| Error("invalid TLS server name"))?;
        let connection = ClientConnection::new(self.config.clone(), server_name)
            .map_err(|_| Error("TLS handshake unavailable"))?;
        let mut tls = StreamOwned::new(connection, DeadlineStream::new(socket, remaining));
        let body =
            json!({"operation": operation.as_str(), "grant_id": grant, "receiver": self.receiver})
                .to_string();
        write!(
            tls,
            "POST {PATH} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            self.host_header,
            body.len()
        )?;
        tls.write_all(body.as_bytes())?;
        tls.flush()?;
        let response: Value = serde_json::from_slice(&http::read_response(&mut tls, BODY_LIMIT)?)?;
        if response["status"] != operation.expected()
            || response["dry_run"] != true
            || response["executed"] != false
        {
            return Err(Error("remote request refused"));
        }
        Ok(remote_report(operation.expected()))
    }
}

impl Inspection for Client {
    fn inspect(&self, operation: Operation, grant_id: &str) -> Value {
        self.inspect_until(operation, grant_id, Instant::now() + TLS_TIMEOUT)
    }

    fn inspect_until(&self, operation: Operation, grant_id: &str, deadline: Instant) -> Value {
        self.call(operation, grant_id, deadline)
            .unwrap_or_else(|_| remote_report("refused"))
    }
}
