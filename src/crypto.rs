//! Thin wrapper around `age`. No cryptography is implemented here.
//!
//! Every file is a standard age file locked with the hush key as its
//! passphrase, so `age -d` can also open them. The key is 256 random bits, so
//! the low scrypt work factor costs no security: there is nothing to guess.
use crate::key::HushKey;
use age::secrecy::SecretString;
use anyhow::{anyhow, Context, Result};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::iter;

const WORK_FACTOR: u8 = 10;

fn secret(key: &HushKey) -> SecretString {
    SecretString::from(key.as_str().to_owned())
}

pub fn encrypt_to<W: Write>(key: &HushKey, out: W) -> Result<age::stream::StreamWriter<W>> {
    let mut recipient = age::scrypt::Recipient::new(secret(key));
    recipient.set_work_factor(WORK_FACTOR);
    let enc = age::Encryptor::with_recipients(iter::once(&recipient as &dyn age::Recipient))?;
    enc.wrap_output(out).context("could not start encryption")
}

pub fn decrypt_from<R: Read>(key: &HushKey, input: R) -> Result<age::stream::StreamReader<R>> {
    let mut identity = age::scrypt::Identity::new(secret(key));
    identity.set_max_work_factor(WORK_FACTOR);
    age::Decryptor::new(input)
        .map_err(|e| anyhow!("not a valid encrypted file: {e}"))?
        .decrypt(iter::once(&identity as &dyn age::Identity))
        .map_err(|e| anyhow!("{e}"))
}

pub fn encrypt(key: &HushKey, data: &[u8]) -> Result<Vec<u8>> {
    let mut w = encrypt_to(key, Vec::new())?;
    w.write_all(data)?;
    Ok(w.finish()?)
}

pub fn decrypt(key: &HushKey, data: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    decrypt_from(key, data)?.read_to_end(&mut out)?;
    Ok(out)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex(&Sha256::digest(data))
}

pub fn random_hex(len: usize) -> Result<String> {
    let mut buf = vec![0u8; len];
    getrandom::fill(&mut buf).map_err(|e| anyhow!("no system randomness: {e}"))?;
    Ok(hex(&buf))
}
