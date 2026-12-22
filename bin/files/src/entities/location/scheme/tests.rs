use super::*;

#[test]
fn schemes_keep_distinct_resource_identity() {
    let tag = TagAddress::new("工作/a #?%\" b").expect("valid tag fixture");
    assert_eq!(
        parse(&tag.uri()).expect("parse encoded tag URI"),
        Location::Tags(tag.clone())
    );
    assert_eq!(
        parse(&tag.display_uri()).expect("parse display tag URI"),
        Location::Tags(tag.clone())
    );
    assert!(tag.display_uri().starts_with("tags:/工作/"));
    assert_display_round_trip("工作/设计");
    assert_display_round_trip("%E5%B7%A5");
    assert_display_round_trip("a#?% b");
    assert_display_round_trip("emoji/🐬");
    assert_eq!(
        parent(&Location::Tags(tag)),
        Some(Location::Tags(
            TagAddress::new("工作").expect("valid parent tag")
        ))
    );
    assert_eq!(
        parse("location:/recent").expect("parse legacy recent URI"),
        Location::Recent
    );
    assert_eq!(
        parse("recent:///").expect("parse standard recent URI"),
        Location::Recent
    );
    assert_eq!(
        parse("recentlyused:/").expect("parse KIO recent alias"),
        Location::Recent
    );
    assert_eq!(
        parse("trash:///").expect("parse standard trash URI"),
        Location::Trash
    );
    assert_eq!(
        parse("trash:/").expect("parse KIO trash URI"),
        Location::Trash
    );
    assert_eq!(
        parse("network:///").expect("parse standard network URI"),
        Location::Network
    );
    assert_eq!(
        parse("remote:/").expect("parse KIO remote alias"),
        Location::Network
    );
    assert_eq!(
        parse("computer:///").expect("parse GVFS computer alias"),
        Location::Volumes
    );
    assert_eq!(
        parse("starred:///").expect("parse GVFS starred alias"),
        Location::Favorites
    );
    assert_eq!(
        parse("LOCATION:/Volumes/").expect("case-insensitive location URI"),
        Location::Volumes
    );
    assert!(recognizes("trash:///"));
    assert!(recognizes("recent:///"));
    assert!(recognizes("network:///"));
    assert!(recognizes("tag:/work"));
    assert_eq!(
        parse("tag:/").expect("singular tag root alias"),
        Location::Tags(TagAddress::new("").expect("root tag"))
    );
    assert_eq!(
        parse("tags:///").expect("empty-authority tags root"),
        Location::Tags(TagAddress::new("").expect("root tag"))
    );
    assert_eq!(
        parse("tags:///工作/设计").expect("empty-authority nested tag"),
        Location::Tags(TagAddress::new("工作/设计").expect("nested tag"))
    );
    assert_eq!(
        parse("tag:/工作/设计").expect("singular tag alias"),
        Location::Tags(TagAddress::new("工作/设计").expect("nested tag"))
    );
    assert!(parse("tag://host/path").is_err());
    assert!(parse("tags://host/path").is_err());
    assert!(parse("tags:////work").is_err());
    assert!(parse("trash://host/item").is_err());
    assert!(parse("tags:/a/../b").is_err());
    assert!(parse("tags:/a?query").is_err());
    assert!(
        Location::Tags(TagAddress::new("").expect("root tag"))
            .local_path()
            .is_none()
    );
}

fn assert_display_round_trip(text: &str) {
    let tag = TagAddress::new(text).expect("valid tag fixture");
    assert_eq!(
        parse(&tag.display_uri()).expect("parse displayed tag URI"),
        parse(&tag.uri()).expect("parse encoded tag URI")
    );
}

#[test]
fn file_scheme_accepts_rfc8089_local_hostname_and_rejects_foreign_hosts() {
    let host = Some("workstation");
    assert_eq!(
        parse_file_with_host("file:///tmp/docs", host).expect("empty host"),
        Location::from("/tmp/docs")
    );
    assert_eq!(
        parse_file_with_host("file://localhost/tmp/docs", host).expect("localhost"),
        Location::from("/tmp/docs")
    );
    assert_eq!(
        parse_file_with_host("file://WORKSTATION/tmp/docs", host).expect("matching local hostname"),
        Location::from("/tmp/docs")
    );
    assert!(parse_file_with_host("file://other-host/tmp/docs", host).is_err());
    assert!(parse_file_with_host("file://workstation/tmp/docs?a=1", host).is_err());
    assert!(parse_file_with_host("file://workstation/tmp/docs#top", host).is_err());
    assert!(parse_file_with_host("file://user@workstation/tmp/docs", host).is_err());
    assert!(parse_file_with_host("file://workstation:8080/tmp/docs", host).is_err());
    assert!(parse_file_with_host("file://workstation/tmp/a%00b", host).is_err());
}

#[test]
fn parent_and_browse_dispatch_exhaustively_across_locations() {
    let dir = Location::from("/tmp/docs");
    assert_eq!(parent(&dir), Some(Location::from("/tmp")));
    assert_eq!(browse(&dir), Browse::Location);

    let tag = Location::Tags(TagAddress::new("work/design").expect("nested tag"));
    assert_eq!(
        parent(&tag),
        Some(Location::Tags(TagAddress::new("work").expect("parent tag")))
    );
    assert_eq!(browse(&tag), Browse::Tags);

    let addr = gds::service::remote::Address::parse("sftp://user@example.com/srv/data")
        .expect("remote sftp address");
    let remote = Location::Remote(addr.clone());
    assert_eq!(browse(&remote), Browse::Remote(&addr));
    assert_eq!(
        parent(&remote),
        Some(parse("sftp://user@example.com/srv").expect("remote parent"))
    );

    assert_eq!(parent(&Location::Trash), None);
    assert_eq!(browse(&Location::Trash), Browse::Location);
    assert_eq!(parent(&Location::Recent), None);
    assert_eq!(browse(&Location::Recent), Browse::Location);
    assert_eq!(parent(&Location::Network), None);
    assert_eq!(browse(&Location::Network), Browse::Location);
    assert_eq!(parent(&Location::Favorites), None);
    assert_eq!(browse(&Location::Favorites), Browse::Location);
    assert_eq!(parent(&Location::Volumes), None);
    assert_eq!(browse(&Location::Volumes), Browse::Location);

    let archive_root = gds::service::archive::ArchiveAddress::root("/tmp/docs/pack #1%.zip");
    let archive_sub = archive_root.child("a b").expect("child dir");
    let archive_leaf = archive_sub.child("文档").expect("nested dir");
    let loc_root = Location::Archive(archive_root.clone());
    let loc_sub = Location::Archive(archive_sub.clone());
    let loc_leaf = Location::Archive(archive_leaf.clone());

    assert_eq!(
        parse(&loc_root.uri().expect("root uri")).expect("parse root"),
        loc_root
    );
    assert_eq!(
        parse(&loc_leaf.uri().expect("leaf uri")).expect("parse leaf"),
        loc_leaf
    );
    assert_eq!(browse(&loc_root), Browse::Archive(&archive_root));
    assert_eq!(browse(&loc_leaf), Browse::Archive(&archive_leaf));
    assert_eq!(parent(&loc_leaf), Some(loc_sub.clone()));
    assert_eq!(parent(&loc_sub), Some(loc_root.clone()));
    assert_eq!(parent(&loc_root), Some(Location::from("/tmp/docs")));
    assert_eq!(
        parse(&format!(
            "ARCHIVE://{}",
            archive_leaf
                .uri()
                .strip_prefix("archive://")
                .expect("archive scheme")
        ))
        .expect("case-insensitive archive scheme"),
        loc_leaf
    );
}
