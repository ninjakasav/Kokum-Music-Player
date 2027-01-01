//! Secure connections to the user's servers. Many people run one at home whose certificate nobody has signed
//! but themselves. Kokum accepts it once the user has compared its fingerprint, and then only that one.

use std::io::{Read, Write};
use std::sync::Arc;

use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, aws_lc_rs};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, OtherError, RootCertStore, SignatureScheme,
    StreamOwned,
};
use sha2::{Digest, Sha256};
use ureq::unversioned::transport::{
    Buffers, ConnectProxyConnector, ConnectionDetails, Connector, Either, LazyBuffers, NextTimeout,
    TcpConnector, Transport, TransportAdapter,
};

use crate::{Error, Result};

/// The SHA-256 of a certificate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fingerprint([u8; 32]);

impl Fingerprint {
    fn of(certificate: &CertificateDer) -> Self {
        Self(Sha256::digest(certificate).into())
    }

    /// As other programs show it: pairs of hexadecimal digits with colons between them.
    pub fn parse(text: &str) -> Result<Self> {
        let digits = |pair: &str| pair.len() == 2 && pair.bytes().all(|b| b.is_ascii_hexdigit());
        let bytes: Option<Vec<_>> = text
            .split(':')
            .map(|pair| if !digits(pair) { None } else { u8::from_str_radix(pair, 16).ok() })
            .collect();
        let bytes = bytes.and_then(|bytes| bytes.try_into().ok());
        bytes.map(Self).ok_or_else(|| Error::Settings("This isn't a certificate's fingerprint".into()))
    }
}

impl std::fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let pairs: Vec<_> = self.0.iter().map(|byte| format!("{byte:02X}")).collect();
        f.write_str(&pairs.join(":"))
    }
}

/// A certificate that Kokum doesn't accept by itself.
#[derive(Debug)]
struct Refused {
    fingerprint: Fingerprint,
    reason: &'static str,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.reason)
    }
}

impl std::error::Error for Refused {}

/// What a failed request says about the server's certificate.
pub fn refusal(e: &ureq::Error) -> Option<Error> {
    let e = match e {
        ureq::Error::Rustls(e) => e,
        ureq::Error::Io(e) => e.get_ref()?.downcast_ref()?,
        _ => return None,
    };
    let rustls::Error::Other(OtherError(e)) = e else { return None };
    let refused = e.downcast_ref::<Refused>()?;
    Some(Error::Certificate { reason: refused.reason.into(), fingerprint: refused.fingerprint.to_string() })
}

/// Accepts what is signed as on the web, and the one certificate that the user has allowed.
#[derive(Debug)]
struct Verifier {
    web: Arc<WebPkiServerVerifier>,
    allowed: Option<Fingerprint>,
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        others: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let error = match self.web.verify_server_cert(certificate, others, name, ocsp, now) {
            Ok(verified) => return Ok(verified),
            Err(e) => e,
        };
        let fingerprint = Fingerprint::of(certificate);
        if self.allowed == Some(fingerprint) {
            return Ok(ServerCertVerified::assertion());
        }
        use rustls::CertificateError as C;
        let reason = match error {
            _ if self.allowed.is_some() => "it isn\u{2019}t the one that you have allowed",
            rustls::Error::InvalidCertificate(C::Expired | C::ExpiredContext { .. }) => "it has expired",
            rustls::Error::InvalidCertificate(C::NotValidForName | C::NotValidForNameContext { .. }) => {
                "it is for another address"
            }
            _ => "nobody that Kokum knows has signed it",
        };
        Err(rustls::Error::Other(OtherError(Arc::new(Refused { fingerprint, reason }))))
    }

    // Whoever shows the certificate must also have its key, and nothing else is accepted for that.

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.web.verify_tls12_signature(message, certificate, signed)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.web.verify_tls13_signature(message, certificate, signed)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.web.supported_verify_schemes()
    }
}

/// Connects as ureq does by itself, except for the certificates.
pub fn connector(allowed: Option<Fingerprint>) -> impl Connector {
    let secure = Secure(Arc::new(config(aws_lc_rs::default_provider().into(), allowed)));
    ().chain(ConnectProxyConnector::default()).chain(TcpConnector::default()).chain(secure)
}

fn config(provider: Arc<CryptoProvider>, allowed: Option<Fingerprint>) -> ClientConfig {
    let roots = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    let web = WebPkiServerVerifier::builder_with_provider(roots.into(), provider.clone());
    let web = web.build().expect("there are roots");
    ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("the provider knows all versions")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Verifier { web, allowed }))
        .with_no_client_auth()
}

struct Secure(Arc<ClientConfig>);

impl std::fmt::Debug for Secure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secure")
    }
}

impl<In: Transport> Connector<In> for Secure {
    type Out = Either<In, SecureTransport>;

    fn connect(
        &self,
        details: &ConnectionDetails,
        chained: Option<In>,
    ) -> Result<Option<Self::Out>, ureq::Error> {
        let Some(transport) = chained else { return Ok(None) };
        if !details.needs_tls() || transport.is_tls() {
            return Ok(Some(Either::A(transport)));
        }
        let host = details.uri.host().unwrap_or_default();
        // IPv6 addresses are in brackets.
        let host = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
        let name = ServerName::try_from(host.to_owned()).map_err(|_| ureq::Error::HostNotFound)?;
        let mut connection = ClientConnection::new(self.0.clone(), name)?;
        let mut socket = TransportAdapter::new(transport.boxed(), details.current_time.clone());
        socket.set_timeout(details.timeout);
        connection.complete_io(&mut socket)?;
        let (input, output) = (details.config.input_buffer_size(), details.config.output_buffer_size());
        Ok(Some(Either::B(SecureTransport {
            buffers: LazyBuffers::new(input, output),
            stream: StreamOwned { conn: connection, sock: socket },
        })))
    }
}

struct SecureTransport {
    buffers: LazyBuffers,
    stream: StreamOwned<ClientConnection, TransportAdapter>,
}

impl std::fmt::Debug for SecureTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecureTransport")
    }
}

impl Transport for SecureTransport {
    fn buffers(&mut self) -> &mut dyn Buffers {
        &mut self.buffers
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), ureq::Error> {
        self.stream.sock.set_timeout(timeout);
        Ok(self.stream.write_all(&self.buffers.output()[..amount])?)
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, ureq::Error> {
        self.stream.sock.set_timeout(timeout);
        let read = self.stream.read(self.buffers.input_append_buf())?;
        self.buffers.input_appended(read);
        Ok(read > 0)
    }

    fn is_open(&mut self) -> bool {
        self.stream.sock.get_mut().is_open()
    }

    fn is_tls(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprints_look_as_in_other_programs() {
        let text = Fingerprint::of(&CertificateDer::from_slice(b"abc")).to_string();
        assert!(text.starts_with("BA:78:16:BF:") && text.len() == 95, "{text}");
        assert_eq!(Fingerprint::parse(&text).unwrap().to_string(), text);
        assert_eq!(Fingerprint::parse(&text.to_lowercase()).unwrap().to_string(), text);
        for bad in ["", "BA:78", &text[3..], &format!("{text}:00"), &text.replace("BA", "+A")] {
            assert!(Fingerprint::parse(bad).is_err(), "{bad}");
        }
    }
}
