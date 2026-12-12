use std::cell::Cell;

use cssparser::{
    AtRuleParser, CowRcStr, DeclarationParser, Delimiter, ParseError, Parser, ParserInput,
    ParserState, QualifiedRuleParser, RuleBodyItemParser, RuleBodyParser, StyleSheetParser, Token,
};

use super::resources::Images;

type CssResult<'i> = Result<String, ParseError<'i, ()>>;

#[derive(Default)]
pub(super) struct ThemeCollector {
    explicit_dark_css: Cell<bool>,
    color_scheme_dark: Cell<bool>,
    has_color_styling: Cell<bool>,
}

impl ThemeCollector {
    pub(super) fn mark_explicit_dark_css(&self) {
        self.explicit_dark_css.set(true);
    }

    pub(super) fn mark_color_scheme_dark(&self) {
        self.color_scheme_dark.set(true);
    }

    pub(super) fn mark_color_styling(&self) {
        self.has_color_styling.set(true);
    }

    pub(super) fn explicit_dark_css(&self) -> bool {
        self.explicit_dark_css.get()
    }

    pub(super) fn color_scheme_dark(&self) -> bool {
        self.color_scheme_dark.get()
    }

    pub(super) fn has_color_styling(&self) -> bool {
        self.has_color_styling.get()
    }
}

struct Rules<'a> {
    images: &'a Images,
    theme: &'a ThemeCollector,
    depth: usize,
    strip_box_size: bool,
}

pub(super) fn declarations(source: &str, images: &Images, theme: &ThemeCollector) -> String {
    let mut input = ParserInput::new(source);
    Rules {
        images,
        theme,
        depth: 0,
        strip_box_size: false,
    }
    .body(&mut Parser::new(&mut input))
}

pub(super) fn alt_declarations(source: &str, images: &Images, theme: &ThemeCollector) -> String {
    let mut input = ParserInput::new(source);
    Rules {
        images,
        theme,
        depth: 0,
        strip_box_size: true,
    }
    .body(&mut Parser::new(&mut input))
}

pub(super) fn stylesheet(source: &str, images: &Images, theme: &ThemeCollector) -> String {
    let mut input = ParserInput::new(source);
    Rules {
        images,
        theme,
        depth: 0,
        strip_box_size: false,
    }
    .sheet(&mut Parser::new(&mut input))
}

/// Detect whether a CSS media query targets `prefers-color-scheme: dark`.
pub(super) fn media_query_targets_dark(query: &str) -> bool {
    let mut input = ParserInput::new(query);
    let mut parser = Parser::new(&mut input);
    tokens_target_dark_scheme(&mut parser, 0)
}

fn tokens_target_dark_scheme(parser: &mut Parser<'_, '_>, depth: usize) -> bool {
    if depth > 16 {
        return false;
    }
    let mut expect_colon = false;
    let mut expect_dark = false;
    while let Ok(token) = parser.next().cloned() {
        match token {
            Token::Ident(ref ident) if ident.eq_ignore_ascii_case("prefers-color-scheme") => {
                expect_colon = true;
                expect_dark = false;
            }
            Token::Colon if expect_colon => {
                expect_colon = false;
                expect_dark = true;
            }
            Token::Ident(ref ident) if expect_dark => {
                if ident.eq_ignore_ascii_case("dark") {
                    return true;
                }
                expect_dark = false;
            }
            Token::ParenthesisBlock => {
                expect_colon = false;
                expect_dark = false;
                if parser
                    .parse_nested_block(|nested| {
                        Ok::<bool, ParseError<'_, ()>>(tokens_target_dark_scheme(nested, depth + 1))
                    })
                    .unwrap_or(false)
                {
                    return true;
                }
            }
            _ => {
                expect_colon = false;
                expect_dark = false;
            }
        }
    }
    false
}

/// Inspect a sanitized CSS `color-scheme` value or `<meta name="color-scheme">` content.
pub(super) fn record_color_scheme_value(value: &str, theme: &ThemeCollector) {
    let base = value.split('!').next().unwrap_or(value);
    let mut saw_dark = false;
    let mut saw_light = false;
    for word in base.split_whitespace() {
        if word.eq_ignore_ascii_case("dark") {
            saw_dark = true;
        } else if word.eq_ignore_ascii_case("light") {
            saw_light = true;
        }
    }
    if saw_dark {
        theme.mark_color_scheme_dark();
    } else if saw_light {
        theme.mark_color_styling();
    }
}

fn value_sets_explicit_color(prop: &str, value: &str) -> bool {
    let clean = value
        .split('!')
        .next()
        .unwrap_or(value)
        .replace("/**/", " ");
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "inherit"
            | "initial"
            | "unset"
            | "revert"
            | "revert-layer"
            | "none"
            | "transparent"
            | "currentcolor"
            | "auto"
            | "0"
            | "0px"
    ) {
        return false;
    }
    match prop {
        "color"
        | "background-color"
        | "border-color"
        | "border-top-color"
        | "border-right-color"
        | "border-bottom-color"
        | "border-left-color"
        | "border-block-color"
        | "border-inline-color"
        | "border-block-start-color"
        | "border-block-end-color"
        | "border-inline-start-color"
        | "border-inline-end-color"
        | "outline-color"
        | "text-decoration-color"
        | "column-rule-color"
        | "accent-color"
        | "caret-color"
        | "fill"
        | "stroke" => true,
        "background" | "background-image" => lower.split_whitespace().any(|tok| {
            !matches!(
                tok,
                "none"
                    | "transparent"
                    | "inherit"
                    | "initial"
                    | "unset"
                    | "revert"
                    | "revert-layer"
            )
        }),
        "box-shadow" | "text-shadow" => true,
        "border"
        | "border-top"
        | "border-right"
        | "border-bottom"
        | "border-left"
        | "border-block"
        | "border-inline"
        | "border-block-start"
        | "border-block-end"
        | "border-inline-start"
        | "border-inline-end"
        | "outline"
        | "column-rule" => lower
            .split_whitespace()
            .any(|tok| !is_border_non_color_token(tok)),
        _ => false,
    }
}

fn is_border_non_color_token(tok: &str) -> bool {
    if matches!(
        tok,
        "none"
            | "hidden"
            | "dotted"
            | "dashed"
            | "solid"
            | "double"
            | "groove"
            | "ridge"
            | "inset"
            | "outset"
            | "thin"
            | "medium"
            | "thick"
            | "transparent"
            | "currentcolor"
            | "inherit"
            | "initial"
            | "unset"
            | "revert"
            | "revert-layer"
    ) {
        return true;
    }
    tok.as_bytes()
        .first()
        .is_some_and(|b| b.is_ascii_digit() || *b == b'.' || *b == b'+' || *b == b'-')
}

impl Rules<'_> {
    fn sheet(&mut self, input: &mut Parser<'_, '_>) -> String {
        StyleSheetParser::new(input, self)
            .filter_map(Result::ok)
            .collect()
    }

    fn body(&mut self, input: &mut Parser<'_, '_>) -> String {
        RuleBodyParser::new(input, self)
            .filter_map(Result::ok)
            .collect()
    }

    // A named-only font stack can resolve to no glyphs on Linux. Keep the
    // sender's preference order and supply a local last resort for that case.
    fn font_value<'i>(&self, input: &mut Parser<'i, '_>, shorthand: bool) -> CssResult<'i> {
        let mut value = input.parse_until_before(Delimiter::Bang, |input| {
            let start = input.state();
            let single = input
                .expect_ident_cloned()
                .ok()
                .filter(|_| input.is_exhausted());
            input.reset(&start);
            let mut ends_in_name = false;
            while let Ok(token) = input.next() {
                ends_in_name = match token {
                    Token::QuotedString(_) => true,
                    Token::Ident(name) => !matches!(
                        name.to_ascii_lowercase().as_str(),
                        "serif"
                            | "sans-serif"
                            | "monospace"
                            | "cursive"
                            | "fantasy"
                            | "system-ui"
                            | "ui-serif"
                            | "ui-sans-serif"
                            | "ui-monospace"
                            | "ui-rounded"
                            | "math"
                            | "emoji"
                            | "fangsong"
                    ),
                    _ => false,
                };
            }
            input.reset(&start);
            let mut value = self.tokens(input, 0, false, false)?;
            let standalone_keyword = single.is_some_and(|word| {
                shorthand
                    || matches!(
                        word.to_ascii_lowercase().as_str(),
                        "initial" | "inherit" | "unset" | "revert" | "revert-layer"
                    )
            });
            if ends_in_name && !standalone_keyword {
                value.push_str(", sans-serif");
            }
            Ok(value)
        })?;
        value.push_str(&self.tokens(input, 0, false, false)?);
        Ok(value)
    }

    // Preserve token boundaries (including comments and escaped identifiers). Only the
    // explicitly listed functions can render; constructs such as image-set which load
    // strings as URLs must never reach the engine. URL tokens get local MIME data only.
    fn tokens<'i>(
        &self,
        input: &mut Parser<'i, '_>,
        depth: usize,
        selectors: bool,
        fallback_none_url: bool,
    ) -> CssResult<'i> {
        if depth > 32 {
            return Err(input.new_custom_error(()));
        }
        let mut text = String::new();
        loop {
            let from = input.position();
            let Ok(token) = input.next_including_whitespace_and_comments().cloned() else {
                break;
            };
            let raw = input.slice_from(from);
            match token {
                Token::Function(ref name) if name.eq_ignore_ascii_case("url") => {
                    let parsed = input.parse_nested_block(|p| {
                        let value = p.expect_string_cloned()?;
                        Ok::<_, ParseError<'i, ()>>(self.images.resolve(&value))
                    })?;
                    match parsed {
                        Some(url) => text.push_str(&format!("url(\"{url}\")")),
                        None if fallback_none_url => text.push_str("none"),
                        None => return Err(input.new_custom_error(())),
                    }
                }
                Token::UnquotedUrl(url) => match self.images.resolve(&url) {
                    Some(url) => text.push_str(&format!("url(\"{url}\")")),
                    None if fallback_none_url => text.push_str("none"),
                    None => return Err(input.new_custom_error(())),
                },
                Token::Function(ref name) => {
                    if !allowed_function(name, selectors) {
                        return Err(input.new_custom_error(()));
                    }
                    if !selectors && name.eq_ignore_ascii_case("light-dark") {
                        self.theme.mark_explicit_dark_css();
                    }
                    text.push_str(raw);
                    text.push_str(&input.parse_nested_block(|p| {
                        self.tokens(p, depth + 1, selectors, fallback_none_url)
                    })?);
                    text.push(')');
                }
                Token::ParenthesisBlock | Token::SquareBracketBlock => {
                    text.push_str(raw);
                    text.push_str(&input.parse_nested_block(|p| {
                        self.tokens(p, depth + 1, selectors, fallback_none_url)
                    })?);
                    text.push(if matches!(token, Token::ParenthesisBlock) {
                        ')'
                    } else {
                        ']'
                    });
                }
                Token::Comment(_) => text.push_str("/**/"),
                Token::AtKeyword(_) | Token::CurlyBracketBlock | Token::Semicolon => {
                    return Err(input.new_custom_error(()));
                }
                t if t.is_parse_error() => return Err(input.new_custom_error(())),
                _ => text.push_str(raw),
            }
        }
        Ok(text)
    }
}

fn allowed_function(name: &str, selectors: bool) -> bool {
    let name = name.to_ascii_lowercase();
    if selectors
        && matches!(
            name.as_str(),
            "not"
                | "is"
                | "where"
                | "has"
                | "lang"
                | "dir"
                | "nth-child"
                | "nth-last-child"
                | "nth-of-type"
                | "nth-last-of-type"
                | "selector"
        )
    {
        return true;
    }
    matches!(
        name.as_str(),
        "var"
            | "env"
            | "calc"
            | "min"
            | "max"
            | "clamp"
            | "rgb"
            | "rgba"
            | "hsl"
            | "hsla"
            | "hwb"
            | "lab"
            | "lch"
            | "oklab"
            | "oklch"
            | "color"
            | "color-mix"
            | "light-dark"
            | "linear-gradient"
            | "radial-gradient"
            | "conic-gradient"
            | "repeating-linear-gradient"
            | "repeating-radial-gradient"
            | "repeating-conic-gradient"
            | "-webkit-linear-gradient"
            | "minmax"
            | "repeat"
            | "fit-content"
            | "translate"
            | "translatex"
            | "translatey"
            | "translate3d"
            | "scale"
            | "scalex"
            | "scaley"
            | "rotate"
            | "rotatex"
            | "rotatey"
            | "skew"
            | "matrix"
            | "matrix3d"
            | "cubic-bezier"
            | "steps"
            | "drop-shadow"
            | "blur"
            | "brightness"
            | "contrast"
            | "grayscale"
            | "hue-rotate"
            | "invert"
            | "opacity"
            | "saturate"
            | "sepia"
            | "circle"
            | "ellipse"
            | "inset"
            | "polygon"
            | "counter"
            | "counters"
    )
}

impl<'i> DeclarationParser<'i> for Rules<'_> {
    type Declaration = String;
    type Error = ();
    fn parse_value<'t>(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i, 't>,
        _: &ParserState,
    ) -> CssResult<'i> {
        // Preserve common CSS properties and custom property values, but never re-emit an
        // escaped name as fresh syntax or accept the historical executable binding hooks.
        let lower = name.to_ascii_lowercase();
        if !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            || matches!(lower.as_str(), "-moz-binding" | "behavior" | "src")
            || (self.strip_box_size
                && matches!(
                    lower.as_str(),
                    "width" | "height" | "min-width" | "min-height"
                ))
        {
            return Err(input.new_custom_error(()));
        }
        let value = if lower == "font-family" || lower == "font" {
            self.font_value(input, lower == "font")?
        } else {
            let allow_none = matches!(lower.as_str(), "background" | "background-image");
            self.tokens(input, 0, false, allow_none)?
        };
        if lower == "color-scheme" {
            record_color_scheme_value(&value, self.theme);
        } else if value_sets_explicit_color(&lower, &value) {
            self.theme.mark_color_styling();
        }
        Ok(format!("{name}:{value};"))
    }
}

impl<'i> QualifiedRuleParser<'i> for Rules<'_> {
    type Prelude = String;
    type QualifiedRule = String;
    type Error = ();
    fn parse_prelude<'t>(&mut self, input: &mut Parser<'i, 't>) -> CssResult<'i> {
        self.tokens(input, 0, true, false)
    }
    fn parse_block<'t>(
        &mut self,
        selector: String,
        _: &ParserState,
        input: &mut Parser<'i, 't>,
    ) -> CssResult<'i> {
        Ok(format!("{selector}{{{}}}", self.body(input)))
    }
}

impl<'i> AtRuleParser<'i> for Rules<'_> {
    type Prelude = String;
    type AtRule = String;
    type Error = ();
    fn parse_prelude<'t>(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i, 't>,
    ) -> CssResult<'i> {
        let name = name.to_ascii_lowercase();
        if self.depth >= 24
            || !matches!(
                name.as_str(),
                "media" | "supports" | "layer" | "container" | "keyframes"
            )
        {
            return Err(input.new_custom_error(()));
        }
        let params = self.tokens(input, 0, true, false)?;
        if name == "media" && media_query_targets_dark(&params) {
            self.theme.mark_explicit_dark_css();
        }
        Ok(format!("@{name} {params}"))
    }
    fn parse_block<'t>(
        &mut self,
        prelude: String,
        _: &ParserState,
        input: &mut Parser<'i, 't>,
    ) -> CssResult<'i> {
        let mut nested = Rules {
            images: self.images,
            theme: self.theme,
            depth: self.depth + 1,
            strip_box_size: self.strip_box_size,
        };
        Ok(format!("{prelude}{{{}}}", nested.sheet(input)))
    }
}

impl RuleBodyItemParser<'_, String, ()> for Rules<'_> {
    fn parse_declarations(&self) -> bool {
        true
    }
    fn parse_qualified(&self) -> bool {
        false
    }
}
