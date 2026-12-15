//! Only local file references and public metadata belong in project storage.
use anyhow::{Context, Result, ensure};
use p12_keystore::{KeyStore, KeyStoreEntry, Pkcs12ImportPolicy};
use rustls::{
    pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName},
    sign::{CertifiedKey, SingleCertAndKey},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use std::{
    collections::BTreeMap,
    fmt,
    io::Read,
    net::IpAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) const PASSWORD_REQUIRED: &str = "Password required";

#[derive(Clone, Serialize, Deserialize)]
pub struct ClientCertificate {
    pub enabled: bool,
    pub subject: String,
    pub issuer: String,
    pub intermediate_ca: String,
    pub key: String,
    pub path: PathBuf,
    protected: bool,
    fingerprint: [u8; 32],
    binding: Option<[u8; 32]>,
    #[serde(skip)]
    pub problem: Option<&'static str>,
    #[serde(skip)]
    pub(crate) resolver: Option<Arc<SingleCertAndKey>>,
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

fn read_file(path: &Path) -> Result<Vec<u8>> {
    const LIMIT: u64 = 16 * 1024 * 1024;
    ensure!(path.metadata()?.is_file(), "Choose a regular PKCS#12 file");
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= LIMIT, "PKCS#12 file exceeds 16 MiB");
    Ok(bytes)
}

// Check the original computer and destination before accessing a project-supplied path.
fn binding(host: &str, path: &Path) -> Option<[u8; 32]> {
    let id = machine_uid::get().ok().filter(|id| !id.is_empty())?;
    Some(
        Sha256::new()
            .chain_update(b"whyz-client-tls\0")
            .chain_update(id)
            .chain_update([0])
            .chain_update(host)
            .chain_update([0])
            .chain_update(path.as_os_str().as_encoded_bytes())
            .finalize()
            .into(),
    )
}

pub fn import(host: &str, path: &Path, password: &str) -> Result<(String, ClientCertificate)> {
    let host = host_key(host.trim());
    ensure!(
        !host.ends_with('.') && ServerName::try_from(host.as_str()).is_ok(),
        "Enter a hostname or IP address without a scheme, port or path"
    );
    let path = std::path::absolute(path)?;
    let bytes = read_file(&path).context("Could not read the PKCS#12 file")?;
    let cert = parse(&host, path, &bytes, password)?;
    Ok((host, cert))
}

fn parse(host: &str, path: PathBuf, bytes: &[u8], password: &str) -> Result<ClientCertificate> {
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
    let certs = identity.certs();
    let der = identity.key().as_der();
    let (leaf, issuers) = certs.split_first().context("Missing client certificate")?;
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
        .load_private_key(PrivatePkcs8KeyDer::from(der.to_vec()).into())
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
    Ok(ClientCertificate {
        enabled: true,
        protected: !password.is_empty(),
        binding: binding(host, &path),
        path,
        fingerprint: Sha256::digest(bytes).into(),
        problem: None,
        subject: leaf.subject().into(),
        issuer: leaf.issuer().into(),
        intermediate_ca: intermediates
            .iter()
            .map(|ca| ca.subject())
            .collect::<Vec<_>>()
            .join(", "),
        key: description,
        resolver: Some(Arc::new(SingleCertAndKey::from(CertifiedKey::new(
            chain, key,
        )))),
    })
}

impl ClientCertificate {
    fn restore(&mut self, host: &str) -> Result<(), &'static str> {
        if self.binding.is_none() || self.binding != binding(host, &self.path) {
            return Err(
                "Certificate file missing on this computer or saved elsewhere. Choose the local file.",
            );
        }
        let bytes = read_file(&self.path).map_err(|_| "Certificate file missing or unreadable")?;
        if self.fingerprint != <[u8; 32]>::from(Sha256::digest(&bytes)) {
            return Err("Certificate file changed. Choose the file again.");
        }
        if self.protected {
            return Err(PASSWORD_REQUIRED);
        }
        let mut loaded = parse(host, self.path.clone(), &bytes, "")
            .map_err(|_| "Cannot load certificate file")?;
        loaded.enabled = self.enabled;
        *self = loaded;
        Ok(())
    }
}

pub(crate) fn load(bytes: &[u8]) -> Result<BTreeMap<String, ClientCertificate>> {
    let mut certs: BTreeMap<String, ClientCertificate> = serde_json::from_slice(bytes)?;
    for (host, cert) in &mut certs {
        if let Err(problem) = cert.restore(host) {
            cert.enabled = false;
            cert.problem = Some(problem);
        }
    }
    Ok(certs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreign_computer_disables_entry_before_reading_the_file() {
        let saved = serde_json::json!({"api.test": {
            "enabled": true, "path": "/foreign/client.p12", "protected": false,
            "subject": "CN=Client", "issuer": "CN=Issuer", "key": "RSA",
            "intermediate_ca": "", "fingerprint": vec![0u8; 32],
            "binding": vec![1u8; 32]
        }});
        let entries = load(&serde_json::to_vec(&saved).unwrap()).unwrap();
        let cert = &entries["api.test"];
        assert!(!cert.enabled);
        assert!(cert.resolver.is_none());
        assert!(cert.problem.unwrap().contains("this computer"));
        assert_eq!(cert.subject, "CN=Client");
    }
}
