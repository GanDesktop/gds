# Native mail reader example

Run from the GDS worktree in its development shell.

```sh
nix develop --impure --expr 'import ./shell.nix' -c cargo run --locked --example mail-reader --features mail-reader-demo
```

Append `-- path/to/message.eml` to open your own mail. Multiple paths replace the bundled samples with those messages. This is a local, read-only example.

| Sample | What to try |
| --- | --- |
| Invoice | Switch to the narrow layout. Compare the item amounts and the total with the original plain-text alternative. Activate the contact link to inspect or copy its address. |
| Ticket | Read the PNG ticket code embedded in the related MIME part while offline. The separate remote sponsor banner shows its alternative text. |
| Review | Read the indented query and nested replies. Switch to Text and select a word or range in the read-only editor, or use Copy body in either view. |

The example uses mailparse for MIME decoding, html5ever for HTML tree construction and native zgui views for drawing. It interprets paragraphs, headings, quotes, preformatted text, links and a table grid with row/column spans. Presentation tables act as wrappers. A small style subset handles alignment, bold and hiding via inline declarations and simple class or tag rules. The theme and reading width can be changed independently.

Only raster bytes referenced by CID in the selected related MIME group are handed to the image renderer. External image addresses and author-specified CSS URLs never enter a loader. Opening an allowed link is a separate user action through the desktop opener. Styled text selection across multiple native nodes, faithful HTML/CSS layout and downloading remote images are outside this prototype.

Run the focused tests with `cargo test --locked --example mail-reader --features mail-reader-demo` in the same shell.
