# Rich message rendering comparison

[receipt.eml](receipt.eml) is a synthetic, local multipart/alternative message. Its HTML alternative is a multipart/related body with a 24 × 24 PNG. The receipt includes merged table cells, three right-aligned amounts, a 480 CSS px breakpoint, styled text, a quoted indented code block, and an external image with alternative text. The external image addresses a loopback test listener.

The suite also opens the bundled [field newsletter](../presentation/newsletter.eml) and [code review](../assets/review.eml) unchanged. The newsletter covers a gradient, responsive counters and three CSS bar lengths. The code review covers UTF-8 prose, SQL indentation and nested replies.

## Observations

The comparison used the GDS exported offline document in the official Servo 0.8.0 build (`4e136d8ef`), Mozilla Thunderbird 154.0, GNOME Evolution 3.60.2 and KDE KMail 26.04.3. The reference mail clients opened the original MIME file on Linux with fresh profiles and an isolated X display. Thunderbird and Evolution used offline mode. KMail used its HTML reading mode with external references blocked, as indicated by its message banner. Measurements came from the displayed message DOM in each application. All three source messages were measured at 360 and 720 CSS px in each of the four readers, giving 24 message/reader/width combinations. The table below reports the receipt.

| Message viewport | GDS + Servo | Thunderbird | Evolution | KMail |
| --- | --- | --- | --- | --- |
| 360 CSS px | 344 px table, 20 px heading, purple narrow bar | 343.6 px table, 26 px heading, orange wide bar | 337 px table, 20 px heading, purple narrow bar | 320 px table, 20 px heading, purple narrow bar |
| 720 CSS px | 620 px table, 26 px heading, orange wide bar | 620 px table, 26 px heading, orange wide bar | 620 px table, 26 px heading, orange wide bar | 620 px table, 26 px heading, orange wide bar |

All eight receipt renders preserve the two-column header, two-row workshop cell, three amounts in order, right alignment, authored heading color and weight, code line break and four-space indentation, and the decoded CID image. The external banner stays unloaded. Default margins, quote decoration, installed fonts and row heights vary across the readers.

Thunderbird removed the entire authored `@media` block from the displayed message stylesheet. Evolution, KMail and GDS honored it. Thunderbird's separate message window enforces a minimum width, so its narrow measurement fixed only the host `messagepane` browser's width, minimum width and maximum width at 360 CSS px. Evolution and KMail were resized at the window level for both sizes. The recorded viewport in every case is the message document's own `innerWidth`.

### Newsletter and code review

| Observed property | GDS + Servo | Thunderbird | Evolution | KMail |
| --- | --- | --- | --- | --- |
| Newsletter hero left padding at 360 / 720 px | 20 / 44 px | 44 / 44 px | 20 / 44 px | 20 / 44 px |
| Newsletter counter font at 360 / 720 px | 30 / 36 px | 36 / 36 px | 30 / 36 px | 30 / 36 px |
| Additional left indent of the inner reply at both widths | 40 px | 40 px | 9 px | 14 px |

At both widths, all four readers rendered the newsletter hero gradient, kept the counters (38 and 246) side by side, and retained all three station names and counts (112, 81 and 53). The measured lengths of their bars were 100%, 72% and 47% of their individual tracks. All four displayed the text of the final report link. The offline GDS export removes its navigation target. The other three readers retained a navigable anchor.

All four preserved five SQL lines, the Chinese string literal, two leading spaces before `AND archived = 0`, and both levels of the quoted Chinese reply. Each reported the remote signature image unloaded and retained its alternative text. An isolated Evolution profile with CJK fonts installed was used for the Chinese samples.

## Run the GDS comparison

From the repository root, build the example with the development shell. Provide a Servo 0.8.0 executable and Python 3. The Nix package in the example wraps the released browser and its Linux libraries.

```sh
nix build --impure --file examples/mail-reader/servo.nix --out-link target/servo-parity
nix develop --impure --expr 'import ./shell.nix' -c cargo build --locked --example mail-reader --features mail-reader-demo
nix develop --impure --expr 'import ./shell.nix' -c python3 examples/mail-reader/parity/check_servo.py \
    --reader target/debug/examples/mail-reader \
    --servo target/servo-parity/bin/servoshell \
    --output target/mail-reader-parity
```

If the build uses `CARGO_TARGET_DIR`, pass the executable from that directory to `--reader`. The checker exports each real offline document, starts a separate headless Servo process for each sample and size, measures layout with WebDriver, and saves three HTML files, six screenshots, measurements and the tracker request log. The run requires loopback port 18763 for the tracker. A request to the tracker fails the check. Each client window opens a local file and does not require a configured mailbox.

## Inspect a reference client

Open the receipt in a separate Thunderbird message window with `thunderbird --no-remote --profile <temporary-profile> --offline -file <absolute-path-to-receipt.eml>`. Evolution supports `evolution --offline --view <absolute-path-to-receipt.eml>`. Use an isolated desktop/session and fresh XDG directories. KMail accepts `kmail --view <absolute-path-to-receipt.eml>`. Select HTML mode and leave external references blocked.

[measure.js](measure.js) provides the receipt probe. [measure_samples.js](measure_samples.js) contains the equivalent newsletter and code-review probes. These same functions run inside Servo. In Thunderbird's Browser Toolbox with chrome context, load the function and evaluate:

```js
const message = Services.wm.getMostRecentWindow("mail:messageWindow")
    .document.getElementById("messageBrowser").contentDocument.getElementById("messagepane");
measureReceipt(message.contentDocument);
```

For the narrow Thunderbird case, set the three host widths on `message` and wait for its content window's `innerWidth` to become 360. In Evolution, start the temporary process with `WEBKIT_INSPECTOR_HTTP_SERVER=127.0.0.1:17965`, select the local “Evolution Mail Display” target, and use `measureReceipt(document.querySelector("iframe").contentDocument)`. For KMail, start with `QTWEBENGINE_REMOTE_DEBUGGING=127.0.0.1:17966`, select the QtWebEngine target containing the receipt, and evaluate `measureReceipt(document)`. Resize to the target message viewport before taking measurements. The reference clients paint the banner’s alternative text from a blocked image element. The GDS checker requires its placeholder text to have visible layout geometry. Substitute `measureNewsletter` or `measureReview` and the corresponding MIME file for the other cases.

These measurements cover three synthetic messages, two message viewport widths and the listed versions. The screenshots include each native client’s own margins, font choices and surrounding controls.
