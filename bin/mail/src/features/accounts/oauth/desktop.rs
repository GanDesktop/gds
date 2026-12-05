//! Desktop registrations are installed with the package or supplied by its distributor.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{env, fs, io::ErrorKind, path::Path};
use uuid::Uuid;

pub(super) fn read<T>(
    variable: &str,
    packaged: &str,
    parse: impl FnOnce(&[u8]) -> Result<T>,
) -> Result<Option<T>> {
    let custom = env::var_os(variable);
    let path = custom
        .as_deref()
        .map(Path::new)
        .unwrap_or(Path::new(packaged));
    match fs::read(path) {
        Ok(bytes) => Ok(Some(parse(&bytes)?)),
        Err(e) if custom.is_none() && e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).context("Could not read the desktop client registration"),
    }
}

pub(crate) fn microsoft_desktop() -> Result<Option<String>> {
    read(
        "GDS_MAIL_MICROSOFT_OAUTH_FILE",
        "/usr/share/gds-mail/microsoft-oauth.json",
        microsoft_id,
    )
}

fn microsoft_id(bytes: &[u8]) -> Result<String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct PublicClient {
        client_id: String,
    }
    let expected = "Expected a Microsoft public desktop registration containing only the application (client) ID";
    let file: PublicClient =
        serde_json::from_slice(bytes).map_err(|_| anyhow::anyhow!(expected))?;
    let id = Uuid::parse_str(&file.client_id).map_err(|_| anyhow::anyhow!(expected))?;
    ensure!(
        !id.is_nil() && id.to_string().eq_ignore_ascii_case(&file.client_id),
        expected
    );
    Ok(id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microsoft_only_accepts_a_public_application_uuid() {
        let id = Uuid::new_v4().to_string();
        let registration =
            |value: serde_json::Value| microsoft_id(&serde_json::to_vec(&value).unwrap());
        assert_eq!(
            registration(serde_json::json!({"client_id":id.to_uppercase()})).unwrap(),
            id
        );
        for bad in [
            serde_json::json!({"client_id":id,"client_secret":"secret-marker"}),
            serde_json::json!({"tenant":id}),
            serde_json::json!({"client_id":"secret-marker"}),
            serde_json::json!({"client_id":Uuid::nil().to_string()}),
        ] {
            assert!(
                !registration(bad)
                    .unwrap_err()
                    .to_string()
                    .contains("secret-marker")
            );
        }
    }
}
