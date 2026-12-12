use crate::features::render::{Update, blitz, presentation::reader_document};
use tokio::sync::mpsc;

#[test]
fn legacy_table_centering_respects_author_margins() {
    let mail = concat!(
        "Content-Type: text/html; charset=utf-8\r\n\r\n",
        r##"<html><head><style>
          body, td { margin: 0; padding: 0 }
          table { border-collapse: collapse }
          @layer mail { :where(.offset) { margin: 0 0 0 13px } }
        </style></head><body>
        <table width="100%"><tr><td>Invoice
          <table width="80" align="CeNtEr" style="background:#b43355"><tr><td>First</td></tr></table>
          <table width="80" align="center" class="offset" style="background:#189968"><tr><td>Second</td></tr></table>
          <table width="80" align="center" style="background:#5849b2;margin-left:auto;margin-right:0"><tr><td>Third</td></tr></table>
          <table width="80" style="background:#a97c28"><tr><td>Fourth</td></tr></table>
        </td></tr></table></body></html>"##
    )
    .as_bytes();
    for width in [200, 320] {
        let (events, input) = mpsc::unbounded_channel();
        drop(events);
        let (updates, mut output) = mpsc::channel(1);
        blitz::read(
            reader_document(mail).unwrap(),
            width,
            128,
            1.,
            100,
            input,
            updates,
        )
        .unwrap();
        let Some(Update::Frame(frame)) = output.blocking_recv() else {
            panic!("missing table frame")
        };
        for (color, left) in [
            ([0xb4, 0x33, 0x55], (width - 80) / 2),
            ([0x18, 0x99, 0x68], 13),
            ([0x58, 0x49, 0xb2], width - 80),
            ([0xa9, 0x7c, 0x28], 0),
        ] {
            let span = frame
                .image
                .enumerate_pixels()
                .filter(|(_, _, pixel)| pixel.0[..3] == color)
                .fold((width, 0), |(min, max), (x, _, _)| (min.min(x), max.max(x)));
            assert_eq!(
                span,
                (left, left + 79),
                "table {color:?} at viewport width {width}"
            );
        }
    }
}
