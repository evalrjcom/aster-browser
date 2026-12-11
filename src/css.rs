//! CSS syntax and computed values used by the text renderer.
use cssparser::{
    parse_important, AtRuleParser, BasicParseErrorKind, CowRcStr, DeclarationParser, ParseError,
    Parser, ParserInput, ParserState, QualifiedRuleParser, RuleBodyItemParser, RuleBodyParser,
    StyleSheetParser, Token,
};
use scraper::selector::Simple;
use selectors::{
    matching::{
        MatchingContext, MatchingForInvalidation, MatchingMode, NeedsSelectorFlags, QuirksMode,
        SelectorCaches,
    },
    parser::{ParseRelative, SelectorList, SelectorParseErrorKind},
};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Property {
    Color,
    Background,
    FontSize,
    Display,
    Visibility,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Length {
    Pixel(f32),
    Parent(f32),
    Root(f32),
}

impl Length {
    pub fn pixels(self, parent: i32, root: i32) -> i32 {
        let length = match self {
            Self::Pixel(n) => n,
            Self::Parent(n) => parent as f32 * n,
            Self::Root(n) => root as f32 * n,
        };
        (length.round() as i32).clamp(10, 28)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Value {
    Color((u8, u8, u8)),
    Length(Length),
    Visible(bool),
    Inherit,
    Initial,
}

pub struct Declaration {
    property: Property,
    value: Value,
    important: bool,
}

type Rank = (bool, bool, u32, usize);

#[derive(Clone, Default)]
pub struct Cascade {
    values: HashMap<Property, (Rank, Value)>,
}

impl Cascade {
    fn insert(&mut self, property: Property, rank: Rank, value: Value) {
        if self
            .values
            .get(&property)
            .is_none_or(|(old, _)| rank >= *old)
        {
            self.values.insert(property, (rank, value));
        }
    }

    pub fn add(
        &mut self,
        declarations: &[Declaration],
        inline: bool,
        specificity: u32,
        order: usize,
    ) {
        for declaration in declarations {
            // Importance precedes inline priority, selector specificity and source order.
            let rank = (declaration.important, inline, specificity, order);
            self.insert(declaration.property, rank, declaration.value);
        }
    }

    pub fn merge(&mut self, other: &Self) {
        for (&property, &(rank, value)) in &other.values {
            self.insert(property, rank, value);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn get(&self, property: Property) -> Option<Value> {
        self.values.get(&property).map(|&(_, value)| value)
    }
}

fn color(token: Token<'_>) -> Option<Value> {
    let rgb = match token {
        Token::Ident(name) => match name.to_ascii_lowercase().as_str() {
            "black" => (0, 0, 0),
            "white" => (255, 255, 255),
            "blue" => (0, 0, 255),
            "red" => (255, 0, 0),
            "green" => (0, 128, 0),
            "gray" | "grey" => (128, 128, 128),
            _ => return None,
        },
        Token::Hash(value) | Token::IDHash(value) if value.is_ascii() => match value.len() {
            3 => {
                let mut digits = value.chars();
                (
                    (digits.next()?.to_digit(16)? * 17) as u8,
                    (digits.next()?.to_digit(16)? * 17) as u8,
                    (digits.next()?.to_digit(16)? * 17) as u8,
                )
            }
            6 => (
                u8::from_str_radix(&value[0..2], 16).ok()?,
                u8::from_str_radix(&value[2..4], 16).ok()?,
                u8::from_str_radix(&value[4..6], 16).ok()?,
            ),
            _ => return None,
        },
        _ => return None,
    };
    Some(Value::Color(rgb))
}

fn font_size(token: Token<'_>) -> Option<Value> {
    let length = match token {
        Token::Number { value: 0.0, .. } => Length::Pixel(0.0),
        Token::Percentage { unit_value, .. } if unit_value.is_finite() && unit_value >= 0.0 => {
            Length::Parent(unit_value)
        }
        Token::Dimension { value, unit, .. } if value.is_finite() && value >= 0.0 => {
            match unit.to_ascii_lowercase().as_str() {
                "px" => Length::Pixel(value),
                "em" => Length::Parent(value),
                "rem" => Length::Root(value),
                _ => return None,
            }
        }
        _ => return None,
    };
    Some(Value::Length(length))
}

fn property_value(property: Property, token: Token<'_>) -> Option<Value> {
    if let Token::Ident(name) = &token {
        match name.to_ascii_lowercase().as_str() {
            "inherit" => return Some(Value::Inherit),
            "initial" => return Some(Value::Initial),
            "unset" => {
                return Some(match property {
                    Property::Color | Property::Visibility | Property::FontSize => Value::Inherit,
                    Property::Background | Property::Display => Value::Initial,
                })
            }
            _ => {}
        }
    }
    match (property, token) {
        (Property::Color | Property::Background, token) => color(token),
        (Property::FontSize, token) => font_size(token),
        (Property::Display, Token::Ident(value)) => match value.to_ascii_lowercase().as_str() {
            "none" => Some(Value::Visible(false)),
            "block" | "inline" | "inline-block" | "contents" | "flow-root" | "flex"
            | "inline-flex" | "grid" | "inline-grid" | "table" | "inline-table" | "table-row"
            | "table-cell" | "list-item" => Some(Value::Visible(true)),
            _ => None,
        },
        (Property::Visibility, Token::Ident(value)) => match value.to_ascii_lowercase().as_str() {
            "hidden" | "collapse" => Some(Value::Visible(false)),
            "visible" => Some(Value::Visible(true)),
            _ => None,
        },
        _ => None,
    }
}

struct Declarations;
impl<'i> DeclarationParser<'i> for Declarations {
    type Declaration = Declaration;
    type Error = ();

    fn parse_value<'t>(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i, 't>,
    ) -> Result<Declaration, ParseError<'i, Self::Error>> {
        let property = match name.to_ascii_lowercase().as_str() {
            "color" => Property::Color,
            "background-color" => Property::Background,
            "font-size" => Property::FontSize,
            "display" => Property::Display,
            "visibility" => Property::Visibility,
            _ => return Err(input.new_error(BasicParseErrorKind::QualifiedRuleInvalid)),
        };
        let token = input.next()?.clone();
        let value = property_value(property, token.clone())
            .ok_or_else(|| input.new_unexpected_token_error(token))?;
        let important = input.try_parse(parse_important).is_ok();
        input.expect_exhausted()?;
        Ok(Declaration {
            property,
            value,
            important,
        })
    }
}

impl<'i> AtRuleParser<'i> for Declarations {
    type Prelude = ();
    type AtRule = Declaration;
    type Error = ();
}
impl<'i> QualifiedRuleParser<'i> for Declarations {
    type Prelude = ();
    type QualifiedRule = Declaration;
    type Error = ();
}
impl<'i> RuleBodyItemParser<'i, Declaration, ()> for Declarations {
    fn parse_declarations(&self) -> bool {
        true
    }
    fn parse_qualified(&self) -> bool {
        false
    }
}

fn declarations(input: &mut Parser<'_, '_>) -> Vec<Declaration> {
    RuleBodyParser::new(input, &mut Declarations)
        .take(128)
        .filter_map(Result::ok)
        .collect()
}

pub fn inline_declarations(source: &str) -> Vec<Declaration> {
    let mut input = ParserInput::new(source);
    declarations(&mut Parser::new(&mut input))
}

pub struct Rule {
    pub selectors: SelectorList<Simple>,
    pub declarations: Vec<Declaration>,
}

struct SelectorSyntax;
impl<'i> selectors::Parser<'i> for SelectorSyntax {
    type Impl = Simple;
    type Error = SelectorParseErrorKind<'i>;

    fn parse_is_and_where(&self) -> bool {
        true
    }
    // Keep relational :has() disabled until it has its own traversal budget.
}

struct Rules;
impl<'i> QualifiedRuleParser<'i> for Rules {
    type Prelude = SelectorList<Simple>;
    type QualifiedRule = Rule;
    type Error = ();

    fn parse_prelude<'t>(
        &mut self,
        input: &mut Parser<'i, 't>,
    ) -> Result<Self::Prelude, ParseError<'i, Self::Error>> {
        let start = input.position();
        // Check prelude size before invoking the recursive selector parser.
        let state = input.state();
        while input.next().is_ok() {
            if input.slice_from(start).len() > 512 {
                return Err(input.new_error(BasicParseErrorKind::QualifiedRuleInvalid));
            }
        }
        if input.slice_from(start).len() > 512 {
            return Err(input.new_error(BasicParseErrorKind::QualifiedRuleInvalid));
        }
        input.reset(&state);
        SelectorList::parse(&SelectorSyntax, input, ParseRelative::No)
            .map_err(|_| input.new_error(BasicParseErrorKind::QualifiedRuleInvalid))
    }

    fn parse_block<'t>(
        &mut self,
        selectors: Self::Prelude,
        _start: &ParserState,
        input: &mut Parser<'i, 't>,
    ) -> Result<Rule, ParseError<'i, Self::Error>> {
        Ok(Rule {
            selectors,
            declarations: declarations(input),
        })
    }
}
impl<'i> AtRuleParser<'i> for Rules {
    type Prelude = ();
    type AtRule = Rule;
    type Error = ();
}

pub fn rules(source: &str, max_rules: usize) -> Vec<Rule> {
    let mut input = ParserInput::new(source);
    let mut parser = Parser::new(&mut input);
    StyleSheetParser::new(&mut parser, &mut Rules)
        .take(max_rules)
        .filter_map(Result::ok)
        .collect()
}

pub fn matching_context(caches: &mut SelectorCaches) -> MatchingContext<'_, Simple> {
    MatchingContext::new(
        MatchingMode::Normal,
        None,
        caches,
        QuirksMode::NoQuirks,
        NeedsSelectorFlags::No,
        MatchingForInvalidation::No,
    )
}
