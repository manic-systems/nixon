use alloc::vec::Vec;
use core::iter::from_fn;

use crate::{
  Diagnostic,
  DiagnosticKind,
  Document,
  InputError,
  SyntaxKind,
  TextSize,
  Token,
  Tokenizer,
  allocator::SlotId,
  tokenize,
  tree::{
    Event,
    EventBuffer,
    build_tree,
  },
  validation::{
    ValidationScratch,
    validate,
  },
};

/// Controls syntax features and validation performed during parsing.
#[derive(Clone, Copy, Debug)]
pub struct ParseOptions<'a> {
  /// Accept the experimental `<|` and `|>` operators.
  pub pipe_operators:       bool,
  /// Controls diagnostics for legacy URI literals.
  pub uri_literals:         UrlLiteralPolicy,
  /// Additional identifiers available in the root static scope.
  pub additional_globals:   &'a [&'a str],
  /// Check identifier resolution against the Nix 2.35 base scope.
  pub validate_identifiers: bool,
}

impl Default for ParseOptions<'_> {
  fn default() -> Self {
    Self {
      pipe_operators:       false,
      uri_literals:         UrlLiteralPolicy::Warn,
      additional_globals:   &[],
      validate_identifiers: true,
    }
  }
}

/// Controls how legacy URI literals are diagnosed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum UrlLiteralPolicy {
  /// Accept URI literals without a diagnostic.
  Allow,
  /// Accept URI literals with a warning.
  #[default]
  Warn,
  /// Reject URI literals.
  Deny,
}

/// Parses one UTF-8 Nix expression.
///
/// # Errors
///
/// Returns [`InputError::TooLarge`] when the source cannot be represented with
/// compact offsets. Syntax errors are retained in the returned document.
pub fn parse(source: &str) -> Result<Document<'_>, InputError> {
  parse_with_options(source, ParseOptions::default())
}

/// Parses the lossless grammar without Nix's parse-time semantic checks.
///
/// Use [`parse`] or [`parse_with_options`] to check duplicate bindings, literal
/// ranges, feature switches, and identifier resolution.
///
/// # Errors
///
/// Returns [`InputError::TooLarge`] when the source cannot be represented with
/// compact offsets. Syntax errors are retained in the returned document.
pub fn parse_syntax(source: &str) -> Result<Document<'_>, InputError> {
  let mut events = EventBuffer::default();
  events.set_retention_limit(0);
  parse_in(source, &mut events, &mut Vec::new())
}

/// Parses one Nix expression with explicit feature and validation settings.
///
/// # Errors
///
/// Returns [`InputError::TooLarge`] when the source cannot be represented with
/// compact offsets. Syntax and validation errors remain in the document.
pub fn parse_with_options<'src>(
  source: &'src str,
  options: ParseOptions<'_>,
) -> Result<Document<'src>, InputError> {
  let mut document = parse_syntax(source)?;
  let diagnostics =
    validate(&document, &options, &mut ValidationScratch::default());
  document.push_diagnostics(diagnostics);
  Ok(document)
}

/// Validates UTF-8 and parses one Nix expression from bytes.
///
/// # Errors
///
/// Returns an error for invalid UTF-8 or sources too large for compact offsets.
pub fn parse_bytes(source: &[u8]) -> Result<Document<'_>, InputError> {
  let source = str::from_utf8(source).map_err(|error| {
    InputError::InvalidUtf8 {
      valid_up_to: error.valid_up_to(),
    }
  })?;
  parse(source)
}

/// Reusable parser scratch storage; returned documents own their allocations.
pub struct ParserWorkspace {
  events:          EventBuffer,
  trivia:          Vec<Token>,
  validation:      ValidationScratch,
  retention_limit: usize,
}

impl ParserWorkspace {
  /// Parses with default language validation.
  ///
  /// # Errors
  ///
  /// Returns an input error when compact offsets or links cannot represent
  /// it.
  pub fn parse<'src>(
    &mut self,
    source: &'src str,
  ) -> Result<Document<'src>, InputError> {
    self.parse_with_options(source, ParseOptions::default())
  }

  /// Parses syntax without language validation.
  ///
  /// # Errors
  ///
  /// Returns an input error when compact offsets or links cannot represent
  /// it.
  pub fn parse_syntax<'src>(
    &mut self,
    source: &'src str,
  ) -> Result<Document<'src>, InputError> {
    let result = parse_in(source, &mut self.events, &mut self.trivia);
    self.events.reset();
    self.trivia.clear();
    self.enforce_retention_limit();
    result
  }

  /// Parses with explicit language validation settings.
  ///
  /// # Errors
  ///
  /// Returns an input error when compact offsets or links cannot represent
  /// it.
  pub fn parse_with_options<'src>(
    &mut self,
    source: &'src str,
    options: ParseOptions<'_>,
  ) -> Result<Document<'src>, InputError> {
    let mut document = self.parse_syntax(source)?;
    let diagnostics = validate(&document, &options, &mut self.validation);
    document.push_diagnostics(diagnostics);
    self.enforce_retention_limit();
    Ok(document)
  }

  /// Returns backing bytes retained for later parses, excluding documents.
  #[must_use]
  pub fn retained_bytes(&self) -> usize {
    self.events.allocated_bytes()
      + self.trivia.capacity() * size_of::<Token>()
      + self.validation.allocated_bytes()
  }

  /// Sets the maximum retained scratch bytes; the default is 64 KiB.
  ///
  /// This bounds idle storage, not peak parsing memory. Zero disables
  /// retention.
  pub fn set_retention_limit(&mut self, bytes: usize) {
    self.retention_limit = bytes;
    self.events.set_retention_limit(bytes);
    self.enforce_retention_limit();
  }

  /// Releases all idle scratch allocations without affecting existing
  /// documents.
  pub fn trim(&mut self) {
    self.events.trim();
    self.trivia = Vec::new();
    self.validation.trim();
  }

  fn enforce_retention_limit(&mut self) {
    if self.retained_bytes() > self.retention_limit {
      self.validation.trim();
    }
    if self.retained_bytes() > self.retention_limit {
      self.events.trim();
    }
    if self.retained_bytes() > self.retention_limit {
      self.trivia = Vec::new();
    }
  }
}

impl Default for ParserWorkspace {
  fn default() -> Self {
    Self {
      events:          EventBuffer::default(),
      trivia:          Vec::new(),
      validation:      ValidationScratch::default(),
      retention_limit: 64 * 1024,
    }
  }
}

fn parse_in<'src>(
  source: &'src str,
  events: &mut EventBuffer,
  trivia: &mut Vec<Token>,
) -> Result<Document<'src>, InputError> {
  if source.len() > TextSize::MAX.as_usize() {
    return Err(InputError::TooLarge);
  }
  Parser::new(source, events, trivia).parse()
}

#[derive(Clone, Copy)]
struct Marker(SlotId);

#[derive(Clone, Copy)]
struct CompletedMarker(SlotId);

struct Parser<'src, 'scratch> {
  source:      &'src str,
  tokenizer:   Tokenizer<'src>,
  current:     Token,
  trivia:      &'scratch mut Vec<Token>,
  events:      &'scratch mut EventBuffer,
  diagnostics: Vec<Diagnostic>,
  depth:       u16,
}

impl<'src, 'scratch> Parser<'src, 'scratch> {
  fn new(
    source: &'src str,
    events: &'scratch mut EventBuffer,
    trivia: &'scratch mut Vec<Token>,
  ) -> Self {
    let mut tokenizer = tokenize(source);
    let current = next_significant(&mut tokenizer, trivia);
    Self {
      source,
      tokenizer,
      current,
      trivia,
      events,
      diagnostics: Vec::new(),
      depth: 0,
    }
  }

  fn parse(mut self) -> Result<Document<'src>, InputError> {
    let root = self.start();
    if self.at(SyntaxKind::Eof) {
      self.error_expected(None);
    } else {
      self.parse_expression();
    }
    while !self.at(SyntaxKind::Eof) {
      self.error_and_bump(DiagnosticKind::TrailingInput);
    }
    self.flush_trivia();
    self.complete(root, SyntaxKind::Root);
    let elements = build_tree(self.events)?;
    Ok(Document::new(self.source, elements, self.diagnostics))
  }

  fn parse_expression(&mut self) -> CompletedMarker {
    if !self.enter_nesting() {
      return self.nesting_error();
    }
    let expression = self.parse_function();
    self.depth -= 1;
    expression
  }

  fn parse_function(&mut self) -> CompletedMarker {
    if self.at(SyntaxKind::Identifier) && self.nth_kind(1) == SyntaxKind::Colon
    {
      let marker = self.start();
      self.bump();
      self.bump();
      self.parse_expression();
      return self.complete(marker, SyntaxKind::Lambda);
    }
    if self.at(SyntaxKind::Identifier)
      && self.nth_kind(1) == SyntaxKind::At
      && self.nth_kind(2) == SyntaxKind::LeftBrace
    {
      let marker = self.start();
      self.bump();
      self.bump();
      self.parse_formal_set();
      self.expect(SyntaxKind::Colon);
      self.parse_expression();
      return self.complete(marker, SyntaxKind::Lambda);
    }
    if self.at(SyntaxKind::LeftBrace) && self.looks_like_formal_set() {
      let marker = self.start();
      self.parse_formal_set();
      if self.eat(SyntaxKind::At) {
        self.expect(SyntaxKind::Identifier);
      }
      self.expect(SyntaxKind::Colon);
      self.parse_expression();
      return self.complete(marker, SyntaxKind::Lambda);
    }
    if self.at(SyntaxKind::AssertKeyword) {
      let first = self.start();
      let mut rest = Vec::new();
      loop {
        self.bump();
        self.parse_expression();
        self.expect(SyntaxKind::Semicolon);
        if !self.at(SyntaxKind::AssertKeyword) {
          break;
        }
        rest.push(self.start());
      }
      self.parse_expression();
      for marker in rest.into_iter().rev() {
        self.complete(marker, SyntaxKind::Assert);
      }
      return self.complete(first, SyntaxKind::Assert);
    }
    if self.at(SyntaxKind::WithKeyword) {
      let marker = self.start();
      self.bump();
      self.parse_expression();
      self.expect(SyntaxKind::Semicolon);
      self.parse_expression();
      return self.complete(marker, SyntaxKind::With);
    }
    if self.at(SyntaxKind::LetKeyword)
      && self.nth_kind(1) != SyntaxKind::LeftBrace
    {
      let marker = self.start();
      self.bump();
      self.parse_bindings(SyntaxKind::InKeyword);
      self.expect(SyntaxKind::InKeyword);
      self.parse_expression();
      return self.complete(marker, SyntaxKind::LetIn);
    }
    self.parse_if()
  }

  fn parse_if(&mut self) -> CompletedMarker {
    if self.at(SyntaxKind::IfKeyword) {
      let marker = self.start();
      self.bump();
      self.parse_expression();
      self.expect(SyntaxKind::ThenKeyword);
      self.parse_expression();
      self.expect(SyntaxKind::ElseKeyword);
      self.parse_expression();
      return self.complete(marker, SyntaxKind::IfThenElse);
    }
    self.parse_pipe()
  }

  fn parse_pipe(&mut self) -> CompletedMarker {
    let mut left = self.parse_operator(0);
    if self.at(SyntaxKind::PipeInto) {
      while self.at(SyntaxKind::PipeInto) {
        let marker = self.precede(left);
        self.bump();
        self.parse_operator(0);
        left = self.complete(marker, SyntaxKind::BinaryOperation);
      }
    } else if self.at(SyntaxKind::PipeFrom) {
      left = self.parse_pipe_from(left);
    }
    left
  }

  fn parse_pipe_from(&mut self, left: CompletedMarker) -> CompletedMarker {
    let marker = self.precede(left);
    self.bump();
    let right = self.parse_operator(0);
    if self.at(SyntaxKind::PipeFrom) {
      self.parse_pipe_from(right);
    }
    self.complete(marker, SyntaxKind::BinaryOperation)
  }

  fn parse_operator(&mut self, minimum: u8) -> CompletedMarker {
    if !self.enter_nesting() {
      return self.nesting_error();
    }
    let expression = self.parse_operator_inner(minimum);
    self.depth -= 1;
    expression
  }

  fn parse_operator_inner(&mut self, minimum: u8) -> CompletedMarker {
    let mut left =
      if matches!(self.current.kind(), SyntaxKind::Bang | SyntaxKind::Minus) {
        let marker = self.start();
        let binding = if self.at(SyntaxKind::Bang) { 7 } else { 12 };
        self.bump();
        self.parse_operator(binding);
        self.complete(marker, SyntaxKind::UnaryOperation)
      } else {
        self.parse_application()
      };

    loop {
      if self.at(SyntaxKind::Question) {
        if 11 < minimum {
          break;
        }
        let marker = self.precede(left);
        self.bump();
        self.parse_attribute_path();
        left = self.complete(marker, SyntaxKind::HasAttribute);
        continue;
      }
      let Some((left_binding, right_binding)) =
        infix_binding(self.current.kind())
      else {
        break;
      };
      if left_binding < minimum {
        break;
      }
      let marker = self.precede(left);
      self.bump();
      self.parse_operator(right_binding);
      left = self.complete(marker, SyntaxKind::BinaryOperation);
    }
    left
  }

  fn parse_application(&mut self) -> CompletedMarker {
    let mut left = self.parse_select();
    while starts_primary(self.current.kind()) {
      let marker = self.precede(left);
      self.parse_select();
      left = self.complete(marker, SyntaxKind::Apply);
    }
    left
  }

  fn parse_select(&mut self) -> CompletedMarker {
    if !self.enter_nesting() {
      return self.nesting_error();
    }
    let expression = self.parse_select_inner();
    self.depth -= 1;
    expression
  }

  fn parse_select_inner(&mut self) -> CompletedMarker {
    let mut expression = self.parse_primary();
    if self.eat(SyntaxKind::Dot) {
      let marker = self.precede(expression);
      self.parse_attribute_path();
      if self.eat(SyntaxKind::OrKeyword) {
        self.parse_select();
      }
      expression = self.complete(marker, SyntaxKind::Select);
    } else if self.eat(SyntaxKind::OrKeyword) {
      let marker = self.precede(expression);
      expression = self.complete(marker, SyntaxKind::Apply);
    }
    expression
  }

  fn parse_primary(&mut self) -> CompletedMarker {
    match self.current.kind() {
      SyntaxKind::Identifier
      | SyntaxKind::Integer
      | SyntaxKind::Float
      | SyntaxKind::Path
      | SyntaxKind::SearchPath
      | SyntaxKind::Uri => {
        let marker = self.start();
        self.bump();
        self.complete(marker, SyntaxKind::Literal)
      },
      SyntaxKind::Quote | SyntaxKind::IndentedQuote => self.parse_string(),
      SyntaxKind::PathFragment => self.parse_interpolated_path(),
      SyntaxKind::LeftParen => {
        let marker = self.start();
        self.bump();
        self.parse_expression();
        self.expect(SyntaxKind::RightParen);
        self.complete(marker, SyntaxKind::Parenthesized)
      },
      SyntaxKind::LeftBracket => self.parse_list(),
      SyntaxKind::LeftBrace => self.parse_attribute_set(false, false),
      SyntaxKind::RecKeyword => self.parse_attribute_set(true, false),
      SyntaxKind::LetKeyword => self.parse_attribute_set(false, true),
      SyntaxKind::Eof => {
        let marker = self.start();
        self.error_expected(None);
        self.complete(marker, SyntaxKind::ErrorNode)
      },
      _ => {
        let marker = self.start();
        self.error_and_bump(if self.at(SyntaxKind::Error) {
          DiagnosticKind::InvalidToken
        } else {
          DiagnosticKind::UnexpectedToken
        });
        self.complete(marker, SyntaxKind::ErrorNode)
      },
    }
  }

  fn parse_string(&mut self) -> CompletedMarker {
    let marker = self.start();
    let delimiter = self.current.kind();
    self.bump();
    while !self.at(delimiter) && !self.at(SyntaxKind::Eof) {
      if self.at(SyntaxKind::StringFragment) {
        self.bump();
      } else if self.at(SyntaxKind::InterpolationStart) {
        self.parse_interpolation();
      } else {
        self.error_and_bump(DiagnosticKind::UnexpectedToken);
      }
    }
    self.expect(delimiter);
    self.complete(marker, SyntaxKind::String)
  }

  fn parse_interpolated_path(&mut self) -> CompletedMarker {
    let marker = self.start();
    while matches!(
      self.current.kind(),
      SyntaxKind::PathFragment | SyntaxKind::InterpolationStart
    ) {
      if self.at(SyntaxKind::PathFragment) {
        self.bump();
      } else {
        self.parse_interpolation();
      }
    }
    self.complete(marker, SyntaxKind::PathExpression)
  }

  fn parse_interpolation(&mut self) -> CompletedMarker {
    let marker = self.start();
    self.bump();
    self.parse_expression();
    self.expect(SyntaxKind::RightBrace);
    self.complete(marker, SyntaxKind::Interpolation)
  }

  fn parse_list(&mut self) -> CompletedMarker {
    let marker = self.start();
    self.bump();
    while !self.at(SyntaxKind::RightBracket) && !self.at(SyntaxKind::Eof) {
      let before = self.current.range().start();
      self.parse_select();
      if self.current.range().start() == before {
        self.error_and_bump(DiagnosticKind::UnexpectedToken);
      }
    }
    self.expect(SyntaxKind::RightBracket);
    self.complete(marker, SyntaxKind::List)
  }

  fn parse_attribute_set(
    &mut self,
    recursive: bool,
    legacy_let: bool,
  ) -> CompletedMarker {
    let marker = self.start();
    if recursive || legacy_let {
      self.bump();
    }
    self.expect(SyntaxKind::LeftBrace);
    self.parse_bindings(SyntaxKind::RightBrace);
    self.expect(SyntaxKind::RightBrace);
    self.complete(
      marker,
      if legacy_let {
        SyntaxKind::LegacyLet
      } else {
        SyntaxKind::AttributeSet
      },
    )
  }

  fn parse_bindings(&mut self, end: SyntaxKind) {
    while !self.at(end) && !self.at(SyntaxKind::Eof) {
      let before = self.current.range().start();
      if self.at(SyntaxKind::InheritKeyword) {
        self.parse_inherit();
      } else if starts_attribute(self.current.kind()) {
        let marker = self.start();
        self.parse_attribute_path();
        self.expect(SyntaxKind::Assign);
        self.parse_expression();
        self.expect(SyntaxKind::Semicolon);
        self.complete(marker, SyntaxKind::Binding);
      } else {
        self.error_and_bump(DiagnosticKind::UnexpectedToken);
      }
      if self.current.range().start() == before {
        self.error_and_bump(DiagnosticKind::UnexpectedToken);
      }
    }
  }

  fn parse_inherit(&mut self) -> CompletedMarker {
    let marker = self.start();
    self.bump();
    if self.eat(SyntaxKind::LeftParen) {
      self.parse_expression();
      self.expect(SyntaxKind::RightParen);
    }
    while starts_attribute(self.current.kind()) {
      self.parse_attribute();
    }
    self.expect(SyntaxKind::Semicolon);
    self.complete(marker, SyntaxKind::Inherit)
  }

  fn parse_attribute_path(&mut self) -> CompletedMarker {
    let marker = self.start();
    self.parse_attribute();
    while self.eat(SyntaxKind::Dot) {
      self.parse_attribute();
    }
    self.complete(marker, SyntaxKind::AttributePath)
  }

  fn parse_attribute(&mut self) {
    match self.current.kind() {
      SyntaxKind::Identifier | SyntaxKind::OrKeyword => self.bump(),
      SyntaxKind::Quote => {
        self.parse_string();
      },
      SyntaxKind::IndentedQuote => {
        // Nix's `string_attr` only accepts double-quoted strings.
        // While we must not accept indented strings, we should
        // keep them in the tree for recovery.
        self.error_expected(Some(SyntaxKind::Identifier));
        self.parse_string();
      },
      SyntaxKind::InterpolationStart => {
        self.parse_interpolation();
      },
      _ => self.error_expected(Some(SyntaxKind::Identifier)),
    }
  }

  fn parse_formal_set(&mut self) -> CompletedMarker {
    let marker = self.start();
    self.expect(SyntaxKind::LeftBrace);
    while !self.at(SyntaxKind::RightBrace) && !self.at(SyntaxKind::Eof) {
      if self.eat(SyntaxKind::Ellipsis) {
        self.eat(SyntaxKind::Comma);
        break;
      }
      let formal = self.start();
      self.expect(SyntaxKind::Identifier);
      if self.eat(SyntaxKind::Question) {
        self.parse_expression();
      }
      self.complete(formal, SyntaxKind::Formal);
      if !self.eat(SyntaxKind::Comma) {
        break;
      }
    }
    self.expect(SyntaxKind::RightBrace);
    self.complete(marker, SyntaxKind::FormalSet)
  }

  fn looks_like_formal_set(&self) -> bool {
    let mut lookahead = self.lookahead();
    match (
      lookahead.next().unwrap_or(SyntaxKind::Eof),
      lookahead.next().unwrap_or(SyntaxKind::Eof),
      lookahead.next().unwrap_or(SyntaxKind::Eof),
    ) {
      (SyntaxKind::Identifier, SyntaxKind::Comma | SyntaxKind::Question, _) => {
        true
      },
      (
        SyntaxKind::Identifier | SyntaxKind::Ellipsis,
        SyntaxKind::RightBrace,
        after,
      )
      | (SyntaxKind::RightBrace, after, _) => {
        matches!(after, SyntaxKind::Colon | SyntaxKind::At)
      },
      _ => false,
    }
  }

  fn nth_kind(&self, index: usize) -> SyntaxKind {
    if index == 0 {
      return self.current.kind();
    }
    self.lookahead().nth(index - 1).unwrap_or(SyntaxKind::Eof)
  }

  fn lookahead(&self) -> impl Iterator<Item = SyntaxKind> {
    let mut tokenizer = self.tokenizer.clone();
    from_fn(move || tokenizer.next_compact())
      .filter(|token| !token.kind().is_trivia())
      .map(Token::kind)
  }

  #[inline(never)]
  fn start(&mut self) -> Marker {
    Marker(self.events.push(Event::start()))
  }

  #[inline(never)]
  fn complete(&mut self, marker: Marker, kind: SyntaxKind) -> CompletedMarker {
    self.events.get_mut(marker.0).set_start_kind(kind);
    self.events.push(Event::finish());
    CompletedMarker(marker.0)
  }

  #[inline(never)]
  fn precede(&mut self, completed: CompletedMarker) -> Marker {
    let marker = self.start();
    self
      .events
      .get_mut(completed.0)
      .set_forward_parent(marker.0.offset_from(completed.0));
    marker
  }

  fn at(&self, kind: SyntaxKind) -> bool {
    self.current.kind() == kind
  }

  fn eat(&mut self, kind: SyntaxKind) -> bool {
    if self.at(kind) {
      self.bump();
      true
    } else {
      false
    }
  }

  fn expect(&mut self, kind: SyntaxKind) {
    if !self.eat(kind) {
      self.error_expected(Some(kind));
    }
  }

  fn bump(&mut self) {
    self.flush_trivia();
    if !self.at(SyntaxKind::Eof) {
      self.events.push(Event::token(self.current));
      self.trivia.clear();
      self.current = next_significant(&mut self.tokenizer, self.trivia);
    }
  }

  fn flush_trivia(&mut self) {
    for token in self.trivia.drain(..) {
      self.events.push(Event::token(token));
    }
  }

  fn error_expected(&mut self, expected: Option<SyntaxKind>) {
    let kind = if self.at(SyntaxKind::Eof) {
      DiagnosticKind::UnexpectedEof
    } else {
      DiagnosticKind::UnexpectedToken
    };
    self.diagnostics.push(Diagnostic::syntax(
      kind,
      self.current.range(),
      expected,
      self.current.kind(),
    ));
  }

  fn error_and_bump(&mut self, kind: DiagnosticKind) {
    self.diagnostics.push(Diagnostic::syntax(
      kind,
      self.current.range(),
      None,
      self.current.kind(),
    ));
    self.bump();
  }

  const fn enter_nesting(&mut self) -> bool {
    if self.depth == crate::MAX_NESTING_DEPTH {
      return false;
    }
    self.depth += 1;
    true
  }

  fn nesting_error(&mut self) -> CompletedMarker {
    let marker = self.start();
    self.error_and_bump(DiagnosticKind::NestingLimit);
    self.complete(marker, SyntaxKind::ErrorNode)
  }
}

fn next_significant(
  tokenizer: &mut Tokenizer<'_>,
  trivia: &mut Vec<Token>,
) -> Token {
  loop {
    let token = tokenizer
      .next_compact()
      .unwrap_or(Token::eof(TextSize::new(0)));
    if token.kind().is_trivia() {
      trivia.push(token);
    } else {
      return token;
    }
  }
}

const fn infix_binding(kind: SyntaxKind) -> Option<(u8, u8)> {
  Some(match kind {
    SyntaxKind::Implication => (1, 1),
    SyntaxKind::Or => (2, 3),
    SyntaxKind::And => (3, 4),
    SyntaxKind::Equal | SyntaxKind::NotEqual => (4, 5),
    SyntaxKind::Less
    | SyntaxKind::Greater
    | SyntaxKind::LessEqual
    | SyntaxKind::GreaterEqual => (5, 6),
    SyntaxKind::Update => (6, 6),
    SyntaxKind::Plus | SyntaxKind::Minus => (8, 9),
    SyntaxKind::Star | SyntaxKind::Slash => (9, 10),
    SyntaxKind::Concatenate => (10, 10),
    _ => return None,
  })
}

const fn starts_primary(kind: SyntaxKind) -> bool {
  matches!(
    kind,
    SyntaxKind::Identifier
      | SyntaxKind::Integer
      | SyntaxKind::Float
      | SyntaxKind::Quote
      | SyntaxKind::IndentedQuote
      | SyntaxKind::Path
      | SyntaxKind::PathFragment
      | SyntaxKind::SearchPath
      | SyntaxKind::Uri
      | SyntaxKind::LeftParen
      | SyntaxKind::LeftBracket
      | SyntaxKind::LeftBrace
      | SyntaxKind::RecKeyword
      | SyntaxKind::LetKeyword
  )
}

const fn starts_attribute(kind: SyntaxKind) -> bool {
  matches!(
    kind,
    SyntaxKind::Identifier
      | SyntaxKind::OrKeyword
      | SyntaxKind::Quote
      | SyntaxKind::IndentedQuote
      | SyntaxKind::InterpolationStart
  )
}

#[cfg(test)]
#[expect(clippy::expect_used, reason = "A rejected fixture must fail the test")]
mod tests {
  use alloc::format;

  use super::*;
  use crate::Element;

  fn assert_valid(source: &str) -> Document<'_> {
    let document = parse(source).expect("small UTF-8 fixture");
    assert!(document.is_valid(), "{:#?}", document.diagnostics());
    assert_eq!(document.root().text(), source);
    document
  }

  fn child_node_kinds(document: &Document<'_>) -> Vec<SyntaxKind> {
    document
      .root()
      .children()
      .filter_map(|element| {
        match element {
          Element::Node(node) => Some(node.kind()),
          Element::Token(_) => None,
        }
      })
      .collect()
  }

  #[test]
  fn parses_operator_precedence() {
    let document = assert_valid("1 + 2 * 3 == 7 -> true");
    assert_eq!(child_node_kinds(&document), [SyntaxKind::BinaryOperation]);
  }

  #[test]
  fn parses_functions_and_formals() {
    assert_valid("x: x");
    assert_valid("{ x, y ? 1, ... }@args: x + y");
    assert_valid("args@{ x, y }: x");
  }

  #[test]
  fn parses_bindings_and_inherits() {
    assert_valid(
      "rec { a.b = 1; inherit true; inherit (builtins) head tail; }",
    );
    assert_valid("let x = 1; y = x + 1; in y");
    assert_valid("let { body = 1; }");
  }

  #[test]
  fn parses_strings_paths_lists_and_selection() {
    assert_valid(
      r#"let x = 1; bar = "b"; set = { a.b = 2; }; in [ "a ${x}" ./foo/${bar}/baz set.a.b or null ]"#,
    );
  }

  #[test]
  fn parses_control_flow() {
    assert_valid(
      "with builtins; assert true != null; if true then map toString [ 1 ] \
       else false",
    );
  }

  #[test]
  fn retains_malformed_source() {
    let source = "{ x = [ 1 2; } trailing";
    let document = parse(source).expect("small UTF-8 fixture");
    assert!(!document.is_valid());
    assert_eq!(document.root().text(), source);
    assert_ne!(document.diagnostics(), []);
  }

  #[test]
  fn rejects_indented_string_attribute_names() {
    assert_valid(r#"{ "a" = 1; }"#);
    for source in [
      "{ ''a'' = 1; }",
      "{ a.''b'' = 1; }",
      "{ inherit ''a''; }",
      "{ }.''a''",
      "{ } ? ''a''",
    ] {
      let document = parse(source).expect("small UTF-8 fixture");
      assert_eq!(document.root().text(), source);
      assert!(
        document.diagnostics().iter().any(|diagnostic| {
          diagnostic.kind() == DiagnosticKind::UnexpectedToken
        }),
        "{source}: {:#?}",
        document.diagnostics()
      );
    }
  }

  #[test]
  fn rejects_invalid_utf8() {
    assert!(matches!(
      parse_bytes(&[0xFF]),
      Err(InputError::InvalidUtf8 { valid_up_to: 0 })
    ));
  }

  #[test]
  fn syntax_only_parsing_skips_language_validation() {
    let document =
      parse_syntax("{ x = missing; x = 2; }").expect("small UTF-8 fixture");
    assert!(document.is_valid());
    assert_eq!(document.root().text(), "{ x = missing; x = 2; }");
  }

  #[test]
  fn workspace_documents_survive_reuse_and_trim() {
    let mut workspace = ParserWorkspace::default();
    let source = format!("[{}]", "0 ".repeat(5000));
    let first = workspace.parse(&source).expect("large list fixture");
    assert!(first.is_valid());
    assert_eq!(first.root().text(), source);
    assert!(first.allocated_bytes() >= first.element_count() * 15);
    {
      let other_source = format!("let name = {}; in name", 42);
      let second = workspace.parse(&other_source).expect("independent source");
      assert!(second.is_valid());
      assert_eq!(second.root().text(), other_source);
    }
    assert!(workspace.retained_bytes() > 0);
    assert!(workspace.retained_bytes() <= 64 * 1024);
    workspace.trim();
    assert_eq!(workspace.retained_bytes(), 0);
    assert_eq!(first.root().text(), source);
    for index in 0..first.element_count() {
      let id =
        crate::ElementId::new(u32::try_from(index).expect("fixture index"));
      assert_eq!(first.element(id).expect("live element").id(), id);
    }
    workspace.set_retention_limit(0);
    let malformed = workspace
      .parse("{ broken = ; }")
      .expect("recoverable syntax");
    assert!(!malformed.is_valid());
    assert_eq!(workspace.retained_bytes(), 0);
    let next = workspace.parse("1").expect("source after malformed input");
    assert!(next.is_valid());
    assert_eq!(workspace.retained_bytes(), 0);
  }

  #[test]
  fn lowering_retention_preserves_scratch_that_still_fits() {
    let mut workspace = ParserWorkspace::default();
    let document = workspace
      .parse("let x = 1; in x + 2")
      .expect("small fixture");
    assert!(document.is_valid());
    let event_bytes = workspace.events.allocated_bytes()
      + workspace.trivia.capacity() * size_of::<Token>();
    assert!(event_bytes > 0);
    assert!(workspace.retained_bytes() > event_bytes);
    workspace.set_retention_limit(event_bytes);
    assert_eq!(workspace.retained_bytes(), event_bytes);
    assert!(workspace.events.allocated_bytes() > 0);
    assert_eq!(document.root().text(), "let x = 1; in x + 2");
  }

  #[test]
  fn parses_long_assert_chains_without_cascading_errors() {
    let prefix = "assert true; ".repeat(1_000);
    assert_valid(&format!("{prefix}assert \"test\" == \"test\"; 1"));

    let source = format!("{prefix}assert missingCondition; missingBody");
    let document = parse(&source).expect("small UTF-8 fixture");
    let kinds: Vec<_> = document
      .diagnostics()
      .iter()
      .map(|diagnostic| diagnostic.kind())
      .collect();
    assert_eq!(kinds, [DiagnosticKind::UndefinedVariable; 2]);
  }

  #[test]
  fn bounds_recursive_nesting_without_losing_source() {
    let source = format!("{}1{}", "(".repeat(10_000), ")".repeat(10_000));
    let document = parse(&source).expect("small UTF-8 fixture");
    assert_eq!(document.root().text(), source);
    assert!(
      document
        .diagnostics()
        .iter()
        .any(|diagnostic| diagnostic.kind() == DiagnosticKind::NestingLimit)
    );
  }
}
