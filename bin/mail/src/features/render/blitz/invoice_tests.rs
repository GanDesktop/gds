use crate::features::render::{Update, blitz, presentation::reader_document};
use image::RgbaImage;
use tokio::sync::mpsc;

fn invoice(width: u32) -> RgbaImage {
    // Billing templates float the price inside a padded block in a single table cell.
    // Distinguish ink by color so the assertion is independent of the installed font.
    let mail = b"Content-Type: text/html; charset=utf-8\r\n\r\n\
        <body style='margin:0;background:white'><table width='100%' style='border-collapse:collapse'>\
        <tr><td style='padding:0;color:#c80000;font:16px/25px sans-serif'><div style='width:100%'>\
        <div style='padding:10px;border-bottom:1px solid #aaa'>Previous Balance<span style='float:right;color:#0000c8'>$12.34</span></div>\
        <div style='padding:10px'>Invoice Total<span style='float:right;color:#0000c8'>$56.78</span></div>\
        </div></td></tr></table></body>";
    let prepared = reader_document(mail).unwrap();
    let (events, input) = mpsc::unbounded_channel();
    drop(events);
    let (updates, mut output) = mpsc::channel(1);
    blitz::read(prepared, width, 108, 1., 100, input, updates).unwrap();
    let Some(Update::Frame(frame)) = output.blocking_recv() else {
        panic!("missing invoice frame")
    };
    frame.image
}

#[test]
fn right_floated_invoice_amounts_leave_the_labels_clear() {
    for width in [280, 480] {
        let frame = invoice(width);
        for top in [0, 46] {
            let mut label = Vec::new();
            let mut amount = Vec::new();
            for y in top..top + 45 {
                for x in 0..width {
                    let [r, g, b, a] = frame.get_pixel(x, y).0;
                    if a > 150 && r > 120 && g < 90 && b < 90 {
                        label.push((x, y));
                    } else if a > 150 && b > 120 && g < 90 && r < 90 {
                        amount.push((x, y));
                    }
                }
            }
            assert!(
                label.len() > 25 && amount.len() > 25,
                "missing invoice text"
            );
            let label_end = label.iter().map(|p| p.0).max().unwrap();
            let amount_start = amount.iter().map(|p| p.0).min().unwrap();
            let amount_end = amount.iter().map(|p| p.0).max().unwrap();
            assert!(
                label_end < amount_start && (width - 22..width - 7).contains(&amount_end),
                "at {width}px, label ends at {label_end}, price occupies {amount_start}..={amount_end}"
            );
            let label_top = label.iter().map(|p| p.1).min().unwrap();
            let amount_top = amount.iter().map(|p| p.1).min().unwrap();
            assert!(
                label_top.abs_diff(amount_top) <= 4,
                "price must align with its label"
            );
        }
    }
}

#[test]
fn block_floats_and_unpadded_inline_floats_retain_their_native_positions() {
    use blitz_html::HtmlDocument;

    let mut doc = HtmlDocument::from_html(
        "<body style='margin:0'>
           <div id='padded' style='display:flow-root;width:160px;padding:7px 11px'>
             <div id='block-float' style='float:left;width:20px;height:10px'></div>
             <div style='clear:both;height:1px'></div>
           </div>
           <div id='plain' style='width:160px'>Label<span id='inline-float' style='float:right;width:20px;height:10px'></span></div>",
        Default::default(),
    );
    let mut layout = super::MailLayout::new(&mut doc);
    for frame in [0., 1.] {
        layout.resolve(&mut doc, frame);
        let rect = |selector| {
            let id = doc.query_selector_all(selector).unwrap()[0];
            doc.get_client_bounding_rect(id).unwrap()
        };
        let padded = rect("#padded");
        let block = rect("#block-float");
        assert_eq!((block.x - padded.x, block.y - padded.y), (11., 7.));
        let plain = rect("#plain");
        let inline = rect("#inline-float");
        assert_eq!((inline.x - plain.x, inline.y - plain.y), (140., 0.));
    }
}
