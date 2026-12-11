# Rich message rendering comparison

[receipt.eml](receipt.eml) is a synthetic, local multipart/alternative message. Its HTML alternative is a multipart/related body with a 24 × 24 PNG. The receipt includes merged table cells, three right-aligned amounts, a 480 CSS px breakpoint, styled text, a quoted indented code block, and an external image with alternative text. The external image addresses a loopback test listener.

The suite also opens the bundled [field newsletter](../presentation/newsletter.eml) and [code review](../assets/review.eml) unchanged. The newsletter covers a gradient, responsive counters and three CSS bar lengths. The code review covers UTF-8 prose, SQL indentation and nested replies.

## Reference measurements

The following observations were made with fresh Linux profiles in Mozilla Thunderbird 154.0, GNOME Evolution 3.60.2 and KDE KMail 26.04.3. Thunderbird and Evolution were offline. KMail used HTML mode with external references blocked. Each client opened the original MIME file. Widths refer to the message document's own `innerWidth`. For Thunderbird's 360 px measurement the three host width properties of its message pane were set to 360 CSS px. The other clients were resized at window level.

| Receipt viewport | Thunderbird | Evolution | KMail |
| --- | --- | --- | --- |
| 360 CSS px | 343.6 px table, 26 px heading, orange wide bar | 337 px table, 20 px heading, purple narrow bar | 320 px table, 20 px heading, purple narrow bar |
| 720 CSS px | 620 px table, 26 px heading, orange wide bar | 620 px table, 26 px heading, orange wide bar | 620 px table, 26 px heading, orange wide bar |

All three preserved the header spanning two columns, the workshop cell spanning two rows, right-aligned amounts, the code line break and four-space indentation, and the CID image. The remote banner stayed unloaded. Thunderbird removed the authored media rule from the displayed receipt stylesheet. Evolution and KMail applied it.

| Other observations | Thunderbird | Evolution | KMail |
| --- | --- | --- | --- |
| Newsletter hero left padding, 360 / 720 px | 44 / 44 px | 20 / 44 px | 20 / 44 px |
| Newsletter counter font, 360 / 720 px | 36 / 36 px | 30 / 36 px | 30 / 36 px |
| Additional indent of the inner code-review reply | 40 px | 9 px | 14 px |

The three clients showed the newsletter gradient, both counters and the three station bars. They retained five SQL lines, the Chinese string literal, indentation and nested replies in the code review. To compare the current GDS reader, open the same EML directly in its reading pane. Record GDS results with the client revision, viewport width, scale and font set. [GDS window checks](../../../docs/apps/mail/reader-verification.md)

## Inspect a reference client

Open the receipt in a separate Thunderbird message window with `thunderbird --no-remote --profile <temporary-profile> --offline -file <absolute-path-to-receipt.eml>`. Evolution supports `evolution --offline --view <absolute-path-to-receipt.eml>`. Use an isolated desktop/session and fresh XDG directories. KMail accepts `kmail --view <absolute-path-to-receipt.eml>`. Select HTML mode and leave external references blocked.

[measure.js](measure.js) provides the receipt probe. [measure_samples.js](measure_samples.js) contains the equivalent newsletter and code-review probes. In Thunderbird's Browser Toolbox with chrome context, load the function and evaluate:

```js
const message = Services.wm.getMostRecentWindow("mail:messageWindow")
    .document.getElementById("messageBrowser").contentDocument.getElementById("messagepane");
measureReceipt(message.contentDocument);
```

For the narrow Thunderbird case, set the three host widths on `message` and wait for its content window's `innerWidth` to become 360. In Evolution, start the temporary process with `WEBKIT_INSPECTOR_HTTP_SERVER=127.0.0.1:17965`, select the local “Evolution Mail Display” target, and use `measureReceipt(document.querySelector("iframe").contentDocument)`. For KMail, start with `QTWEBENGINE_REMOTE_DEBUGGING=127.0.0.1:17966`, select the QtWebEngine target containing the receipt, and evaluate `measureReceipt(document)`. Resize to the target message viewport before taking measurements. The reference clients paint the banner’s alternative text from a blocked image element. Substitute `measureNewsletter` or `measureReview` and the corresponding MIME file for the other cases.

These measurements cover three synthetic messages, two message viewport widths and the listed versions. The screenshots include each native client’s own margins, font choices and surrounding controls.
