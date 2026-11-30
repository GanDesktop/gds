use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Scheme {
    #[default]
    OpenPgp,
    Smime,
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Protection {
    pub scheme: Scheme,
    pub sign: bool,
    pub encrypt: bool,
}
impl Protection {
    pub fn is_default(&self) -> bool {
        !self.enabled()
    }
    pub fn enabled(self) -> bool {
        self.sign || self.encrypt
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Verdict {
    Encrypted,
    Unsigned,
    Verified,
    Untrusted,
    Unknown,
    Revoked,
    Expired,
    Invalid,
    WrongIdentity,
}
impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Self::Encrypted => "mail-crypto-encrypted",
            Self::Unsigned => "mail-crypto-unsigned",
            Self::Verified => "mail-crypto-verified",
            Self::Untrusted => "mail-crypto-untrusted",
            Self::Unknown => "mail-crypto-unknown",
            Self::Revoked => "mail-crypto-revoked",
            Self::Expired => "mail-crypto-expired",
            Self::Invalid => "mail-crypto-invalid",
            Self::WrongIdentity => "mail-crypto-wrong",
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Inspection {
    pub verdict: Verdict,
    pub signer: Option<String>,
    pub detail: String,
    #[serde(skip_serializing)]
    pub content: Option<Vec<u8>>,
}
pub(crate) fn detect(raw: &[u8]) -> Option<Scheme> {
    use mailparse::MailHeaderMap;
    let (h, _) = mailparse::parse_headers(raw).ok()?;
    let t = mailparse::parse_content_type(&h.get_first_value("Content-Type")?);
    let proto = t
        .params
        .get("protocol")
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match (t.mimetype.as_str(), proto.as_str()) {
        ("multipart/signed", "application/pgp-signature")
        | ("multipart/encrypted", "application/pgp-encrypted") => Some(Scheme::OpenPgp),
        ("application/pkcs7-mime" | "application/x-pkcs7-mime", _)
        | ("multipart/signed", "application/pkcs7-signature" | "application/x-pkcs7-signature") => {
            Some(Scheme::Smime)
        }
        _ => None,
    }
}
