//! URI schemes own address and navigation semantics, independently of query backends.

pub(crate) use crate::entities::location::model::address::{TagAddress, TagAddressError};
use crate::entities::location::{AddressError, Location, VolumeIdentity};
use gds::service::remote::Protocol;
use percent_encoding::percent_decode_str;
use std::{cell::OnceCell, ffi::OsString, path::Path};
use url::Url;

/// Navigation chooses a content source; providers implement loading separately.
/// A virtual tag address cannot accidentally enter a filesystem directory read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Browse<'a> {
    Location,
    Tags,
    Remote(&'a gds::service::remote::Address),
    Archive(&'a gds::service::archive::ArchiveAddress),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scheme {
    Location,
    Trash,
    Recent,
    Network,
    Computer,
    Starred,
    Tags,
    File,
    Remote(Protocol),
    Archive,
}

impl Scheme {
    fn from_name(name: &str) -> Option<Self> {
        if name.eq_ignore_ascii_case("location") {
            Some(Self::Location)
        } else if name.eq_ignore_ascii_case("trash") {
            Some(Self::Trash)
        } else if name.eq_ignore_ascii_case("recent") || name.eq_ignore_ascii_case("recentlyused") {
            Some(Self::Recent)
        } else if name.eq_ignore_ascii_case("network") || name.eq_ignore_ascii_case("remote") {
            Some(Self::Network)
        } else if name.eq_ignore_ascii_case("computer") {
            Some(Self::Computer)
        } else if name.eq_ignore_ascii_case("starred") {
            Some(Self::Starred)
        } else if name.eq_ignore_ascii_case("tags") || name.eq_ignore_ascii_case("tag") {
            Some(Self::Tags)
        } else if name.eq_ignore_ascii_case("file") {
            Some(Self::File)
        } else if name.eq_ignore_ascii_case("sftp") {
            Some(Self::Remote(Protocol::Sftp))
        } else if name.eq_ignore_ascii_case("smb") {
            Some(Self::Remote(Protocol::Smb))
        } else if name.eq_ignore_ascii_case("archive") {
            Some(Self::Archive)
        } else {
            None
        }
    }

    fn parse(self, input: &str, rest: &str, parser: &Parser) -> Result<Location, AddressError> {
        match self {
            Self::Location => parse_location(input, rest),
            Self::Trash => parse_root_virtual(input, rest, Location::Trash),
            Self::Recent => parse_root_virtual(input, rest, Location::Recent),
            Self::Network => parse_root_virtual(input, rest, Location::Network),
            Self::Computer => parse_root_virtual(input, rest, Location::Volumes),
            Self::Starred => parse_root_virtual(input, rest, Location::Favorites),
            Self::Tags => parse_tags(input, rest),
            Self::File => parse_file_with_host(
                input,
                parser
                    .hostname
                    .get_or_init(gds::service::desktop::file_uri::local_hostname)
                    .as_deref(),
            ),
            Self::Remote(protocol) => parse_remote(input, protocol),
            Self::Archive => parse_archive(input, rest),
        }
    }
}

pub fn recognizes(input: &str) -> bool {
    input
        .split_once(':')
        .is_some_and(|(name, _)| Scheme::from_name(name).is_some())
}

/// Parse a URI using the closed scheme set for its prefix.
///
/// # Errors
/// Rejects unrecognized schemes and invalid scheme-specific URI syntax.
pub fn parse(input: &str) -> Result<Location, AddressError> {
    Parser::default().parse(input)
}

/// Resolves every file URI in one request against the same machine name.
#[derive(Default)]
pub(crate) struct Parser {
    hostname: OnceCell<Option<String>>,
}

impl Parser {
    pub fn parse(&self, input: &str) -> Result<Location, AddressError> {
        let Some((name, rest)) = input.split_once(':') else {
            return Err(AddressError::Invalid(input.into()));
        };
        let scheme = Scheme::from_name(name).ok_or_else(|| AddressError::Invalid(input.into()))?;
        scheme.parse(input, rest, self)
    }
}

pub fn parent(address: &Location) -> Option<Location> {
    match address {
        Location::Directory(path) => Path::new(path).parent().map(Location::from),
        Location::Tags(tag) => tag.parent().map(Location::Tags),
        Location::Remote(remote) => remote.parent().map(Location::Remote),
        Location::Archive(archive) => archive.parent().map(Location::Archive).or_else(|| {
            archive
                .archive_path()
                .parent()
                .filter(|path| !path.as_os_str().is_empty())
                .map(Location::from)
        }),
        Location::Recent
        | Location::Favorites
        | Location::Network
        | Location::Trash
        | Location::Volumes
        | Location::Volume { .. } => None,
    }
}

pub fn browse(address: &Location) -> Browse<'_> {
    match address {
        Location::Tags(_) => Browse::Tags,
        Location::Remote(remote) => Browse::Remote(remote),
        Location::Archive(archive) => Browse::Archive(archive),
        Location::Directory(_)
        | Location::Recent
        | Location::Favorites
        | Location::Network
        | Location::Trash
        | Location::Volumes
        | Location::Volume { .. } => Browse::Location,
    }
}

fn parse_location(input: &str, rest: &str) -> Result<Location, AddressError> {
    if let Some(location) = Location::from_virtual_uri(input) {
        return Ok(location);
    }
    let url = Url::parse(input)?;
    if url.scheme() == "location" && url.host_str().is_none() && rest.starts_with("/volume/") {
        parse_volume(&url)
    } else {
        Err(AddressError::Invalid(input.to_owned()))
    }
}

fn parse_volume(url: &Url) -> Result<Location, AddressError> {
    let invalid = || AddressError::Invalid(url.to_string());
    if !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid());
    }
    let mut segments = url.path_segments().ok_or_else(invalid)?;
    if segments.next() != Some("volume") {
        return Err(invalid());
    }
    let kind = segments.next().ok_or_else(invalid)?;
    let id = percent_decode_str(segments.next().ok_or_else(invalid)?)
        .decode_utf8()
        .map_err(|_| invalid())?
        .into_owned();
    if id.is_empty() || segments.next().is_some() {
        return Err(invalid());
    }
    let identity = match kind {
        "stable" => VolumeIdentity::Stable(id),
        "attachment" => VolumeIdentity::Attachment(id),
        _ => return Err(invalid()),
    };
    let path = url
        .query()
        .and_then(|query| query.strip_prefix("path="))
        .ok_or_else(invalid)?;
    #[cfg(unix)]
    let relative = {
        use std::os::unix::ffi::OsStringExt;
        OsString::from_vec(percent_decode_str(path).collect())
    };
    #[cfg(not(unix))]
    let relative = OsString::from(
        percent_decode_str(path)
            .decode_utf8()
            .map_err(|_| invalid())?
            .into_owned(),
    );
    if Path::new(&relative).components().any(|component| {
        matches!(
            component,
            std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_)
        )
    }) {
        return Err(invalid());
    }
    Ok(Location::Volume { identity, relative })
}

fn parse_root_virtual(
    input: &str,
    rest: &str,
    location: Location,
) -> Result<Location, AddressError> {
    // Accept both RFC 3986 path-absolute (`scheme:/`) and empty-authority root (`scheme:///`),
    // while rejecting non-empty authorities (`scheme://host`) and subpaths/queries/fragments.
    match rest {
        "/" | "///" => Ok(location),
        _ => Err(AddressError::Invalid(input.into())),
    }
}

fn parse_file_with_host(
    input: &str,
    local_hostname: Option<&str>,
) -> Result<Location, AddressError> {
    gds::service::desktop::file_uri::parse_strict_local_file_url_with_host(input, local_hostname)
        .map(|path| Location::from(&path))
        .ok_or_else(|| AddressError::Invalid(input.to_owned()))
}

fn parse_remote(input: &str, expected: Protocol) -> Result<Location, AddressError> {
    let address = gds::service::remote::Address::parse(input)?;
    if address.protocol() != expected {
        return Err(AddressError::Invalid(input.to_owned()));
    }
    Ok(Location::Remote(address))
}

fn parse_archive(input: &str, rest: &str) -> Result<Location, AddressError> {
    let address = if input.starts_with(gds::service::archive::address::ARCHIVE_URI_SCHEME) {
        gds::service::archive::ArchiveAddress::parse(input)?
    } else {
        let normalized = format!("archive:{rest}");
        gds::service::archive::ArchiveAddress::parse(&normalized)?
    };
    Ok(Location::Archive(address))
}

fn parse_tags(input: &str, raw_path: &str) -> Result<Location, AddressError> {
    // Accept empty-authority `tags:///...` alongside canonical `tags:/...`, while still
    // rejecting non-empty authorities like `tags://host/path`.
    let path = raw_path
        .strip_prefix("//")
        .filter(|rest| rest.starts_with('/'))
        .unwrap_or(raw_path);
    let Some(encoded) = path.strip_prefix('/') else {
        return Err(AddressError::Invalid(input.into()));
    };
    if encoded.starts_with('/') || encoded.contains(['?', '#']) {
        return Err(AddressError::Invalid(input.into()));
    }
    for (index, byte) in encoded.bytes().enumerate() {
        if byte == b'%'
            && !encoded
                .as_bytes()
                .get(index + 1..index + 3)
                .is_some_and(|s| s.iter().all(u8::is_ascii_hexdigit))
        {
            return Err(AddressError::Invalid(input.into()));
        }
    }
    // Decode exactly once; '#' and '?' in names must be percent encoded.
    let decoded = percent_decode_str(encoded)
        .decode_utf8()
        .map_err(|_| AddressError::Invalid(input.into()))?;
    let tag = TagAddress::new(&decoded).map_err(|_| AddressError::Invalid(input.into()))?;
    Ok(Location::Tags(tag))
}

#[cfg(test)]
mod tests;
