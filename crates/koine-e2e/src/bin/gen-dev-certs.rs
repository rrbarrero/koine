//! Writes a private CA and a `localhost` certificate it signed into the
//! directory given as first argument (default `deploy/.dev-certs`), for the
//! development stack. Keeps existing files.

use std::path::PathBuf;

use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = PathBuf::from(
        std::env::args()
            .nth(1)
            .unwrap_or_else(|| "deploy/.dev-certs".into()),
    );
    if dir.join("cert.pem").exists() && dir.join("key.pem").exists() && dir.join("ca.pem").exists()
    {
        println!("{}: certificates already present", dir.display());
        return Ok(());
    }
    std::fs::create_dir_all(&dir)?;
    let ca_key = KeyPair::generate()?;
    let mut ca_params = CertificateParams::new(Vec::<String>::new())?;
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    // Distinct names: with identical subject and issuer, verifiers treat the
    // leaf as self-signed.
    ca_params
        .distinguished_name
        .push(DnType::CommonName, "koine development CA");
    let ca = ca_params.self_signed(&ca_key)?;
    let issuer = Issuer::from_params(&ca_params, &ca_key);
    let key = KeyPair::generate()?;
    let mut leaf = CertificateParams::new(vec!["localhost".to_owned()])?;
    leaf.distinguished_name
        .push(DnType::CommonName, "localhost");
    let cert = leaf.signed_by(&key, &issuer)?;
    std::fs::write(dir.join("ca.pem"), ca.pem())?;
    std::fs::write(dir.join("cert.pem"), cert.pem())?;
    std::fs::write(dir.join("key.pem"), key.serialize_pem())?;
    println!(
        "{}: development CA and localhost certificate written",
        dir.display()
    );
    Ok(())
}
