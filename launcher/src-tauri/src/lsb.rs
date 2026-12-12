//! A LandSandBoat sign-in, for checking an account's credentials from the launcher: xiloader's auth
//! exchange (xi-on-anything host/lsb_login.c, xiloader src/network.cpp). One JSON request over TLS
//! to the auth port - command 0x10 (login), the username, password, one-time code and loader
//! version - and one JSON reply: `result` 1 with `account_id` and `session_hash`, another result,
//! or `error_message`. Current servers take TLS 1.3 only (LandSandBoat src/login/handler.h).
//!
//! Servers check the loader version's major.minor and refuse another with an error_message naming
//! theirs ("Please update to version '2.0.x'"): 2.2 is sent first, and a refusal naming another
//! version is signed in again with that one (as host64 does), which is remembered per server.
//!
//! It opens no data connection. The session hash it gets back is kept: it is the account's
//! credential on the profile server (the provider's friends feature), and Play hands it to host64
//! (FFXI_LSB_SESSION) so the game signs in with it instead of signing in again, which would replace
//! it. Every connection here is TLS 1.3, certificates unchecked, as xiloader's.

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, SubjectPublicKeyInfoDer, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme, StreamOwned};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// xiloader's version, which the server checks major.minor of (src/main.cpp): the one sent first.
pub const LOADER_VERSION: [u32; 3] = [2, 2, 0];

/// The versions servers asked for, by server, this run.
fn adopted() -> &'static Mutex<HashMap<String, [u32; 3]>> {
    static ADOPTED: OnceLock<Mutex<HashMap<String, [u32; 3]>>> = OnceLock::new();
    ADOPTED.get_or_init(Default::default)
}

/// The loader version `server` signs in with: the one it asked for, else LOADER_VERSION.
pub fn loader_version(server: &str) -> [u32; 3] {
    adopted().lock().unwrap().get(server).copied().unwrap_or(LOADER_VERSION)
}

/// The version a refusal names, an x (or *, or a missing patch) as 0. Servers word it differently -
/// "Unsupported ... version 1.0.0.\nThis server requires version 2.2.x.", "Please update to version
/// '2.0.x'.\nYour client reported '2.2.0'." - so every major.minor[.patch] in the message is a
/// candidate, and the last one other than the version sent wins (host64's server_version).
fn server_version(message: &str, sent: [u32; 3]) -> Option<[u32; 3]> {
    let b = message.as_bytes();
    let mut want = None;
    let mut i = 0;
    while i < b.len() {
        // a number not preceded by a digit or a dot starts a candidate
        if !b[i].is_ascii_digit() || (i > 0 && (b[i - 1] == b'.' || b[i - 1].is_ascii_digit())) {
            i += 1;
            continue;
        }
        let mut v = [0u32; 3];
        let mut parts = 0;
        let mut j = i;
        while parts < 3 {
            if b[j].is_ascii_digit() {
                let end = b[j..].iter().position(|c| !c.is_ascii_digit()).map_or(b.len(), |n| j + n);
                match message[j..end].parse::<u32>() {
                    Ok(n) if n <= 65535 => v[parts] = n,
                    _ => break,
                }
                parts += 1;
                j = end;
            } else if parts == 2 && matches!(b[j], b'x' | b'X' | b'*') {
                parts += 1;
                j += 1;
            } else {
                break;
            }
            let next_ok = b.get(j + 1).is_some_and(|c| c.is_ascii_digit() || matches!(c, b'x' | b'X' | b'*'));
            if parts == 3 || b.get(j) != Some(&b'.') || !next_ok {
                break;
            }
            j += 1;
        }
        if parts >= 2 && v != sent {
            want = Some(v);
        }
        i = j.max(i + 1);
    }
    want
}
pub const AUTH_PORT: u16 = 54231;

/// Private servers present self-signed certificates: xiloader and host64 accept any, and so does
/// this. The handshake signature is still checked.
#[derive(Debug)]
struct AnyCertificate(Arc<rustls::crypto::CryptoProvider>);

impl ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        // webpki refuses X.509 v1 certificates, which LandSandBoat's generated ones often are, so
        // check the signature against the certificate's public key directly
        let spki = subject_public_key_info(cert)
            .ok_or(rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding))?;
        rustls::crypto::verify_tls13_signature_with_raw_key(
            message,
            &SubjectPublicKeyInfoDer::from(spki),
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// One DER element: (tag, contents, the rest of the input).
fn der_element(input: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = input.split_first()?;
    let (&first, mut rest) = rest.split_first()?;
    let len = if first < 0x80 {
        first as usize
    } else {
        let n = (first & 0x7f) as usize;
        if n == 0 || n > 4 || rest.len() < n {
            return None;
        }
        let len = rest[..n].iter().fold(0usize, |acc, &b| acc << 8 | b as usize);
        rest = &rest[n..];
        len
    };
    (rest.len() >= len).then(|| (tag, &rest[..len], &rest[len..]))
}

/// The DER-encoded SubjectPublicKeyInfo of an X.509 certificate of any version.
fn subject_public_key_info<'a>(cert: &'a [u8]) -> Option<&'a [u8]> {
    let (0x30, cert, _) = der_element(cert)? else { return None };
    let (0x30, mut tbs, _) = der_element(cert)? else { return None };
    // the explicit [0] version is absent from v1 certificates
    if tbs.first() == Some(&0xa0) {
        tbs = der_element(tbs)?.2;
    }
    // serialNumber, signature, issuer, validity, subject
    for _ in 0..5 {
        tbs = der_element(tbs)?.2;
    }
    let (0x30, _, after) = der_element(tbs)? else { return None };
    Some(&tbs[..tbs.len() - after.len()])
}

/// One client configuration for every connection, so the profile server's session tickets are
/// reused (xiloader's relay does the same).
fn tls_config() -> Arc<ClientConfig> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let config = ClientConfig::builder_with_provider(provider.clone())
                .with_protocol_versions(&[&rustls::version::TLS13])
                .expect("ring supports TLS 1.3")
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(AnyCertificate(provider)))
                .with_no_client_auth();
            Arc::new(config)
        })
        .clone()
}

pub type Tls = StreamOwned<ClientConnection, TcpStream>;

/// A TLS connection to one of the server's ports. `what` names the port in errors.
pub fn connect(server: &str, port: u16, what: &str) -> Result<Tls, String> {
    // an IP address or a name; neither is checked, but the handshake needs one
    let name = ServerName::try_from(server.to_string()).map_err(|_| format!("\"{server}\" is not a server name"))?;
    let conn = ClientConnection::new(tls_config(), name).map_err(|e| e.to_string())?;
    let addr = (server, port)
        .to_socket_addrs()
        .map_err(|e| format!("cannot find {server}: {e}"))?
        .next()
        .ok_or_else(|| format!("cannot find {server}"))?;
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(10))
        .map_err(|e| format!("cannot reach the {what} at {server}:{port}: {e}"))?;
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = tcp.set_write_timeout(Some(Duration::from_secs(15)));
    Ok(StreamOwned::new(conn, tcp))
}

fn exchange(server: &str, port: u16, request: &str) -> Result<Value, String> {
    let mut tls = connect(server, port, "login server")?;
    tls.write_all(request.as_bytes())
        .and_then(|_| tls.flush())
        .map_err(|e| format!("the TLS connection to the login server failed: {e}"))?;
    // the reply is one JSON object; read until it parses or the server closes
    let mut reply = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match tls.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                reply.extend_from_slice(&buf[..n]);
                if let Ok(v) = serde_json::from_slice::<Value>(&reply) {
                    return Ok(v);
                }
            }
            // LandSandBoat closes without a word on a name or password it calls malformed (too long,
            // or characters it does not take: auth_session.cpp isStringMalformed)
            Err(e) if reply.is_empty() && e.kind() == std::io::ErrorKind::UnexpectedEof => {
                return Err("The login server closed the connection without answering: it does not take the account name or password as typed (too long, or characters it refuses).".into())
            }
            Err(e) if reply.is_empty() => return Err(format!("the login server did not reply: {e}")),
            Err(_) => break,
        }
    }
    serde_json::from_slice(&reply).map_err(|_| "the login server's reply is not JSON".into())
}

/// A signed-in account: its id, and the session hash that is also its credential on the profile
/// server (lsbpol.rs) and, handed to host64, the game's sign-in.
#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Session {
    pub account_id: u32,
    pub hash: [u8; 16],
}

impl Session {
    /// host64's FFXI_LSB_SESSION: the account id, a colon, the hash in hex.
    pub fn env_value(&self) -> String {
        let hex: String = self.hash.iter().map(|b| format!("{b:02x}")).collect();
        format!("{}:{hex}", self.account_id)
    }
}

impl std::fmt::Debug for Session {
    // the hash is a credential: never in a log
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Session {{ account_id: {} }}", self.account_id)
    }
}

/// The session hash in a login reply: 16 numbers, signed or not.
fn session_hash(reply: &Value) -> Option<[u8; 16]> {
    let list = reply.get("session_hash")?.as_array()?;
    if list.len() != 16 {
        return None;
    }
    let mut hash = [0u8; 16];
    for (b, v) in hash.iter_mut().zip(list) {
        *b = v.as_i64()? as u8;
    }
    Some(hash)
}

/// Signs in once. Each sign-in replaces the account's session hash on the server, so the one
/// returned is the only one that works afterwards. `otp` empty for an account without two-factor
/// sign-in.
pub fn sign_in(server: &str, port: u16, user: &str, password: &str, otp: &str) -> Result<Session, String> {
    let mut version = loader_version(server);
    let mut attempt = 0;
    let reply = loop {
        let request = json!({
            "command": 16,
            "username": user,
            "password": password,
            "new_password": "",
            "otp": otp,
            "trust_this_computer": false,
            "trust_token": "",
            "version": version,
        })
        .to_string();
        let reply = exchange(server, if port == 0 { AUTH_PORT } else { port }, &request)?;
        // a refusal naming another version: sign in again with that one, a few times at most
        let message = reply.get("error_message").and_then(Value::as_str).unwrap_or("");
        match server_version(message, version) {
            Some(want) if attempt < 3 => {
                adopted().lock().unwrap().insert(server.to_string(), want);
                version = want;
                attempt += 1;
            }
            _ => break reply,
        }
    };
    if let Some(msg) = reply.get("error_message").and_then(Value::as_str).filter(|m| !m.is_empty()) {
        let one_line: Vec<&str> = msg.split_whitespace().collect();
        return Err(format!("The server says: {}", one_line.join(" ")));
    }
    // LandSandBoat src/login/auth_session.h login_result; xiloader src/command_handler.h
    match reply.get("result").and_then(Value::as_i64) {
        Some(1) => {
            let account_id = reply
                .get("account_id")
                .and_then(Value::as_u64)
                .and_then(|id| u32::try_from(id).ok())
                .ok_or("The login server sent no account id.")?;
            let hash = session_hash(&reply).ok_or("The login server sent no session hash.")?;
            Ok(Session { account_id, hash })
        }
        Some(0) => Err("This account may not sign in (it is suspended or banned).".into()),
        Some(2) if otp.is_empty() => Err("Invalid username or password.".into()),
        Some(2) => Err("Invalid username, password or one-time code.".into()),
        Some(0x0A) => Err("This account is already signed in.".into()),
        Some(0x0B) => Err("The server does not accept this loader version.".into()),
        Some(0x13) => Err("The server wants your one-time code.".into()),
        Some(r) => Err(format!("The login server answered {r}.")),
        None => Err("The login server's reply has no result.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::server_version;

    #[test]
    fn a_refusal_names_the_version_to_use() {
        let lsb = "Your xiloader is too old.\nPlease update to version '2.0.x'.\nYour client reported '2.2.0'.";
        assert_eq!(server_version(lsb, [2, 2, 0]), Some([2, 0, 0]));
        assert_eq!(server_version("Unsupported version 2.2.0.\nThis server requires version 2.1.x.", [2, 2, 0]), Some([2, 1, 0]));
        assert_eq!(server_version("Needs 2.3", [2, 2, 0]), Some([2, 3, 0]));
        assert_eq!(server_version("Needs 2.2.x", [2, 2, 0]), None); // the one sent: nothing to change
        assert_eq!(server_version("Invalid username or password.", [2, 2, 0]), None);
        assert_eq!(server_version("Try again in 5 minutes.", [2, 2, 0]), None);
    }

    /// Against a local stand-in for LandSandBoat's auth port (TLS 1.3 only, password "pw"):
    /// LSB_TEST_PORT=<port> cargo test -- --ignored lsb
    #[test]
    #[ignore]
    fn lsb_signs_in_over_tls13() {
        let port: u16 = std::env::var("LSB_TEST_PORT").expect("LSB_TEST_PORT").parse().unwrap();
        let pw = std::env::var("LSB_TEST_PASSWORD").unwrap_or_else(|_| "pw".into());
        match super::sign_in("127.0.0.1", port, "tester", &pw, "") {
            Ok(s) => println!("signed in: account {}", s.account_id),
            Err(e) => println!("refused: {e}"),
        }
    }
}
