use cssparser::{
    AtRuleParser, CowRcStr, DeclarationParser, Delimiter, ParseError, Parser, ParserInput,
    ParserState, QualifiedRuleParser, RuleBodyItemParser, RuleBodyParser, StyleSheetParser, Token,
};

use super::resources::Images;

type CssResult<'i> = Result<String, ParseError<'i, ()>>;

struct Rules<'a> {
    images: &'a Images,
    depth: usize,
}

pub(super) fn declarations(source: &str, images: &Images) -> String {
    let mut input = ParserInput::new(source);
    Rules { images, depth: 0 }.body(&mut Parser::new(&mut input))
}

pub(super) fn stylesheet(source: &str, images: &Images) -> String {
    let mut input = ParserInput::new(source);
    Rules { images, depth: 0 }.sheet(&mut Parser::new(&mut input))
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
            let mut value = self.tokens(input, 0, false)?;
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
        value.push_str(&self.tokens(input, 0, false)?);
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
                    let url = input.parse_nested_block(|p| {
                        let value = p.expect_string_cloned()?;
                        self.images
                            .inline(&value)
                            .ok_or_else(|| p.new_custom_error(()))
                    })?;
                    text.push_str(&format!("url(\"{url}\")"));
                }
                Token::UnquotedUrl(url) => {
                    let url = self
                        .images
                        .inline(&url)
                        .ok_or_else(|| input.new_custom_error(()))?;
                    text.push_str(&format!("url(\"{url}\")"));
                }
                Token::Function(ref name) => {
                    if !allowed_function(name, selectors) {
                        return Err(input.new_custom_error(()));
                    }
                    text.push_str(raw);
                    text.push_str(
                        &input.parse_nested_block(|p| self.tokens(p, depth + 1, selectors))?,
                    );
                    text.push(')');
                }
                Token::ParenthesisBlock | Token::SquareBracketBlock => {
                    text.push_str(raw);
                    text.push_str(
                        &input.parse_nested_block(|p| self.tokens(p, depth + 1, selectors))?,
                    );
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
        if !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            || matches!(
                name.to_ascii_lowercase().as_str(),
                "-moz-binding" | "behavior" | "src"
            )
        {
            return Err(input.new_custom_error(()));
        }
        let value = if name.eq_ignore_ascii_case("font-family") || name.eq_ignore_ascii_case("font")
        {
            self.font_value(input, name.eq_ignore_ascii_case("font"))?
        } else {
            self.tokens(input, 0, false)?
        };
        Ok(format!("{name}:{value};"))
    }
}

impl<'i> QualifiedRuleParser<'i> for Rules<'_> {
    type Prelude = String;
    type QualifiedRule = String;
    type Error = ();
    fn parse_prelude<'t>(&mut self, input: &mut Parser<'i, 't>) -> CssResult<'i> {
        self.tokens(input, 0, true)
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
        Ok(format!("@{name} {}", self.tokens(input, 0, true)?))
    }
    fn parse_block<'t>(
        &mut self,
        prelude: String,
        _: &ParserState,
        input: &mut Parser<'i, 't>,
    ) -> CssResult<'i> {
        let mut nested = Rules {
            images: self.images,
            depth: self.depth + 1,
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
