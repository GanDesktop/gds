//! The distributor supplies one Google Desktop app registration for mail sign-in.
use anyhow::{Result, ensure};
use serde::Deserialize;

const PACKAGED: &str = "/usr/share/gds-mail/google-oauth.json";

pub(crate) fn google_desktop() -> Result<Option<(String, String)>> {
    super::desktop::read("GDS_MAIL_GOOGLE_OAUTH_FILE", PACKAGED, parse)
}

fn parse(bytes: &[u8]) -> Result<(String, String)> {
    #[derive(Deserialize)]
    struct File {
        installed: Desktop,
    }
    #[derive(Deserialize)]
    struct Desktop {
        client_id: String,
        client_secret: String,
    }
    // Report only the expected format. Deserialization errors can quote supplied data.
    let File { installed } = serde_json::from_slice(bytes).map_err(|_| {
        anyhow::anyhow!("Expected a Google Desktop app registration with a client ID and secret")
    })?;
    let Desktop {
        client_id,
        client_secret,
    } = installed;
    ensure!(
        !client_id.trim().is_empty() && !client_secret.trim().is_empty(),
        "Incomplete GDS Mail Google desktop registration"
    );
    Ok((client_id, client_secret))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_the_installed_client_pair() {
        let bytes = br#"{"installed":{"client_id":"app","client_secret":"registration","token_uri":"https://example.invalid"}}"#;
        assert_eq!(parse(bytes).unwrap(), ("app".into(), "registration".into()));
    }

    #[test]
    fn rejects_incomplete_or_web_registrations_without_echoing_input() {
        for bytes in [
            &br#"{"web":{"client_id":"app","client_secret":"private-value"}}"#[..],
            br#"{"installed":{"client_id":"app","client_secret":"  "}}"#,
            br#"{"installed":{"client_id":{"private-value":true},"client_secret":"x"}}"#,
        ] {
            assert!(
                !parse(bytes)
                    .unwrap_err()
                    .to_string()
                    .contains("private-value")
            );
        }
    }
}
