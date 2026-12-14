use std::sync::Arc;

use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{ring::default_provider, verify_tls13_signature_with_raw_key},
    pki_types::{
        CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, SubjectPublicKeyInfoDer,
        UnixTime,
    },
    server::AlwaysResolvesServerRawPublicKeys,
    sign::CertifiedKey,
    CertificateError, ClientConfig, DigitallySignedStruct, Error, ServerConfig, SignatureScheme,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_rustls::{client::TlsStream, TlsConnector};

use super::{
    pair, proof_message, read_frame, sha256, write_frame, Authentication, Key, Reprovision,
    Settings,
};

const BINDING: &[u8] = b"EXPORTER-fuzukue-enrollment-v1";

pub fn server(private: &[u8]) -> Result<(Arc<ServerConfig>, Key)> {
    let provider = default_provider();
    let mut private = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(private.to_vec()));
    let signing_key = provider
        .key_provider
        .load_private_key(private.clone_key())?;
    use zeroize::Zeroize;
    match &mut private {
        PrivateKeyDer::Pkcs8(key) => key.zeroize(),
        _ => unreachable!(),
    }
    let spki = signing_key
        .public_key()
        .context("TLS signing key has no public key")?;
    let pin = sha256(spki.as_ref());
    let key = CertifiedKey::new(
        vec![CertificateDer::from(spki.as_ref().to_vec())],
        signing_key,
    );
    let mut config = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(AlwaysResolvesServerRawPublicKeys::new(Arc::new(
            key,
        ))));
    config.send_tls13_tickets = 0;
    Ok((Arc::new(config), pin))
}

#[derive(Debug)]
struct Pinned(Key);

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        additional: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if additional.is_empty() && sha256(certificate.as_ref()) == self.0 {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(Error::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(Error::General("TLS 1.3 is required".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature_with_raw_key(
            message,
            &SubjectPublicKeyInfoDer::from(certificate.as_ref()),
            signature,
            &default_provider().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

pub fn server_binding(connection: &rustls::ServerConnection) -> Result<Key> {
    Ok(connection.export_keying_material([0; 32], BINDING, None)?)
}

/// TLS 1.3 with an exact raw server key pin. The caller must still prove its identity.
pub async fn connect_pinned<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    address: std::net::IpAddr,
    pin: Key,
) -> Result<TlsStream<S>> {
    let config = ClientConfig::builder_with_provider(Arc::new(default_provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned(pin)))
        .with_no_client_auth();
    TlsConnector::from(Arc::new(config))
        .connect(ServerName::IpAddress(address.into()), stream)
        .await
        .map_err(|error| {
            if error
                .get_ref()
                .is_some_and(|source| source.is::<rustls::Error>())
            {
                Reprovision("TLS server authentication failed").into()
            } else {
                anyhow::Error::from(error)
            }
        })
}

pub async fn authenticate<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    settings: &Settings,
    seed: &[u8],
) -> Result<TlsStream<S>> {
    settings.validate()?;
    let key = pair(seed).map_err(|_| Reprovision("The protected device key is invalid"))?;
    if super::public(&key) != settings.client_public {
        return Err(Reprovision("The protected device key does not match this enrollment").into());
    }
    let mut stream = connect_pinned(stream, settings.endpoint.ip(), settings.tls_pin).await?;
    let binding = stream
        .get_ref()
        .1
        .export_keying_material([0; 32], BINDING, None)?;
    write_frame(&mut stream, &Authentication::Identify(settings.delivery)).await?;
    let nonce = match read_frame(&mut stream).await? {
        Authentication::Challenge(nonce) => nonce,
        Authentication::Denied => {
            return Err(Reprovision("The server denied this enrollment").into())
        }
        _ => bail!(Reprovision(
            "The server returned an invalid enrollment challenge"
        )),
    };
    let proof = key.sign(&proof_message(settings, nonce, binding));
    write_frame(&mut stream, &Authentication::Proof(STANDARD.encode(proof))).await?;
    match read_frame(&mut stream).await? {
        Authentication::Accepted => Ok(stream),
        Authentication::Denied => Err(Reprovision("The server denied this enrollment").into()),
        _ => bail!(Reprovision(
            "The server returned an invalid enrollment reply"
        )),
    }
}
