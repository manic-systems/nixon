//! Typed views over Nixon's lossless syntax tree.

use std::borrow::Cow;

use crate::{
  Element,
  Node,
  SyntaxKind,
  TextRange,
  TokenNode,
  tree::Children,
};

/// A typed syntax node.
pub trait AstNode<'doc, 'src>: Copy {
  /// Attempts to cast an untyped node.
  fn cast(node: Node<'doc, 'src>) -> Option<Self>;

  /// Returns the underlying syntax node.
  fn syntax(self) -> Node<'doc, 'src>;
}

macro_rules! ast_node {
  ($name:ident, $kind:ident) => {
    #[doc = concat!("A typed view of a `", stringify!($kind), "` node.")]
    #[derive(Clone, Copy, Debug)]
    pub struct $name<'doc, 'src>(Node<'doc, 'src>);

    impl<'doc, 'src> AstNode<'doc, 'src> for $name<'doc, 'src> {
      fn cast(node: Node<'doc, 'src>) -> Option<Self> {
        (node.kind() == SyntaxKind::$kind).then_some(Self(node))
      }

      fn syntax(self) -> Node<'doc, 'src> {
        self.0
      }
    }
  };
}

ast_node!(Root, Root);
ast_node!(Literal, Literal);
ast_node!(StringExpression, String);
ast_node!(Interpolation, Interpolation);
ast_node!(PathExpression, PathExpression);
ast_node!(Parenthesized, Parenthesized);
ast_node!(List, List);
ast_node!(AttributeSet, AttributeSet);
ast_node!(Binding, Binding);
ast_node!(AttributePath, AttributePath);
ast_node!(Inherit, Inherit);
ast_node!(LetIn, LetIn);
ast_node!(LegacyLet, LegacyLet);
ast_node!(IfThenElse, IfThenElse);
ast_node!(Assert, Assert);
ast_node!(With, With);
ast_node!(Lambda, Lambda);
ast_node!(ParameterPattern, ParameterPattern);
ast_node!(Parameter, Parameter);
ast_node!(Apply, Apply);
ast_node!(Select, Select);
ast_node!(HasAttribute, HasAttribute);
ast_node!(UnaryOperation, UnaryOperation);
ast_node!(BinaryOperation, BinaryOperation);
ast_node!(ErrorNode, ErrorNode);

/// Any expression node in a Nixon syntax tree.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum Expression<'doc, 'src> {
  /// An identifier, number, plain path, search path, or URI.
  Literal(Literal<'doc, 'src>),
  /// A quoted or indented string.
  String(StringExpression<'doc, 'src>),
  /// An interpolated path.
  Path(PathExpression<'doc, 'src>),
  /// A parenthesized expression.
  Parenthesized(Parenthesized<'doc, 'src>),
  /// A list.
  List(List<'doc, 'src>),
  /// An attribute set.
  AttributeSet(AttributeSet<'doc, 'src>),
  /// A `let ... in ...` expression.
  LetIn(LetIn<'doc, 'src>),
  /// A legacy `let { ... }` expression.
  LegacyLet(LegacyLet<'doc, 'src>),
  /// A conditional expression.
  IfThenElse(IfThenElse<'doc, 'src>),
  /// An assertion expression.
  Assert(Assert<'doc, 'src>),
  /// A `with` expression.
  With(With<'doc, 'src>),
  /// A function expression.
  Lambda(Lambda<'doc, 'src>),
  /// A function application.
  Apply(Apply<'doc, 'src>),
  /// An attribute selection.
  Select(Select<'doc, 'src>),
  /// An attribute-existence test.
  HasAttribute(HasAttribute<'doc, 'src>),
  /// A unary operation.
  Unary(UnaryOperation<'doc, 'src>),
  /// A binary operation.
  Binary(BinaryOperation<'doc, 'src>),
  /// A recovered malformed expression.
  Error(ErrorNode<'doc, 'src>),
}

impl<'doc, 'src> AstNode<'doc, 'src> for Expression<'doc, 'src> {
  fn cast(node: Node<'doc, 'src>) -> Option<Self> {
    Some(match node.kind() {
      SyntaxKind::Literal => Self::Literal(Literal(node)),
      SyntaxKind::String => Self::String(StringExpression(node)),
      SyntaxKind::PathExpression => Self::Path(PathExpression(node)),
      SyntaxKind::Parenthesized => Self::Parenthesized(Parenthesized(node)),
      SyntaxKind::List => Self::List(List(node)),
      SyntaxKind::AttributeSet => Self::AttributeSet(AttributeSet(node)),
      SyntaxKind::LetIn => Self::LetIn(LetIn(node)),
      SyntaxKind::LegacyLet => Self::LegacyLet(LegacyLet(node)),
      SyntaxKind::IfThenElse => Self::IfThenElse(IfThenElse(node)),
      SyntaxKind::Assert => Self::Assert(Assert(node)),
      SyntaxKind::With => Self::With(With(node)),
      SyntaxKind::Lambda => Self::Lambda(Lambda(node)),
      SyntaxKind::Apply => Self::Apply(Apply(node)),
      SyntaxKind::Select => Self::Select(Select(node)),
      SyntaxKind::HasAttribute => Self::HasAttribute(HasAttribute(node)),
      SyntaxKind::UnaryOperation => Self::Unary(UnaryOperation(node)),
      SyntaxKind::BinaryOperation => Self::Binary(BinaryOperation(node)),
      SyntaxKind::ErrorNode => Self::Error(ErrorNode(node)),
      _ => return None,
    })
  }

  fn syntax(self) -> Node<'doc, 'src> {
    match self {
      Self::Literal(node) => node.syntax(),
      Self::String(node) => node.syntax(),
      Self::Path(node) => node.syntax(),
      Self::Parenthesized(node) => node.syntax(),
      Self::List(node) => node.syntax(),
      Self::AttributeSet(node) => node.syntax(),
      Self::LetIn(node) => node.syntax(),
      Self::LegacyLet(node) => node.syntax(),
      Self::IfThenElse(node) => node.syntax(),
      Self::Assert(node) => node.syntax(),
      Self::With(node) => node.syntax(),
      Self::Lambda(node) => node.syntax(),
      Self::Apply(node) => node.syntax(),
      Self::Select(node) => node.syntax(),
      Self::HasAttribute(node) => node.syntax(),
      Self::Unary(node) => node.syntax(),
      Self::Binary(node) => node.syntax(),
      Self::Error(node) => node.syntax(),
    }
  }
}

impl<'doc, 'src> Expression<'doc, 'src> {
  /// Returns the expression's byte range, including leading trivia.
  #[must_use]
  pub fn range(self) -> TextRange {
    self.syntax().range()
  }

  /// Returns the original text covered by the expression.
  #[must_use]
  pub fn text(self) -> &'src str {
    self.syntax().text()
  }
}

impl<'doc, 'src> Root<'doc, 'src> {
  /// Returns the root expression.
  #[must_use]
  pub fn expression(self) -> Option<Expression<'doc, 'src>> {
    expression_children(self.0).next()
  }
}

impl<'doc, 'src> Literal<'doc, 'src> {
  /// Returns the literal token.
  #[must_use]
  pub fn token(self) -> Option<TokenNode<'doc, 'src>> {
    self.0.children().find_map(|element| {
      match element {
        Element::Token(token) if !token.kind().is_trivia() => Some(token),
        Element::Node(_) | Element::Token(_) => None,
      }
    })
  }

  /// Returns the kind of the literal token.
  #[must_use]
  pub fn kind(self) -> Option<SyntaxKind> {
    self.token().map(TokenNode::kind)
  }

  /// Returns the identifier token if the literal is an identifier.
  #[must_use]
  pub fn identifier(self) -> Option<TokenNode<'doc, 'src>> {
    self
      .token()
      .filter(|token| token.kind() == SyntaxKind::Identifier)
  }
}

/// One part of an interpolated string or path.
#[derive(Clone, Copy, Debug)]
pub enum StringPart<'doc, 'src> {
  /// Source text without an interpolation.
  Fragment(TokenNode<'doc, 'src>),
  /// An embedded expression.
  Interpolation(Interpolation<'doc, 'src>),
}

impl<'doc, 'src> StringExpression<'doc, 'src> {
  /// Iterates over raw fragments and interpolations.
  pub fn parts(self) -> impl Iterator<Item = StringPart<'doc, 'src>> {
    string_parts(self.0.children())
  }
}

impl<'doc, 'src> PathExpression<'doc, 'src> {
  /// Iterates over raw fragments and interpolations.
  pub fn parts(self) -> impl Iterator<Item = StringPart<'doc, 'src>> {
    string_parts(self.0.children())
  }
}

impl<'doc, 'src> Interpolation<'doc, 'src> {
  /// Returns the interpolated expression.
  #[must_use]
  pub fn expression(self) -> Option<Expression<'doc, 'src>> {
    expression_children(self.0).next()
  }
}

impl<'doc, 'src> List<'doc, 'src> {
  /// Iterates over list items.
  pub fn items(self) -> impl Iterator<Item = Expression<'doc, 'src>> {
    expression_children(self.0)
  }
}

impl<'doc, 'src> AttributeSet<'doc, 'src> {
  /// Iterates over bindings and inherit clauses in source order.
  pub fn entries(self) -> impl Iterator<Item = AttributeEntry<'doc, 'src>> {
    self.0.child_nodes().filter_map(AttributeEntry::cast)
  }

  /// Returns whether the set has the `rec` modifier.
  #[must_use]
  pub fn is_recursive(self) -> bool {
    self.0.token(SyntaxKind::RecKeyword).is_some()
  }

  /// Returns the `rec` keyword, if present.
  #[must_use]
  pub fn rec_token(self) -> Option<TokenNode<'doc, 'src>> {
    self.0.token(SyntaxKind::RecKeyword)
  }
}

impl<'doc, 'src> LetIn<'doc, 'src> {
  /// Iterates over local bindings and inherit clauses.
  pub fn entries(self) -> impl Iterator<Item = AttributeEntry<'doc, 'src>> {
    self.0.child_nodes().filter_map(AttributeEntry::cast)
  }

  /// Returns the expression after `in`.
  #[must_use]
  pub fn body(self) -> Option<Expression<'doc, 'src>> {
    expression_children(self.0).last()
  }

  /// Returns the `let` keyword.
  #[must_use]
  pub fn let_token(self) -> Option<TokenNode<'doc, 'src>> {
    self.0.token(SyntaxKind::LetKeyword)
  }

  /// Returns the `in` keyword.
  #[must_use]
  pub fn in_token(self) -> Option<TokenNode<'doc, 'src>> {
    self.0.token(SyntaxKind::InKeyword)
  }
}

impl<'doc, 'src> LegacyLet<'doc, 'src> {
  /// Iterates over bindings and inherit clauses.
  pub fn entries(self) -> impl Iterator<Item = AttributeEntry<'doc, 'src>> {
    self.0.child_nodes().filter_map(AttributeEntry::cast)
  }
}

/// A binding or inherit clause inside an attribute set or `let` expression.
#[derive(Clone, Copy, Debug)]
pub enum AttributeEntry<'doc, 'src> {
  /// An `attribute.path = value;` binding.
  Binding(Binding<'doc, 'src>),
  /// An `inherit` clause.
  Inherit(Inherit<'doc, 'src>),
}

impl<'doc, 'src> AttributeEntry<'doc, 'src> {
  fn cast(node: Node<'doc, 'src>) -> Option<Self> {
    match node.kind() {
      SyntaxKind::Binding => Some(Self::Binding(Binding(node))),
      SyntaxKind::Inherit => Some(Self::Inherit(Inherit(node))),
      _ => None,
    }
  }
}

impl<'doc, 'src> Binding<'doc, 'src> {
  /// Returns the bound attribute path.
  #[must_use]
  pub fn path(self) -> Option<AttributePath<'doc, 'src>> {
    self.0.child(SyntaxKind::AttributePath).map(AttributePath)
  }

  /// Returns the bound expression.
  #[must_use]
  pub fn value(self) -> Option<Expression<'doc, 'src>> {
    expression_children(self.0).next()
  }

  /// Returns the `=` token.
  #[must_use]
  pub fn assign_token(self) -> Option<TokenNode<'doc, 'src>> {
    self.0.token(SyntaxKind::Assign)
  }

  /// Returns the terminating `;` token.
  #[must_use]
  pub fn semicolon_token(self) -> Option<TokenNode<'doc, 'src>> {
    self.0.token(SyntaxKind::Semicolon)
  }
}

impl<'doc, 'src> Inherit<'doc, 'src> {
  /// Returns the optional source expression in `inherit (source)`.
  ///
  /// Quoted names such as `"a"` in `inherit "a" b;` are attributes, not a
  /// source; see [`Self::attributes`].
  #[must_use]
  pub fn source(self) -> Option<Expression<'doc, 'src>> {
    self.0.token(SyntaxKind::LeftParen)?;
    expression_children(self.0).next()
  }

  /// Iterates over directly named inherited identifiers.
  pub fn identifiers(self) -> impl Iterator<Item = TokenNode<'doc, 'src>> {
    self.0.children().filter_map(|element| {
      match element {
        Element::Token(token) if token.kind() == SyntaxKind::Identifier => {
          Some(token)
        },
        Element::Node(_) | Element::Token(_) => None,
      }
    })
  }

  /// Iterates over all inherited names, including quoted and dynamic ones.
  ///
  /// The parenthesized source expression is skipped.
  pub fn attributes(
    self,
  ) -> impl Iterator<Item = AttributeComponent<'doc, 'src>> {
    let mut skip_source = false;
    self.0.children().filter_map(move |element| {
      if element.kind() == SyntaxKind::LeftParen {
        skip_source = true;
        return None;
      }
      if skip_source && element.as_node().is_some() {
        skip_source = false;
        return None;
      }
      AttributeComponent::cast(element)
    })
  }

  /// Returns the terminating `;` token.
  #[must_use]
  pub fn semicolon_token(self) -> Option<TokenNode<'doc, 'src>> {
    self.0.token(SyntaxKind::Semicolon)
  }
}

impl<'doc, 'src> AttributePath<'doc, 'src> {
  /// Iterates over the path's static and dynamic components.
  pub fn components(
    self,
  ) -> impl Iterator<Item = AttributeComponent<'doc, 'src>> {
    self.0.children().filter_map(AttributeComponent::cast)
  }
}

/// One component of an attribute path.
#[derive(Clone, Copy, Debug)]
pub enum AttributeComponent<'doc, 'src> {
  /// An identifier component.
  Identifier(TokenNode<'doc, 'src>),
  /// A quoted string component.
  String(StringExpression<'doc, 'src>),
  /// A dynamic `${...}` component.
  Interpolation(Interpolation<'doc, 'src>),
}

impl<'doc, 'src> AttributeComponent<'doc, 'src> {
  fn cast(element: Element<'doc, 'src>) -> Option<Self> {
    match element {
      Element::Token(token)
        if matches!(
          token.kind(),
          SyntaxKind::Identifier | SyntaxKind::OrKeyword
        ) =>
      {
        Some(Self::Identifier(token))
      },
      Element::Node(node) if node.kind() == SyntaxKind::String => {
        Some(Self::String(StringExpression(node)))
      },
      Element::Node(node) if node.kind() == SyntaxKind::Interpolation => {
        Some(Self::Interpolation(Interpolation(node)))
      },
      Element::Node(_) | Element::Token(_) => None,
    }
  }

  /// Returns the component's byte range.
  ///
  /// Node components include leading trivia.
  #[must_use]
  pub fn range(self) -> TextRange {
    match self {
      Self::Identifier(token) => token.range(),
      Self::String(string) => string.syntax().range(),
      Self::Interpolation(interpolation) => interpolation.syntax().range(),
    }
  }

  /// Returns the attribute name if it is known without evaluation.
  ///
  /// This follows Nix's parser, which treats a name as static exactly when it
  /// is an identifier, a double-quoted string without interpolation, or an
  /// interpolation whose expression is a plain string literal such as
  /// `${"a"}` or `${("a")}`. Static names yield their value with escapes
  /// resolved. Other interpolations, interpolated strings, and indented
  /// strings, which Nix does not accept as attribute names, yield `None`.
  #[must_use]
  pub fn static_name(self) -> Option<Cow<'src, str>> {
    match self {
      Self::Identifier(token) => Some(Cow::Borrowed(token.text())),
      Self::String(string) => static_string_value(string),
      Self::Interpolation(interpolation) => {
        literal_string_value(interpolation.expression()?)
      },
    }
  }
}

/// Returns the value of an expression Nix parses to a plain string node.
///
/// Those are double-quoted strings without interpolation, indented strings
/// that consist of a single literal part, and URI literals, possibly in
/// parentheses. Nix uses this to accept `${"name"}` as a static attribute.
fn literal_string_value<'src>(
  mut expression: Expression<'_, 'src>,
) -> Option<Cow<'src, str>> {
  loop {
    match expression {
      Expression::Parenthesized(parenthesized) => {
        expression = parenthesized.expression()?;
      },
      Expression::String(string) => {
        return static_string_value(string)
          .or_else(|| static_indented_string_value(string));
      },
      Expression::Literal(literal) => {
        return literal
          .token()
          .filter(|token| token.kind() == SyntaxKind::Uri)
          .map(|token| Cow::Borrowed(token.text()));
      },
      _ => return None,
    }
  }
}

/// Returns the value of an indented string Nix parses to a plain string.
///
/// Nix's lexer splits indented-string text at escapes (`''$`, `'''`, `''\`)
/// and at a `$` or `'` that does not pair with the following character, and
/// its parser only produces a plain string when one non-empty part remains.
/// Text that would be split is treated as non-literal here, which can only
/// misjudge parts that become empty after indentation stripping.
fn static_indented_string_value<'src>(
  string: StringExpression<'_, 'src>,
) -> Option<Cow<'src, str>> {
  let mut children = string
    .syntax()
    .children()
    .filter(|element| !element.kind().is_trivia());
  if children.next()?.kind() != SyntaxKind::IndentedQuote {
    return None;
  }
  let text = match children.next()? {
    Element::Token(token) if token.kind() == SyntaxKind::StringFragment => {
      if children.next()?.kind() != SyntaxKind::IndentedQuote {
        return None;
      }
      token.text()
    },
    Element::Token(token) if token.kind() == SyntaxKind::IndentedQuote => "",
    Element::Node(_) | Element::Token(_) => return None,
  };
  // Nix's opening token also takes spaces up to the first newline.
  let content = text
    .trim_start_matches(' ')
    .strip_prefix('\n')
    .unwrap_or(text);
  let bytes = content.as_bytes();
  let splits = bytes
    .windows(2)
    .any(|pair| matches!(pair, [b'\'', b'\'' | b'$'] | [b'$', b'\'']))
    || bytes.last() == Some(&b'$');
  if splits {
    return None;
  }
  Some(strip_indentation(content))
}

/// Strips indentation from a single literal indented-string part like Nix.
fn strip_indentation(text: &str) -> Cow<'_, str> {
  let mut at_line_start = true;
  let mut indent = 0;
  let mut minimum = usize::MAX;
  for byte in text.bytes() {
    if at_line_start {
      match byte {
        b' ' => indent += 1,
        b'\n' => indent = 0,
        _ => {
          at_line_start = false;
          minimum = minimum.min(indent);
        },
      }
    } else if byte == b'\n' {
      at_line_start = true;
      indent = 0;
    }
  }
  let mut result = String::with_capacity(text.len());
  let mut at_line_start = true;
  let mut dropped = 0;
  for character in text.chars() {
    if at_line_start {
      match character {
        ' ' => {
          if dropped >= minimum {
            result.push(' ');
          }
          dropped += 1;
        },
        '\n' => {
          dropped = 0;
          result.push('\n');
        },
        _ => {
          at_line_start = false;
          dropped = 0;
          result.push(character);
        },
      }
    } else {
      result.push(character);
      at_line_start = character == '\n';
    }
  }
  // Nix drops a final line that consists only of spaces.
  if let Some(newline) = result.rfind('\n')
    && result[newline + 1..].bytes().all(|byte| byte == b' ')
  {
    result.truncate(newline + 1);
  }
  if result == text {
    Cow::Borrowed(text)
  } else {
    Cow::Owned(result)
  }
}

fn static_string_value<'src>(
  string: StringExpression<'_, 'src>,
) -> Option<Cow<'src, str>> {
  let mut children = string.syntax().children();
  let delimiter = children
    .by_ref()
    .find(|element| !element.kind().is_trivia())?;
  if delimiter.kind() != SyntaxKind::Quote {
    return None;
  }
  let mut value: Option<Cow<'src, str>> = None;
  for element in children {
    match element.kind() {
      SyntaxKind::StringFragment => {
        let fragment = unescape_string(element.text());
        value = Some(match value {
          None => fragment,
          Some(mut value) => {
            value.to_mut().push_str(&fragment);
            value
          },
        });
      },
      SyntaxKind::Quote => break,
      _ => return None,
    }
  }
  Some(value.unwrap_or(Cow::Borrowed("")))
}

fn unescape_string(text: &str) -> Cow<'_, str> {
  if !text.contains(['\\', '\r']) {
    return Cow::Borrowed(text);
  }
  let mut result = String::with_capacity(text.len());
  let mut chars = text.chars().peekable();
  while let Some(character) = chars.next() {
    if character == '\r' {
      // Nix normalises unescaped CR and CR/LF to LF.
      chars.next_if_eq(&'\n');
      result.push('\n');
      continue;
    }
    if character != '\\' {
      result.push(character);
      continue;
    }
    match chars.next() {
      Some('n') => result.push('\n'),
      Some('r') => result.push('\r'),
      Some('t') => result.push('\t'),
      Some(other) => result.push(other),
      None => result.push('\\'),
    }
  }
  Cow::Owned(result)
}

impl<'doc, 'src> ParameterPattern<'doc, 'src> {
  /// Iterates over named parameters.
  pub fn parameters(self) -> impl Iterator<Item = Parameter<'doc, 'src>> {
    self.0.child_nodes().filter_map(Parameter::cast)
  }

  /// Returns whether the set accepts extra arguments.
  #[must_use]
  pub fn has_ellipsis(self) -> bool {
    self.0.token(SyntaxKind::Ellipsis).is_some()
  }
}

impl<'doc, 'src> Parameter<'doc, 'src> {
  /// Returns the parameter name.
  #[must_use]
  pub fn name(self) -> Option<TokenNode<'doc, 'src>> {
    self.0.token(SyntaxKind::Identifier)
  }

  /// Returns the default expression, if present.
  #[must_use]
  pub fn default(self) -> Option<Expression<'doc, 'src>> {
    expression_children(self.0).next()
  }
}

impl<'doc, 'src> Lambda<'doc, 'src> {
  /// Returns the parameter pattern, if any.
  #[must_use]
  pub fn parameter_pattern(self) -> Option<ParameterPattern<'doc, 'src>> {
    self
      .0
      .child(SyntaxKind::ParameterPattern)
      .map(ParameterPattern)
  }

  /// Returns the function body.
  #[must_use]
  pub fn body(self) -> Option<Expression<'doc, 'src>> {
    expression_children(self.0).last()
  }

  /// Returns the simple parameter or the alias of a pattern.
  #[must_use]
  pub fn parameter(self) -> Option<TokenNode<'doc, 'src>> {
    self.0.token(SyntaxKind::Identifier)
  }

  /// Returns the parameter of a simple `x: body` function.
  #[must_use]
  pub fn simple_parameter(self) -> Option<TokenNode<'doc, 'src>> {
    if self.at_token().is_some() || self.parameter_pattern().is_some() {
      return None;
    }
    self.parameter()
  }

  /// Returns the alias in `x @ { ... }: body` or `{ ... } @ x: body`.
  #[must_use]
  pub fn alias(self) -> Option<TokenNode<'doc, 'src>> {
    self.at_token()?;
    self.parameter()
  }

  /// Returns the `@` token, if present.
  #[must_use]
  pub fn at_token(self) -> Option<TokenNode<'doc, 'src>> {
    self.0.token(SyntaxKind::At)
  }
}

macro_rules! expression_accessors {
  ($type:ident, $first:ident, $second:ident) => {
    impl<'doc, 'src> $type<'doc, 'src> {
      #[doc = concat!("Returns the ", stringify!($first), " expression.")]
      #[must_use]
      pub fn $first(self) -> Option<Expression<'doc, 'src>> {
        expression_children(self.0).next()
      }

      #[doc = concat!("Returns the ", stringify!($second), " expression.")]
      #[must_use]
      pub fn $second(self) -> Option<Expression<'doc, 'src>> {
        expression_children(self.0).nth(1)
      }
    }
  };
}

expression_accessors!(Apply, function, argument);
expression_accessors!(BinaryOperation, left, right);

impl<'doc, 'src> Select<'doc, 'src> {
  /// Returns the selected expression.
  #[must_use]
  pub fn value(self) -> Option<Expression<'doc, 'src>> {
    expression_children(self.0).next()
  }

  /// Returns the selected attribute path.
  #[must_use]
  pub fn path(self) -> Option<AttributePath<'doc, 'src>> {
    self.0.child(SyntaxKind::AttributePath).map(AttributePath)
  }

  /// Returns the expression after `or`, if present.
  #[must_use]
  pub fn default(self) -> Option<Expression<'doc, 'src>> {
    expression_children(self.0).nth(1)
  }

  /// Returns the `or` keyword introducing the default, if present.
  #[must_use]
  pub fn or_token(self) -> Option<TokenNode<'doc, 'src>> {
    self.0.token(SyntaxKind::OrKeyword)
  }
}

impl<'doc, 'src> HasAttribute<'doc, 'src> {
  /// Returns the tested expression.
  #[must_use]
  pub fn value(self) -> Option<Expression<'doc, 'src>> {
    expression_children(self.0).next()
  }

  /// Returns the tested attribute path.
  #[must_use]
  pub fn path(self) -> Option<AttributePath<'doc, 'src>> {
    self.0.child(SyntaxKind::AttributePath).map(AttributePath)
  }
}

impl<'doc, 'src> UnaryOperation<'doc, 'src> {
  /// Returns the operand.
  #[must_use]
  pub fn operand(self) -> Option<Expression<'doc, 'src>> {
    expression_children(self.0).next()
  }

  /// Returns the unary operator.
  #[must_use]
  pub fn operator(self) -> Option<UnaryOperator> {
    if self.0.token(SyntaxKind::Bang).is_some() {
      Some(UnaryOperator::Not)
    } else if self.0.token(SyntaxKind::Minus).is_some() {
      Some(UnaryOperator::Negate)
    } else {
      None
    }
  }
}

/// A unary Nix operator.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnaryOperator {
  /// Boolean negation, `!`.
  Not,
  /// Numeric negation, `-`.
  Negate,
}

impl<'doc, 'src> BinaryOperation<'doc, 'src> {
  /// Returns the binary operator.
  #[must_use]
  pub fn operator(self) -> Option<BinaryOperator> {
    self.0.children().find_map(|element| {
      match element {
        Element::Token(token) => BinaryOperator::from_kind(token.kind()),
        Element::Node(_) => None,
      }
    })
  }
}

/// A binary Nix operator.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BinaryOperator {
  /// Equality, `==`.
  Equal,
  /// Inequality, `!=`.
  NotEqual,
  /// Less than, `<`.
  Less,
  /// Greater than, `>`.
  Greater,
  /// Less than or equal, `<=`.
  LessEqual,
  /// Greater than or equal, `>=`.
  GreaterEqual,
  /// Boolean conjunction, `&&`.
  And,
  /// Boolean disjunction, `||`.
  Or,
  /// Boolean implication, `->`.
  Implication,
  /// Attribute-set update, `//`.
  Update,
  /// Addition, `+`.
  Add,
  /// Subtraction, `-`.
  Subtract,
  /// Multiplication, `*`.
  Multiply,
  /// Division, `/`.
  Divide,
  /// List concatenation, `++`.
  Concatenate,
  /// Right pipe, `|>`.
  PipeInto,
  /// Left pipe, `<|`.
  PipeFrom,
}

impl BinaryOperator {
  fn from_kind(kind: SyntaxKind) -> Option<Self> {
    Some(match kind {
      SyntaxKind::Equal => Self::Equal,
      SyntaxKind::NotEqual => Self::NotEqual,
      SyntaxKind::Less => Self::Less,
      SyntaxKind::Greater => Self::Greater,
      SyntaxKind::LessEqual => Self::LessEqual,
      SyntaxKind::GreaterEqual => Self::GreaterEqual,
      SyntaxKind::And => Self::And,
      SyntaxKind::Or => Self::Or,
      SyntaxKind::Implication => Self::Implication,
      SyntaxKind::Update => Self::Update,
      SyntaxKind::Plus => Self::Add,
      SyntaxKind::Minus => Self::Subtract,
      SyntaxKind::Star => Self::Multiply,
      SyntaxKind::Slash => Self::Divide,
      SyntaxKind::Concatenate => Self::Concatenate,
      SyntaxKind::PipeInto => Self::PipeInto,
      SyntaxKind::PipeFrom => Self::PipeFrom,
      _ => return None,
    })
  }
}

impl<'doc, 'src> IfThenElse<'doc, 'src> {
  /// Returns the condition.
  #[must_use]
  pub fn condition(self) -> Option<Expression<'doc, 'src>> {
    expression_children(self.0).next()
  }

  /// Returns the expression after `then`.
  #[must_use]
  pub fn then_branch(self) -> Option<Expression<'doc, 'src>> {
    expression_children(self.0).nth(1)
  }

  /// Returns the expression after `else`.
  #[must_use]
  pub fn else_branch(self) -> Option<Expression<'doc, 'src>> {
    expression_children(self.0).nth(2)
  }
}

expression_accessors!(Assert, condition, body);
expression_accessors!(With, scope, body);

impl<'doc, 'src> With<'doc, 'src> {
  /// Returns the `with` keyword.
  #[must_use]
  pub fn with_token(self) -> Option<TokenNode<'doc, 'src>> {
    self.0.token(SyntaxKind::WithKeyword)
  }

  /// Returns the `;` token after the scope expression.
  #[must_use]
  pub fn semicolon_token(self) -> Option<TokenNode<'doc, 'src>> {
    self.0.token(SyntaxKind::Semicolon)
  }
}

impl<'doc, 'src> Parenthesized<'doc, 'src> {
  /// Returns the inner expression.
  #[must_use]
  pub fn expression(self) -> Option<Expression<'doc, 'src>> {
    expression_children(self.0).next()
  }
}

fn expression_children<'doc, 'src>(
  node: Node<'doc, 'src>,
) -> impl Iterator<Item = Expression<'doc, 'src>> {
  node.child_nodes().filter_map(Expression::cast)
}

fn string_parts<'doc, 'src>(
  children: Children<'doc, 'src>,
) -> impl Iterator<Item = StringPart<'doc, 'src>> {
  children.filter_map(|element| {
    match element {
      Element::Token(token)
        if matches!(
          token.kind(),
          SyntaxKind::StringFragment | SyntaxKind::PathFragment
        ) =>
      {
        Some(StringPart::Fragment(token))
      },
      Element::Node(node) if node.kind() == SyntaxKind::Interpolation => {
        Some(StringPart::Interpolation(Interpolation(node)))
      },
      Element::Node(_) | Element::Token(_) => None,
    }
  })
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::parse;

  #[test]
  fn traverses_typed_expression() {
    let document = parse("{ x, ... }: [ x 2 ]").expect("small source");
    let root = Root::cast(document.root()).expect("root node");
    let Expression::Lambda(lambda) =
      root.expression().expect("root expression")
    else {
      panic!("expected lambda")
    };
    let pattern = lambda.parameter_pattern().expect("parameter pattern");
    assert!(pattern.has_ellipsis());
    assert_eq!(
      pattern
        .parameters()
        .next()
        .and_then(Parameter::name)
        .map(TokenNode::text),
      Some("x")
    );
    let Expression::List(list) = lambda.body().expect("lambda body") else {
      panic!("expected list")
    };
    assert_eq!(list.items().count(), 2);
  }
}
