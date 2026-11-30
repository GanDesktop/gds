# File Type Detection and Display in GDS Files

Files uses the desktop MIME database for filename and content detection, localized descriptions, and icon hints. The generated GitHub Linguist table supplies additional source-language matches.

## Current behavior

- Files first checks the installed `mime.cache` or the text indexes. Unambiguous filename matches avoid opening the file. With content enrichment enabled, ambiguous or unrecognized entries can use a header probe of up to 8 KiB. [MIME indexes](../../../src/service/desktop/mime.rs) · [Disambiguation](../../../bin/files/src/entities/file/api/directory/content/disambiguation.rs)
- Detailed Type and Properties use the interface language to choose a description. Properties also shows the canonical MIME. Folder refresh reloads the shared dataset and description cache for open windows. [Presentation](../../../bin/files/src/entities/file/ui/presentation.rs) · [MIME catalog](../../../bin/files/src/entities/file/api/directory/content/service.rs)

## Data sources and language coverage

The installed `shared-mime-info` 2.4 package on the development machine contains 908 MIME types with default English descriptions. Of these, 735 (81%) have Simplified Chinese descriptions tagged `zh-Hans-CN`. These counts come from the generated per-type XML files for the package and vary with the installed database version. [Per-type XML format](https://specifications.freedesktop.org/shared-mime-info/latest-single/#id-1.3.6)

| Filename | Canonical MIME | Simplified Chinese description in 2.4 |
| --- | --- | --- |
| `scene.blend` | `application/x-blender` | Blender 场景 |
| `installer.dmg` | `application/x-apple-diskimage` | Apple 磁盘映像 |
| `template.ots` | `application/vnd.oasis.opendocument.spreadsheet-template` | ODS 模板 |

All three MIME types above are absent from the GDS presentation table. The ODS template also has the `x-office-spreadsheet` generic icon hint, which drives a GDS document icon and category. [Upstream MIME definitions](https://cgit.freedesktop.org/xdg/shared-mime-info/tree/data/freedesktop.org.xml.in)

**Source-code coverage.** `shared-mime-info` does not define a dedicated `Code` category: only ~30 scripting/data types carry `text-x-script` (including `application/json`), while common source types such as `text/rust`, `text/x-csrc`, `text/x-go`, and `text/x-python` have no generic icon hint, and modern developer extensions such as `.zig`, `.nix`, `.jsx`, and `Dockerfile` are absent in 2.4. Generating a compact read-only table from [GitHub Linguist `languages.yml`](https://github.com/github-linguist/linguist/blob/main/lib/linguist/languages.yml) (`programming` and code `markup` vs `data`) provides maintainable `Code` classification and zero-I/O fallback for missing developer extensions without hand-maintaining a large local table.

`mime-db` v1.54.0 lists 2,522 MIME types, 1,015 of which have at least one extension. Its published JSON has no localized type descriptions. It can supplement remaining observed filename coverage gaps if needed. The IANA registry is a reference for registered MIME names. [mime-db schema](https://github.com/jshttp/mime-db#data-structure) · [Versioned data](https://github.com/jshttp/mime-db/blob/v1.54.0/db.json) · [IANA Media Types](https://www.iana.org/assignments/media-types/)

## Decision flow

The pipeline separates authoritative filesystem object classification (`lstat`), MIME resolution (keeping the vast majority of files off disk I/O), category/icon derivation, and localized human-readable naming.

### 1. Entry and MIME detection

```mermaid
flowchart TD
    Start["Directory entry (lstat metadata)"] --> Kind{"Entry kind?"}
    Kind -->|"Directory / Other / Unknown"| NonFile["Classify directly from lstat (no content I/O)"]
    Kind -->|"SymbolicLink"| Sym{"Resolved target is regular file?"}
    Sym -->|"No (dir / broken / unreachable)"| SymDone["Keep link classification (no content I/O)"]
    Sym -->|"Yes"| Glob
    Kind -->|"Regular file"| Glob["Zero-I/O filename lookup: mime.cache or globs2 + aliases dedup"]

    Glob --> Cand{"Distinct canonical MIME count?"}
    Cand -->|"1 (unique match)"| Shadow{"Legacy binary or XML MIME shadowed by Linguist text/code?"}
    Shadow -->|"No (normal unique match)"| FastUnique["Adopt MIME (no enrich)"]
    Shadow -->|"Yes (Pattern 2: e.g. .tsx, .mts, .mdx, go.mod)"| EnrichB
    Cand -->|"2+ (multiple matches)"| SubCheck{"One candidate is superclass of all others?"}
    SubCheck -->|"Yes (e.g. .json, .opus, .djvu)"| FastBase["Adopt common base MIME (no enrich)"]
    SubCheck -->|"No (Pattern 1: e.g. .ogg, .ts, .smi, .dot)"| EnrichB{"Content enrichment enabled?"}
    EnrichB -->|"No"| FallbackB["Deterministic candidate convergence (no disk I/O)"]
    EnrichB -->|"Yes"| ProbeB["Bounded 8 KiB header read (disambiguation module)"]
    ProbeB --> MagicB{"Unreadable or empty (0 B)?"}
    MagicB -->|"Yes"| FallbackB
    MagicB -->|"No"| MatchB{"Magic matches candidate/subclass or priority >= 80?"}
    MatchB -->|"Yes"| AdoptMagicB["Adopt matched MIME (downgrade disguised x-desktop)"]
    MatchB -->|"No"| HeurB["Structural filter: text vs binary AND application/xml subclass check"]
    HeurB --> HeurBRes{"Valid system candidates left?"}
    HeurBRes -->|"1"| AdoptHeurB["Adopt remaining MIME"]
    HeurBRes -->|"2+"| FallbackB
    HeurBRes -->|"0 (plain text failed XML/binary checks)"| LingFb{"Linguist text/code fallback?"}
    LingFb -->|"Yes (e.g. .ts -> TypeScript, .tsx -> TSX, go.mod -> Go Module)"| AdoptLingFb["Adopt Linguist language"]
    LingFb -->|"No"| FallbackB

    Cand -->|"0 (no filename match)"| LingC{"Matches Linguist code extension/filename?"}
    LingC -->|"Yes (e.g. .zig, .nix, Dockerfile)"| FastCode["Adopt code language match (no enrich)"]
    LingC -->|"No"| EnrichC{"Content enrichment enabled?"}
    EnrichC -->|"No"| UnknownNone["No MIME: None (no disk I/O)"]
    EnrichC -->|"Yes"| ProbeC["Bounded 8 KiB header read (enrich)"]
    ProbeC --> ReadC{"Read result?"}
    ReadC -->|"Unreadable"| UnknownNone
    ReadC -->|"Empty (0 B)"| EmptyText["text/plain"]
    ReadC -->|"Has bytes"| MagicC{"Magic signature matched?"}
    MagicC -->|"Yes"| AdoptMagicC["Adopt sniffed MIME (downgrade disguised x-desktop)"]
    MagicC -->|"No"| HeurC{"looks_like_text?"}
    HeurC -->|"Yes"| HeurText["text/plain (heuristic fallback)"]
    HeurC -->|"No"| HeurBin["application/octet-stream (heuristic fallback)"]
```

### 2. Category and icon classification

```mermaid
flowchart TD
    In["Detection output"] --> HasType{"Has MIME or Linguist code match?"}
    HasType -->|"None"| CatNone["Category: None (Type: File, Icon: File)"]
    HasType -->|"Linguist code match only"| CatCode0["Category: Code (Icon: FileCode)"]
    HasType -->|"Canonical MIME"| Desk{"application/x-desktop or x-nautilus-link?"}
    Desk -->|"Yes"| CatShort0["Category: Shortcut (Type: Application / Shortcut / Desktop entry; text_previewable)"]
    Desk -->|"No"| GI{"Own explicit generic-icon in shared-mime-info?"}

    GI -->|"x-office-document / spreadsheet / presentation"| CatDoc["Category: Document"]
    GI -->|"package-x-generic"| CatArch["Category: Archive"]
    GI -->|"media-optical / media-floppy"| CatDisk["Category: DiskImage"]
    GI -->|"application-x-executable / bundle"| CatExec["Category: Executable"]
    GI -->|"emblem-symbolic-link"| CatShort1["Category: Shortcut"]
    GI -->|"text-html / text-x-script (non-data)"| CatCode1["Category: Code"]
    GI -->|"text-x-generic / template, or Linguist data (e.g. JSON, XML)"| CatText0["Category: Text"]
    GI -->|"image / audio / video / font-x-generic"| CatMedia0["Matching media or font category"]
    GI -->|"None"| Prefix{"MIME top-level prefix?"}

    Prefix -->|"image / audio / video / font"| CatMedia1["Matching media or font category"]
    Prefix -->|"text/*"| LingRefine{"Linguist programming or code markup?"}
    LingRefine -->|"Yes (e.g. Rust, C, Python, Go)"| CatCode2["Category: Code"]
    LingRefine -->|"No (prose / data)"| CatText1["Category: Text"]
    Prefix -->|"Other (e.g. application/*)"| Sub{"subclasses inheritance?"}

    Sub -->|"Parent has mapped generic-icon"| CatParent["Adopt parent mapped category"]
    Sub -->|"Subclass of text/plain"| CatText2["Category: Text"]
    Sub -->|"None"| Patch{"Minimal last-resort patch rule?"}
    Patch -->|"Yes"| CatPatch["Adopt patched category"]
    Patch -->|"No"| CatBin["Category: Binary"]
```

### 3. Human-readable name resolution

```mermaid
flowchart TD
    NameIn["Detection output + extension + category + GDS UI language"] --> Src{"What was detected?"}
    Src -->|"None (no MIME)"| ExtNone{"Has filename extension?"}
    ExtNone -->|"Yes (e.g. foo.xyz)"| LabelExtFile["Localized extension template (e.g. XYZ 文件 / XYZ file)"]
    ExtNone -->|"No"| LabelDash["Unknown placeholder (—)"]

    Src -->|"Linguist code match only (e.g. .zig)"| LabelCode["Localized source code template (e.g. Zig 源代码 / Zig source code)"]

    Src -->|"Canonical MIME"| HeurExt{"Heuristic text/plain or octet-stream with unknown extension?"}
    HeurExt -->|"Yes (e.g. notes.foo, data.bar)"| LabelHeurExt["Localized extension + category (e.g. FOO 纯文本 / BAR 二进制)"]
    HeurExt -->|"No"| XmlLoc["1. shared-mime-info XML comment for GDS UI language (async + cached)"]

    XmlLoc --> Hit1{"Matched BCP 47 locale (language + script)?"}
    Hit1 -->|"Yes"| Done1["Use localized comment (primary source of truth)"]
    Hit1 -->|"No"| Fluent["2. GDS Fluent missing-translation fallback (e.g. epub, text/plain)"]
    Fluent --> Hit2{"Matched?"}
    Hit2 -->|"Yes"| Done2["Use Fluent fallback"]
    Hit2 -->|"No"| XmlEn["3. shared-mime-info XML default English comment"]
    XmlEn --> Hit3{"Matched?"}
    Hit3 -->|"Yes"| Done3["Use default English comment"]
    Hit3 -->|"No"| CatFb{"4. Has filename extension?"}
    CatFb -->|"Yes"| Done4a["Localized extension + category (e.g. FOO 文档 / FOO document)"]
    CatFb -->|"No"| Done4b["Localized category name (e.g. 文档 / 纯文本 / 二进制)"]
```

## Acceptance checks

- With GDS set to Simplified Chinese, `.blend`, `.dmg`, and `.ots` show their localized descriptions in Detailed Type and Properties even when the system locale is English, and Properties also displays the raw canonical MIME.
- A MIME with no Simplified Chinese comment, such as `application/epub+zip` in the sampled 2.4 package, skips Traditional Chinese (`zh-Hant-TW`) and follows the fallback order. A missing database description or heuristic fallback on an unknown extension (e.g., `notes.foo`, `data.bar`) produces a readable label retaining the extension.
- An `.ots` file uses the document category and icon without triggering plain-text preview. A `.tar.gz` file retains its compound-extension match and uses the archive category and icon. Source files such as `.rs`, `.py`, `.zig`, and `.nix` classify as Code with the code icon, while `.json` stays Text.
- Unique non-shadowed filename matches, genuine XML code formats (`.xhtml`, `.xslt`), and parent+subclass-only globs (such as `.json`, `.opus`) avoid opening files for detection. Audio and video `.ogg` fixtures, TypeScript vs Qt Linguist vs MPEG-2 `.ts` fixtures, and shadowed formats (`.tsx`, `.mts`, `.mdx`, `go.mod`) are distinguished structurally when enrichment is enabled; disabling content enrichment skips header I/O while keeping deterministic, readable labels.
