use super::IconName;
use resvg::usvg;

#[test]
fn bundled_icons_are_valid_monochrome_svg_documents() {
    for &icon in IconName::ALL {
        let doc = usvg::roxmltree::Document::parse(icon.svg())
            .unwrap_or_else(|err| panic!("invalid XML in {}: {err}", icon.as_str()));
        usvg::Tree::from_xmltree(&doc, &usvg::Options::default())
            .unwrap_or_else(|err| panic!("unrenderable SVG {}: {err}", icon.as_str()));
        assert!(
            doc.descendants().any(|node| {
                node.attribute("stroke") == Some("currentColor")
                    || node.attribute("fill") == Some("currentColor")
            }),
            "no theme-colored paint in {}",
            icon.as_str()
        );
    }
}
