//! Session-only PKCS#12 identities for outbound TLS.
use anyhow::{Context, Result, ensure};
use p12_keystore::{KeyStore, KeyStoreEntry, Pkcs12ImportPolicy};
use rustls::{
    pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName},
    sign::{CertifiedKey, SingleCertAndKey},
};
use std::{fmt, net::IpAddr, sync::Arc};

#[derive(Clone)]
pub struct ClientCertificate {
    pub enabled: bool,
    pub subject: String,
    pub issuer: String,
    pub intermediate_ca: String,
    pub key: String,
    pub(crate) resolver: Arc<SingleCertAndKey>,
}

impl fmt::Debug for ClientCertificate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientCertificate")
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

pub(crate) fn host_key(host: &str) -> String {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return ip.to_string();
    }
    host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase()
}

pub fn import(host: &str, bytes: &[u8], password: &str) -> Result<(String, ClientCertificate)> {
    let host = host_key(host.trim());
    ensure!(
        !host.ends_with('.') && ServerName::try_from(host.as_str()).is_ok(),
        "Enter a hostname or IP address without a scheme, port or path"
    );
    let store = KeyStore::from_pkcs12(bytes, password, Pkcs12ImportPolicy::Strict)
        .context("Cannot open PKCS#12 file. Check the file and password")?;
    let mut identities = store.entries().filter_map(|(_, entry)| match entry {
        KeyStoreEntry::PrivateKeyChain(chain) => Some(chain),
        _ => None,
    });
    let identity = identities
        .next()
        .context("No client certificate with a private key found")?;
    ensure!(
        identities.next().is_none(),
        "Choose a file with only one client identity"
    );
    let (leaf, issuers) = identity
        .certs()
        .split_first()
        .context("Missing client certificate")?;
    let intermediates: Vec<_> = issuers
        .iter()
        .filter(|ca| ca.subject() != ca.issuer())
        .collect();
    let chain = std::iter::once(leaf)
        .chain(intermediates.iter().copied())
        .map(|cert| CertificateDer::from(cert.as_der().to_vec()))
        .collect();
    let provider = crate::tls::provider();
    let key = provider
        .key_provider
        .load_private_key(PrivatePkcs8KeyDer::from(identity.key().as_der().to_vec()).into())
        .context("Unsupported client private key")?;

    // The RustCrypto signer doesn't expose its public key. Prove the pair matches
    // instead of relying on the PKCS#12 local key ID alone.
    let (_, cert) = x509_parser::parse_x509_certificate(leaf.as_der())
        .map_err(|_| anyhow::anyhow!("Invalid client certificate"))?;
    let algorithms = provider.signature_verification_algorithms;
    let signer = key
        .choose_scheme(&algorithms.supported_schemes())
        .context("Unsupported signing algorithm")?;
    let message = b"Whyz client certificate key check";
    let signature = signer.sign(message)?;
    let public = cert.public_key();
    ensure!(
        algorithms.mapping.iter().any(|(scheme, verifiers)| {
            *scheme == signer.scheme()
                && verifiers.iter().any(|v| {
                    v.verify_signature(&public.subject_public_key.data, message, &signature)
                        .is_ok()
                })
        }),
        "The private key does not match the client certificate"
    );

    let mut description = format!("{:?}", key.algorithm());
    if let Ok(parsed) = public.parsed()
        && parsed.key_size() > 0
    {
        description.push_str(&format!(" {}-bit", parsed.key_size()));
    }
    Ok((
        host,
        ClientCertificate {
            enabled: true,
            subject: leaf.subject().into(),
            issuer: leaf.issuer().into(),
            intermediate_ca: intermediates
                .iter()
                .map(|ca| ca.subject())
                .collect::<Vec<_>>()
                .join(", "),
            key: description,
            resolver: Arc::new(SingleCertAndKey::from(CertifiedKey::new(chain, key))),
        },
    ))
}
