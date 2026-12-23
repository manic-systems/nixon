use alloc::{
  borrow::Cow,
  string::String,
  vec::Vec,
};
use core::mem::size_of;

use crate::{
  Diagnostic,
  DiagnosticKind,
  Document,
  Element,
  ElementId,
  ParseOptions,
  Severity,
  SyntaxKind,
  TextRange,
  TextSize,
  UrlLiteralPolicy,
  allocator::{
    SlotId,
    Slots,
  },
  ast::{
    AstNode,
    AttributeComponent,
    AttributeEntry,
    AttributePath,
    AttributeSet,
    BinaryOperation,
    Expression,
    Formal,
    FormalSet,
    HasAttribute,
    Lambda,
    LegacyLet,
    LetIn,
    Root,
    Select,
    StringExpression,
    StringPart,
  },
};

mod sibling_index;

use sibling_index::{
  PathNode,
  SiblingIndex,
};

pub fn validate(
  document: &Document<'_>,
  options: &ParseOptions<'_>,
  scratch: &mut ValidationScratch,
) -> Vec<Diagnostic> {
  scratch.reset();
  let mut diagnostics = Vec::new();
  validate_tokens(document, *options, &mut diagnostics);
  validate_nodes(document, &mut diagnostics, scratch);
  if options.validate_identifiers {
    validate_identifiers(document, *options, &mut diagnostics);
  }
  scratch.reset();
  diagnostics
}

fn validate_tokens(
  document: &Document<'_>,
  options: ParseOptions<'_>,
  diagnostics: &mut Vec<Diagnostic>,
) {
  #[expect(
    clippy::cast_possible_truncation,
    reason = "The tree builder limits the element count to 24 bits."
  )]
  let count = document.element_count() as u32;
  for id in 0..count {
    let Some(Element::Token(token)) = document.element(ElementId::new(id))
    else {
      continue;
    };
    let (kind, severity) = match token.kind() {
      SyntaxKind::PipeFrom | SyntaxKind::PipeInto
        if !options.pipe_operators =>
      {
        (DiagnosticKind::ExperimentalFeatureDisabled, Severity::Error)
      },
      SyntaxKind::Uri if options.uri_literals != UrlLiteralPolicy::Allow => {
        (
          DiagnosticKind::UriLiteral,
          if options.uri_literals == UrlLiteralPolicy::Deny {
            Severity::Error
          } else {
            Severity::Warning
          },
        )
      },
      SyntaxKind::Integer if token.text().parse::<i64>().is_err() => {
        (DiagnosticKind::IntegerOverflow, Severity::Error)
      },
      SyntaxKind::Float if !is_finite_float(token.text()) => {
        (DiagnosticKind::FloatOutOfRange, Severity::Error)
      },
      SyntaxKind::Path if token.text().ends_with('/') => {
        (DiagnosticKind::TrailingSlashPath, Severity::Error)
      },
      _ => continue,
    };
    diagnostics.push(Diagnostic::validation(
      kind,
      severity,
      token.range(),
      token.kind(),
    ));
  }
}

#[expect(
  clippy::expect_used,
  reason = "The match checks the node kind before each cast."
)]
fn validate_nodes(
  document: &Document<'_>,
  diagnostics: &mut Vec<Diagnostic>,
  scratch: &mut ValidationScratch,
) {
  #[expect(
    clippy::cast_possible_truncation,
    reason = "The tree builder limits the element count to 24 bits."
  )]
  let count = document.element_count() as u32;
  for id in 0..count {
    let Some(Element::Node(node)) = document.element(ElementId::new(id)) else {
      continue;
    };
    match node.kind() {
      SyntaxKind::FormalSet => {
        validate_formals(
          FormalSet::cast(node).expect("kind checked"),
          diagnostics,
        );
      },
      SyntaxKind::Lambda => {
        validate_lambda(Lambda::cast(node).expect("kind checked"), diagnostics);
      },
      SyntaxKind::AttributeSet
        if node
          .parent()
          .is_none_or(|parent| parent.kind() != SyntaxKind::Binding) =>
      {
        validate_entries(
          AttributeSet::cast(node).expect("kind checked").entries(),
          false,
          diagnostics,
          document.source(),
          scratch,
        );
      },
      SyntaxKind::LetIn => {
        validate_entries(
          LetIn::cast(node).expect("kind checked").entries(),
          true,
          diagnostics,
          document.source(),
          scratch,
        );
      },
      SyntaxKind::LegacyLet => {
        validate_entries(
          LegacyLet::cast(node).expect("kind checked").entries(),
          false,
          diagnostics,
          document.source(),
          scratch,
        );
      },
      _ => {},
    }
  }
}

fn validate_formals(
  formals: FormalSet<'_, '_>,
  diagnostics: &mut Vec<Diagnostic>,
) {
  let mut names = Vec::new();
  for formal in formals.formals() {
    let Some(name) = formal.name() else {
      continue;
    };
    if names.contains(&name.text()) {
      diagnostics.push(Diagnostic::validation(
        DiagnosticKind::DuplicateFormal,
        Severity::Error,
        name.range(),
        name.kind(),
      ));
    } else {
      names.push(name.text());
    }
  }
}

fn validate_lambda(lambda: Lambda<'_, '_>, diagnostics: &mut Vec<Diagnostic>) {
  let (Some(alias), Some(formals)) = (lambda.argument(), lambda.formal_set())
  else {
    return;
  };
  if formals
    .formals()
    .filter_map(Formal::name)
    .any(|name| name.text() == alias.text())
  {
    diagnostics.push(Diagnostic::validation(
      DiagnosticKind::DuplicateFormal,
      Severity::Error,
      alias.range(),
      alias.kind(),
    ));
  }
}

fn validate_entries<'doc, 'src: 'doc>(
  entries: impl Iterator<Item = AttributeEntry<'doc, 'src>>,
  is_let: bool,
  diagnostics: &mut Vec<Diagnostic>,
  source: &str,
  scratch: &mut ValidationScratch,
) {
  scratch.reset();
  insert_entries(entries, is_let, diagnostics, source, scratch);
  // Dynamic-attribute diagnostics precede path conflicts for each entry group.
  diagnostics.append(&mut scratch.conflicts);
  scratch.reset();
}

fn insert_entries<'doc, 'src: 'doc>(
  entries: impl Iterator<Item = AttributeEntry<'doc, 'src>>,
  is_let: bool,
  diagnostics: &mut Vec<Diagnostic>,
  source: &str,
  scratch: &mut ValidationScratch,
) {
  for entry in entries {
    let prefix_len = scratch.prefix.len();
    match entry {
      AttributeEntry::Binding(binding) => {
        let Some(path) = binding.path() else {
          continue;
        };
        if !scratch.extend_path(path) {
          if is_let {
            diagnostics.push(Diagnostic::validation(
              DiagnosticKind::DynamicAttributeInLet,
              Severity::Error,
              path.syntax().range(),
              SyntaxKind::AttributePath,
            ));
          }
          continue;
        }
        if let Some(Expression::AttributeSet(set)) = binding.value() {
          insert_entries(set.entries(), false, diagnostics, source, scratch);
        } else {
          scratch.insert_leaf(source, path.syntax().range());
        }
      },
      AttributeEntry::Inherit(inherit) => {
        for name in inherit.identifiers() {
          scratch
            .prefix
            .push(StaticName::source(name.range(), name.text()));
          scratch.insert_leaf(source, name.range());
          scratch.prefix.truncate(prefix_len);
        }
        for name in inherit.quoted_identifiers() {
          if let Some(static_name) = scratch.string_name(name) {
            scratch.prefix.push(static_name);
            scratch.insert_leaf(source, name.syntax().range());
            scratch.prefix.truncate(prefix_len);
          }
        }
        if inherit
          .syntax()
          .child_nodes()
          .any(|node| node.kind() == SyntaxKind::Interpolation)
          || inherit.quoted_identifiers().any(|name| {
            name
              .parts()
              .any(|part| matches!(part, StringPart::Interpolation(_)))
          })
        {
          diagnostics.push(Diagnostic::validation(
            DiagnosticKind::DynamicAttributeInInherit,
            Severity::Error,
            inherit.syntax().range(),
            SyntaxKind::Interpolation,
          ));
        }
      },
    }
    scratch.prefix.truncate(prefix_len);
  }
}

struct QuotedBody<'src> {
  text:  &'src str,
  range: TextRange,
}

impl<'src> QuotedBody<'src> {
  fn from_expression(string: StringExpression<'_, 'src>) -> Option<Self> {
    let node = string.syntax();
    let mut children =
      node.children().filter(|child| !child.kind().is_trivia());
    let opening = children
      .next()
      .filter(|child| child.kind() == SyntaxKind::Quote)?;
    let closing = children
      .find(|child| child.kind() != SyntaxKind::StringFragment)
      .filter(|child| child.kind() == SyntaxKind::Quote)?;
    let range = TextRange::new(opening.range().end(), closing.range().start());
    let node_start = node.range().start().as_usize();
    let text = &node.text()[range.start().as_usize() - node_start
      ..range.end().as_usize() - node_start];
    Some(Self { text, range })
  }
}

#[inline(never)]
#[expect(
  clippy::expect_used,
  reason = "Unescaping ASCII backslashes preserves the source's UTF-8."
)]
fn static_string<'src>(
  string: StringExpression<'_, 'src>,
) -> Option<Cow<'src, str>> {
  let body = QuotedBody::from_expression(string)?.text;
  if !body.contains('\\') {
    return Some(Cow::Borrowed(body));
  }
  let mut decoded = Vec::with_capacity(body.len());
  decode_static_string(body, &mut decoded)?;
  Some(Cow::Owned(String::from_utf8(decoded).expect("valid UTF-8")))
}

#[inline(never)]
fn decode_static_string(body: &str, decoded: &mut Vec<u8>) -> Option<()> {
  let mut bytes = body.bytes();
  while let Some(byte) = bytes.next() {
    decoded.push(if byte == b'\\' {
      match bytes.next()? {
        b'n' => b'\n',
        b'r' => b'\r',
        b't' => b'\t',
        other => other,
      }
    } else {
      byte
    });
  }
  Some(())
}

const RETAINED_BUFFER_BYTES: usize = 4096;

// Suffixes distinguish common-prefix names without rescanning the whole name.
// Exact bytes still resolve collisions in the balanced sibling tree.
#[inline(never)]
fn name_fingerprint(bytes: &[u8]) -> u32 {
  let mut suffix = [0; size_of::<u32>()];
  let count = bytes.len().min(suffix.len());
  suffix[..count].copy_from_slice(&bytes[bytes.len() - count..]);
  u32::from_be_bytes(suffix)
}

#[derive(Clone, Copy)]
struct StaticName {
  range:       TextRange,
  fingerprint: u32,
  decoded:     bool,
}

impl StaticName {
  fn source(range: TextRange, text: &str) -> Self {
    Self {
      range,
      fingerprint: name_fingerprint(text.as_bytes()),
      decoded: false,
    }
  }

  fn bytes<'a>(self, source: &'a str, decoded: &'a [u8]) -> &'a [u8] {
    let bytes = if self.decoded {
      decoded
    } else {
      source.as_bytes()
    };
    &bytes[self.range.start().as_usize()..self.range.end().as_usize()]
  }
}

#[derive(Default)]
pub struct ValidationScratch {
  nodes:     Slots<PathNode>,
  root:      Option<SlotId>,
  prefix:    Vec<StaticName>,
  decoded:   Vec<u8>,
  conflicts: Vec<Diagnostic>,
}

impl ValidationScratch {
  pub(crate) fn reset(&mut self) {
    self.nodes.reset();
    self.root = None;
    self.prefix.clear();
    self.decoded.clear();
    self.conflicts.clear();
    if self.prefix.capacity() * size_of::<StaticName>() > RETAINED_BUFFER_BYTES
    {
      self.prefix = Vec::new();
    }
    if self.decoded.capacity() > RETAINED_BUFFER_BYTES {
      self.decoded = Vec::new();
    }
    if self.conflicts.capacity() * size_of::<Diagnostic>()
      > RETAINED_BUFFER_BYTES
    {
      self.conflicts = Vec::new();
    }
  }

  pub(crate) fn trim(&mut self) {
    self.nodes.trim();
    self.prefix = Vec::new();
    self.decoded = Vec::new();
    self.conflicts = Vec::new();
  }

  pub(crate) fn allocated_bytes(&self) -> usize {
    self.nodes.allocated_bytes()
      + self.prefix.capacity() * size_of::<StaticName>()
      + self.decoded.capacity()
      + self.conflicts.capacity() * size_of::<Diagnostic>()
  }

  fn extend_path(&mut self, path: AttributePath<'_, '_>) -> bool {
    let prefix_len = self.prefix.len();
    let decoded_len = self.decoded.len();
    for component in path.components() {
      let name = match component {
        AttributeComponent::Identifier(token) => {
          Some(StaticName::source(token.range(), token.text()))
        },
        AttributeComponent::String(string) => self.string_name(string),
        AttributeComponent::Interpolation(_) => None,
      };
      let Some(name) = name else {
        self.prefix.truncate(prefix_len);
        self.decoded.truncate(decoded_len);
        return false;
      };
      self.prefix.push(name);
    }
    true
  }

  #[expect(
    clippy::expect_used,
    reason = "Decoded names occupy no more bytes than their source ranges."
  )]
  fn string_name(
    &mut self,
    string: StringExpression<'_, '_>,
  ) -> Option<StaticName> {
    let QuotedBody { text: body, range } = QuotedBody::from_expression(string)?;
    if !body.contains('\\') {
      return Some(StaticName::source(range, body));
    }
    let start = self.decoded.len();
    decode_static_string(body, &mut self.decoded)?;
    Some(StaticName {
      range:       TextRange::new(
        TextSize::new(u32::try_from(start).expect("source fits in u32")),
        TextSize::new(
          u32::try_from(self.decoded.len()).expect("source fits in u32"),
        ),
      ),
      fingerprint: name_fingerprint(&self.decoded[start..]),
      decoded:     true,
    })
  }

  fn insert_leaf(&mut self, source: &str, range: TextRange) {
    let root = *self.root.get_or_insert_with(|| {
      self.nodes.push(PathNode::new(StaticName {
        range:       TextRange::default(),
        fingerprint: 0,
        decoded:     false,
      }))
    });
    let mut paths = PathTree {
      index: SiblingIndex::new(&mut self.nodes, source, &self.decoded),
    };
    if let Some(kind) = paths.insert_path(root, &self.prefix) {
      self.record_conflict(kind, range);
    }
  }

  fn record_conflict(&mut self, kind: DiagnosticKind, range: TextRange) {
    self.conflicts.push(Diagnostic::validation(
      kind,
      Severity::Error,
      range,
      SyntaxKind::AttributePath,
    ));
  }
}

struct PathTree<'a> {
  index: SiblingIndex<'a>,
}

impl PathTree<'_> {
  fn insert_path(
    &mut self,
    mut current: SlotId,
    prefix: &[StaticName],
  ) -> Option<DiagnosticKind> {
    for &name in prefix {
      if self.index.node(current).terminal {
        return Some(DiagnosticKind::ConflictingAttribute);
      }
      current = self.index.get_or_insert(current, name);
    }
    let node = self.index.node_mut(current);
    if node.terminal {
      Some(DiagnosticKind::DuplicateAttribute)
    } else if node.has_children() {
      Some(DiagnosticKind::ConflictingAttribute)
    } else {
      node.terminal = true;
      None
    }
  }
}

fn is_finite_float(text: &str) -> bool {
  text.parse::<f64>().is_ok_and(f64::is_finite)
}

fn validate_identifiers(
  document: &Document<'_>,
  options: ParseOptions<'_>,
  diagnostics: &mut Vec<Diagnostic>,
) {
  let Some(expression) = Root::cast(document.root()).and_then(Root::expression)
  else {
    return;
  };
  let mut scope = Scope {
    frames:             Vec::new(),
    dynamic:            0,
    depth:              0,
    additional_globals: options.additional_globals,
  };
  validate_expression(expression, &mut scope, diagnostics);
}

struct Scope<'src, 'options> {
  frames:             Vec<Vec<Cow<'src, str>>>,
  dynamic:            usize,
  depth:              u16,
  additional_globals: &'options [&'options str],
}

impl Scope<'_, '_> {
  fn contains(&self, name: &str) -> bool {
    self.dynamic > 0
      || self
        .frames
        .iter()
        .rev()
        .any(|frame| frame.iter().any(|candidate| candidate == name))
      || BASE_GLOBALS.binary_search(&name).is_ok()
      || self.additional_globals.contains(&name)
  }
}

fn validate_expression<'doc, 'src: 'doc>(
  expression: Expression<'doc, 'src>,
  scope: &mut Scope<'src, '_>,
  diagnostics: &mut Vec<Diagnostic>,
) {
  if scope.depth == crate::MAX_NESTING_DEPTH {
    diagnostics.push(Diagnostic::validation(
      DiagnosticKind::NestingLimit,
      Severity::Error,
      expression.syntax().range(),
      expression.syntax().kind(),
    ));
    return;
  }
  scope.depth += 1;
  validate_expression_inner(expression, scope, diagnostics);
  scope.depth -= 1;
}

fn validate_expression_inner<'doc, 'src: 'doc>(
  expression: Expression<'doc, 'src>,
  scope: &mut Scope<'src, '_>,
  diagnostics: &mut Vec<Diagnostic>,
) {
  match expression {
    Expression::Literal(literal) => {
      let Some(token) = literal.token() else {
        return;
      };
      if token.kind() == SyntaxKind::Identifier && !scope.contains(token.text())
      {
        diagnostics.push(Diagnostic::validation(
          DiagnosticKind::UndefinedVariable,
          Severity::Error,
          token.range(),
          token.kind(),
        ));
      }
    },
    Expression::String(string) => {
      for part in string.parts() {
        if let StringPart::Interpolation(interpolation) = part
          && let Some(expression) = interpolation.expression()
        {
          validate_expression(expression, scope, diagnostics);
        }
      }
    },
    Expression::Path(path) => {
      for part in path.parts() {
        if let StringPart::Interpolation(interpolation) = part
          && let Some(expression) = interpolation.expression()
        {
          validate_expression(expression, scope, diagnostics);
        }
      }
    },
    Expression::Parenthesized(parenthesized) => {
      if let Some(expression) = parenthesized.expression() {
        validate_expression(expression, scope, diagnostics);
      }
    },
    Expression::List(list) => {
      for item in list.items() {
        validate_expression(item, scope, diagnostics);
      }
    },
    Expression::AttributeSet(set) => {
      validate_attribute_set(set, scope, diagnostics);
    },
    Expression::LetIn(let_in) => validate_let(let_in, scope, diagnostics),
    Expression::LegacyLet(legacy) => {
      validate_legacy_let(legacy, scope, diagnostics);
    },
    Expression::IfThenElse(conditional) => {
      for expression in [
        conditional.condition(),
        conditional.then_branch(),
        conditional.else_branch(),
      ]
      .into_iter()
      .flatten()
      {
        validate_expression(expression, scope, diagnostics);
      }
    },
    Expression::Assert(mut assertion) => {
      loop {
        if let Some(condition) = assertion.condition() {
          validate_expression(condition, scope, diagnostics);
        }
        match assertion.body() {
          Some(Expression::Assert(next)) => assertion = next,
          Some(body) => {
            validate_expression(body, scope, diagnostics);
            break;
          },
          None => break,
        }
      }
    },
    Expression::With(with) => {
      if let Some(scope_expression) = with.scope() {
        validate_expression(scope_expression, scope, diagnostics);
      }
      scope.dynamic += 1;
      if let Some(body) = with.body() {
        validate_expression(body, scope, diagnostics);
      }
      scope.dynamic -= 1;
    },
    Expression::Lambda(lambda) => validate_function(lambda, scope, diagnostics),
    Expression::Apply(apply) => {
      validate_pair(apply.function(), apply.argument(), scope, diagnostics);
    },
    Expression::Select(select) => validate_select(select, scope, diagnostics),
    Expression::HasAttribute(test) => {
      validate_has_attribute(test, scope, diagnostics);
    },
    Expression::Unary(operation) => {
      if let Some(operand) = operation.operand() {
        validate_expression(operand, scope, diagnostics);
      }
    },
    Expression::Binary(operation) => {
      validate_binary(operation, scope, diagnostics);
    },
    Expression::Error(_) => {},
  }
}

fn validate_pair<'doc, 'src: 'doc>(
  first: Option<Expression<'doc, 'src>>,
  second: Option<Expression<'doc, 'src>>,
  scope: &mut Scope<'src, '_>,
  diagnostics: &mut Vec<Diagnostic>,
) {
  for expression in [first, second].into_iter().flatten() {
    validate_expression(expression, scope, diagnostics);
  }
}

fn validate_binary<'doc, 'src: 'doc>(
  operation: BinaryOperation<'doc, 'src>,
  scope: &mut Scope<'src, '_>,
  diagnostics: &mut Vec<Diagnostic>,
) {
  validate_pair(operation.left(), operation.right(), scope, diagnostics);
}

fn validate_select<'doc, 'src: 'doc>(
  select: Select<'doc, 'src>,
  scope: &mut Scope<'src, '_>,
  diagnostics: &mut Vec<Diagnostic>,
) {
  if let Some(value) = select.value() {
    validate_expression(value, scope, diagnostics);
  }
  if let Some(path) = select.path() {
    validate_attribute_path(path, scope, diagnostics);
  }
  if let Some(default) = select.default() {
    validate_expression(default, scope, diagnostics);
  }
}

fn validate_has_attribute<'doc, 'src: 'doc>(
  test: HasAttribute<'doc, 'src>,
  scope: &mut Scope<'src, '_>,
  diagnostics: &mut Vec<Diagnostic>,
) {
  if let Some(value) = test.value() {
    validate_expression(value, scope, diagnostics);
  }
  if let Some(path) = test.path() {
    validate_attribute_path(path, scope, diagnostics);
  }
}

fn validate_attribute_path<'doc, 'src: 'doc>(
  path: AttributePath<'doc, 'src>,
  scope: &mut Scope<'src, '_>,
  diagnostics: &mut Vec<Diagnostic>,
) {
  for component in path.components() {
    match component {
      AttributeComponent::String(string) => {
        for part in string.parts() {
          if let StringPart::Interpolation(interpolation) = part
            && let Some(expression) = interpolation.expression()
          {
            validate_expression(expression, scope, diagnostics);
          }
        }
      },
      AttributeComponent::Interpolation(interpolation) => {
        if let Some(expression) = interpolation.expression() {
          validate_expression(expression, scope, diagnostics);
        }
      },
      AttributeComponent::Identifier(_) => {},
    }
  }
}

fn validate_function<'doc, 'src: 'doc>(
  lambda: Lambda<'doc, 'src>,
  scope: &mut Scope<'src, '_>,
  diagnostics: &mut Vec<Diagnostic>,
) {
  let mut frame = Vec::new();
  if let Some(argument) = lambda.argument() {
    frame.push(Cow::Borrowed(argument.text()));
  }
  if let Some(formals) = lambda.formal_set() {
    frame.extend(
      formals
        .formals()
        .filter_map(Formal::name)
        .map(|name| Cow::Borrowed(name.text())),
    );
  }
  scope.frames.push(frame);
  if let Some(formals) = lambda.formal_set() {
    for default in formals.formals().filter_map(Formal::default) {
      validate_expression(default, scope, diagnostics);
    }
  }
  if let Some(body) = lambda.body() {
    validate_expression(body, scope, diagnostics);
  }
  scope.frames.pop();
}

fn validate_let<'doc, 'src: 'doc>(
  let_in: LetIn<'doc, 'src>,
  scope: &mut Scope<'src, '_>,
  diagnostics: &mut Vec<Diagnostic>,
) {
  let frame = collect_entry_names(let_in.entries());
  scope.frames.push(frame);
  for entry in let_in.entries() {
    validate_entry(entry, scope, diagnostics);
  }
  if let Some(body) = let_in.body() {
    validate_expression(body, scope, diagnostics);
  }
  scope.frames.pop();
}

fn validate_legacy_let<'doc, 'src: 'doc>(
  legacy: LegacyLet<'doc, 'src>,
  scope: &mut Scope<'src, '_>,
  diagnostics: &mut Vec<Diagnostic>,
) {
  let frame = collect_entry_names(legacy.entries());
  scope.frames.push(frame);
  for entry in legacy.entries() {
    validate_entry(entry, scope, diagnostics);
  }
  scope.frames.pop();
}

fn validate_attribute_set<'doc, 'src: 'doc>(
  set: AttributeSet<'doc, 'src>,
  scope: &mut Scope<'src, '_>,
  diagnostics: &mut Vec<Diagnostic>,
) {
  if set.is_recursive() {
    scope.frames.push(collect_entry_names(set.entries()));
  }
  for entry in set.entries() {
    validate_entry(entry, scope, diagnostics);
  }
  if set.is_recursive() {
    scope.frames.pop();
  }
}

fn validate_entry<'doc, 'src: 'doc>(
  entry: AttributeEntry<'doc, 'src>,
  scope: &mut Scope<'src, '_>,
  diagnostics: &mut Vec<Diagnostic>,
) {
  match entry {
    AttributeEntry::Binding(binding) => {
      if let Some(path) = binding.path() {
        validate_attribute_path(path, scope, diagnostics);
      }
      if let Some(value) = binding.value() {
        validate_expression(value, scope, diagnostics);
      }
    },
    AttributeEntry::Inherit(inherit) => {
      let source = inherit.source();
      if let Some(source) = source {
        validate_expression(source, scope, diagnostics);
      } else {
        for name in inherit.identifiers() {
          if !scope.contains(name.text()) {
            diagnostics.push(Diagnostic::validation(
              DiagnosticKind::UndefinedVariable,
              Severity::Error,
              name.range(),
              name.kind(),
            ));
          }
        }
        for name in inherit.quoted_identifiers() {
          if let Some(value) = static_string(name)
            && !scope.contains(&value)
          {
            diagnostics.push(Diagnostic::validation(
              DiagnosticKind::UndefinedVariable,
              Severity::Error,
              name.syntax().range(),
              SyntaxKind::String,
            ));
          }
        }
      }
    },
  }
}

fn collect_entry_names<'doc, 'src: 'doc>(
  entries: impl Iterator<Item = AttributeEntry<'doc, 'src>>,
) -> Vec<Cow<'src, str>> {
  let mut names = Vec::new();
  for entry in entries {
    match entry {
      AttributeEntry::Binding(binding) => {
        if let Some(path) = binding.path()
          && let Some(name) = first_static_component(path)
        {
          names.push(name);
        }
      },
      AttributeEntry::Inherit(inherit) => {
        names
          .extend(inherit.identifiers().map(|name| Cow::Borrowed(name.text())));
        names.extend(inherit.quoted_identifiers().filter_map(static_string));
      },
    }
  }
  names
}

fn first_static_component<'doc, 'src: 'doc>(
  path: AttributePath<'doc, 'src>,
) -> Option<Cow<'src, str>> {
  match path.components().next()? {
    AttributeComponent::Identifier(token) => Some(Cow::Borrowed(token.text())),
    AttributeComponent::String(string) => static_string(string),
    AttributeComponent::Interpolation(_) => None,
  }
}

const BASE_GLOBALS: &[&str] = &[
  "__add",
  "__addDrvOutputDependencies",
  "__addErrorContext",
  "__all",
  "__any",
  "__appendContext",
  "__attrNames",
  "__attrValues",
  "__bitAnd",
  "__bitOr",
  "__bitXor",
  "__catAttrs",
  "__ceil",
  "__compareVersions",
  "__concatLists",
  "__concatMap",
  "__concatStringsSep",
  "__convertHash",
  "__curPos",
  "__currentSystem",
  "__currentTime",
  "__deepSeq",
  "__div",
  "__elem",
  "__elemAt",
  "__exec",
  "__fetchClosure",
  "__fetchurl",
  "__filter",
  "__filterSource",
  "__findFile",
  "__floor",
  "__foldl",
  "__forceLazyFetcherAttr",
  "__fromJSON",
  "__functionArgs",
  "__genList",
  "__genericClosure",
  "__getAttr",
  "__getContext",
  "__getEnv",
  "__groupBy",
  "__hasAttr",
  "__hasContext",
  "__hashFile",
  "__hashString",
  "__head",
  "__importNative",
  "__intersectAttrs",
  "__isAttrs",
  "__isBool",
  "__isFloat",
  "__isFunction",
  "__isInt",
  "__isList",
  "__isPath",
  "__isString",
  "__langVersion",
  "__length",
  "__lessThan",
  "__listToAttrs",
  "__mapAttrs",
  "__match",
  "__mul",
  "__nixPath",
  "__nixVersion",
  "__outputOf",
  "__parseDrvName",
  "__partition",
  "__path",
  "__pathExists",
  "__readDir",
  "__readFile",
  "__readFileType",
  "__replaceStrings",
  "__seq",
  "__sort",
  "__split",
  "__splitVersion",
  "__storeDir",
  "__storePath",
  "__stringLength",
  "__sub",
  "__substring",
  "__tail",
  "__toFile",
  "__toJSON",
  "__toPath",
  "__toXML",
  "__trace",
  "__traceVerbose",
  "__tryEval",
  "__typeOf",
  "__unsafeDiscardOutputDependency",
  "__unsafeDiscardStringContext",
  "__unsafeGetAttrPos",
  "__warn",
  "__zipAttrsWith",
  "abort",
  "baseNameOf",
  "break",
  "builtins",
  "derivation",
  "derivationStrict",
  "dirOf",
  "false",
  "fetchFinalTree",
  "fetchGit",
  "fetchMercurial",
  "fetchTarball",
  "fetchTree",
  "fromTOML",
  "import",
  "isNull",
  "map",
  "null",
  "placeholder",
  "removeAttrs",
  "scopedImport",
  "throw",
  "toString",
  "true",
];

#[cfg(test)]
mod tests {
  use alloc::{
    string::String,
    vec::Vec,
  };
  use core::fmt::Write;

  use super::{
    BASE_GLOBALS,
    PathNode,
    PathTree,
    SiblingIndex,
    StaticName,
    ValidationScratch,
    validate,
  };
  use crate::{
    DiagnosticKind,
    ParseOptions,
    TextRange,
    TextSize,
    UrlLiteralPolicy,
    allocator::Slots,
    ast::{
      AstNode,
      AttributeEntry,
      AttributeSet,
    },
    parse,
    parse_syntax,
    parse_with_options,
  };

  #[expect(
    clippy::expect_used,
    reason = "The test fixture must fit in a syntax tree."
  )]
  fn has(source: &str, kind: DiagnosticKind) -> bool {
    parse(source)
      .expect("small source")
      .diagnostics()
      .iter()
      .any(|diagnostic| diagnostic.kind() == kind)
  }

  #[test]
  fn checks_formals_and_attribute_paths() {
    assert!(has("{ x, x }: x", DiagnosticKind::DuplicateFormal));
    assert!(has("x@{ x }: x", DiagnosticKind::DuplicateFormal));
    assert!(has("{ a = 1; a = 2; }", DiagnosticKind::DuplicateAttribute));
    assert!(has(
      "{ a = 1; a.b = 2; }",
      DiagnosticKind::ConflictingAttribute
    ));
    assert!(has(
      "{ a.b = 1; a = 2; }",
      DiagnosticKind::ConflictingAttribute
    ));
    assert!(has(
      "{ a.b = 1; a = { b = 2; }; }",
      DiagnosticKind::DuplicateAttribute
    ));
  }

  #[test]
  fn escaped_static_names_are_equivalent() {
    for source in [
      r#"{"\a"=1;a=2;}"#,
      "{\"\\n\\r\\t\"=1;\"\n\r\t\"=2;}",
      "{\"\\\u{e9}\"=1;\"\u{e9}\"=2;}",
    ] {
      assert!(has(source, DiagnosticKind::DuplicateAttribute));
    }
  }

  #[test]
  #[expect(
    clippy::expect_used,
    reason = "The quoted attribute fixtures fit compact offsets."
  )]
  fn quoted_names_ignore_leading_trivia() {
    for source in [
      r#"{ "a"=1;a=2;}"#,
      "{\n# leading comment\n\"a\"=1;\"a\"=2;}",
      r#"{/* \"${not_an_interpolation}\" */ "a"=1;"a"=2;}"#,
      r#"{a./* component comment */ "b"=1;a.b=2;}"#,
      r#"{ "a\tb"=1; "a\tb"=2;}"#,
      r#"{ ""=1; ""=2;}"#,
      r#"{ " a "=1;a=2; " a "=3;}"#,
      r#"{ "\${name}"=1; "\${name}"=2;}"#,
    ] {
      let document = parse(source).expect("quoted attribute fixture");
      let diagnostic_kinds: Vec<_> = document
        .diagnostics()
        .iter()
        .map(|diagnostic| diagnostic.kind())
        .collect();
      assert_eq!(
        diagnostic_kinds,
        [DiagnosticKind::DuplicateAttribute],
        "{source}"
      );
    }
    let dynamic_source = r#"{ "${"a"}"=1; "${"a"}"=2;}"#;
    assert!(
      parse(dynamic_source)
        .expect("dynamic attribute fixture")
        .is_valid()
    );
    let quoted_binding = r#"let /* binding comment */ "a" = 1; in a"#;
    assert!(
      parse(quoted_binding)
        .expect("quoted binding fixture")
        .is_valid()
    );
  }

  #[test]
  fn validates_quoted_inherit_names() {
    // A quoted name is looked up in the enclosing scope, like an
    // identifier.
    assert!(has(
      r#"{ inherit "a"; }"#,
      DiagnosticKind::UndefinedVariable
    ));
    assert!(has(
      r#"{ inherit "a" b; }"#,
      DiagnosticKind::UndefinedVariable
    ));
    assert!(!has(
      r#"let a = 1; in { inherit "a"; }"#,
      DiagnosticKind::UndefinedVariable
    ));
    // Dynamic names cannot be resolved statically.
    assert!(!has(
      r#"{ inherit "a${"b"}"; }"#,
      DiagnosticKind::UndefinedVariable
    ));
    // Dynamic names are not allowed in inherit at all.
    assert!(has(
      r#"{ inherit "a${"b"}"; }"#,
      DiagnosticKind::DynamicAttributeInInherit
    ));
    // Quoted names also participate in duplicate detection.
    assert!(has(
      r#"{ a = 1; inherit "a"; }"#,
      DiagnosticKind::DuplicateAttribute
    ));
  }

  #[test]
  #[expect(
    clippy::expect_used,
    reason = "The collision fixture fits compact offsets."
  )]
  fn same_suffix_names_remain_distinct_when_fingerprints_collide() {
    let document = parse(
      r#"{"first_ending_tail"=1;"other_ending_tail"=2;"first_ending_tail"=3;}"#,
    )
    .expect("same-suffix attribute fixture");
    let diagnostic_kinds: Vec<_> = document
      .diagnostics()
      .iter()
      .map(|diagnostic| diagnostic.kind())
      .collect();
    assert_eq!(diagnostic_kinds, [DiagnosticKind::DuplicateAttribute]);
  }

  #[test]
  fn fingerprint_collisions_preserve_distinct_names_and_duplicates() {
    let colliding_names = [0, 1, 2, 3, 4, 5, 6].map(|start| {
      StaticName {
        range:       TextRange::new(
          TextSize::new(start),
          TextSize::new(start + 1),
        ),
        fingerprint: 0,
        decoded:     false,
      }
    });
    let [
      first_inline_name,
      second_inline_name,
      ..,
      last_overflow_name,
    ] = colliding_names;
    let mut nodes = Slots::default();
    let root = nodes.push(PathNode::new(first_inline_name));
    let mut paths = PathTree {
      index: SiblingIndex::new(&mut nodes, "abcdefg", &[]),
    };
    for name in colliding_names {
      assert_eq!(paths.insert_path(root, &[name]), None);
    }
    for name in colliding_names.into_iter().rev() {
      assert_eq!(
        paths.insert_path(root, &[name]),
        Some(DiagnosticKind::DuplicateAttribute)
      );
    }
    assert_eq!(
      paths.insert_path(root, &[first_inline_name, second_inline_name]),
      Some(DiagnosticKind::ConflictingAttribute)
    );
    assert_eq!(
      paths.insert_path(root, &[last_overflow_name, first_inline_name]),
      Some(DiagnosticKind::ConflictingAttribute)
    );
    assert_eq!(nodes.len(), colliding_names.len() + 1);
  }

  #[test]
  #[expect(
    clippy::expect_used,
    reason = "The fixture contains three binding paths."
  )]
  fn dynamic_paths_restore_name_buffers() {
    let source = r#"{"a\tb"=1;"discard\n".${"dynamic"}=2;"a\tb"=3;}"#;
    let document = parse_syntax(source).expect("small source");
    let set = document
      .root()
      .child_nodes()
      .find_map(AttributeSet::cast)
      .expect("attribute set fixture");
    let mut paths = set.entries().filter_map(|entry| {
      match entry {
        AttributeEntry::Binding(binding) => binding.path(),
        AttributeEntry::Inherit(_) => None,
      }
    });
    let mut scratch = ValidationScratch::default();
    let initial_path = paths.next().expect("initial static path");
    assert!(scratch.extend_path(initial_path));
    scratch.insert_leaf(source, initial_path.syntax().range());
    let prefix_before_failure = scratch.prefix.len();
    let decoded_before_failure = scratch.decoded.clone();
    let dynamic_path = paths.next().expect("dynamic path");
    assert!(!scratch.extend_path(dynamic_path));
    assert_eq!(scratch.prefix.len(), prefix_before_failure);
    assert_eq!(scratch.decoded, decoded_before_failure);
    assert_eq!(
      scratch
        .prefix
        .first()
        .expect("preserved initial static name")
        .bytes(source, &scratch.decoded),
      b"a\tb"
    );
    scratch.prefix.clear();
    let duplicate_path = paths.next().expect("duplicate static path");
    assert!(scratch.extend_path(duplicate_path));
    scratch.insert_leaf(source, duplicate_path.syntax().range());
    assert_eq!(scratch.conflicts.len(), 1);
    assert_eq!(
      scratch.conflicts[0].kind(),
      DiagnosticKind::DuplicateAttribute
    );
  }

  #[test]
  #[expect(
    clippy::expect_used,
    reason = "The test fixtures must fit in a syntax tree."
  )]
  fn merges_nested_sets_and_skips_dynamic_siblings() {
    assert!(
      parse("{ a.b = 1; a.c = 2; a = { d = 3; }; }")
        .expect("small source")
        .is_valid()
    );
    let source = r#"{ a.${"dynamic"} = 1; a.c = 2; a.c = 3; a = 4; }"#;
    let document = parse(source).expect("small source");
    let kinds: Vec<_> = document
      .diagnostics()
      .iter()
      .map(|diagnostic| diagnostic.kind())
      .collect();
    assert_eq!(kinds, [
      DiagnosticKind::DuplicateAttribute,
      DiagnosticKind::ConflictingAttribute
    ]);
  }

  #[test]
  #[expect(
    clippy::expect_used,
    reason = "The test fixture must fit in a syntax tree."
  )]
  fn preserves_dynamic_then_conflict_diagnostic_order() {
    let document =
      parse(r#"let a = 1; a = 2; ${"dynamic"} = 3; b.c = 1; b = 2; in 0"#)
        .expect("small source");
    let kinds: Vec<_> = document
      .diagnostics()
      .iter()
      .map(|diagnostic| diagnostic.kind())
      .collect();
    assert_eq!(kinds, [
      DiagnosticKind::DynamicAttributeInLet,
      DiagnosticKind::DuplicateAttribute,
      DiagnosticKind::ConflictingAttribute,
    ]);
  }

  #[test]
  #[expect(
    clippy::expect_used,
    reason = "The test fixture must fit in a syntax tree."
  )]
  fn high_fanout_reports_conflicts_in_insertion_order() {
    for stride in [1, 4095, 2053] {
      let mut source = String::from("{");
      for ordinal in 0..4096 {
        let index = ordinal * stride % 4096;
        write!(source, "k{index:04} = 0;").expect("writing to String");
      }
      source.push_str("k4095 = 1; k0000 = 1; k2048.x = 1; }");
      let document = parse(&source).expect("small source");
      let conflicts: Vec<_> = document
        .diagnostics()
        .iter()
        .map(|diagnostic| {
          let range = diagnostic.range();
          (
            diagnostic.kind(),
            &source[range.start().as_usize()..range.end().as_usize()],
          )
        })
        .collect();
      assert_eq!(conflicts, [
        (DiagnosticKind::DuplicateAttribute, "k4095"),
        (DiagnosticKind::DuplicateAttribute, " k0000"),
        (DiagnosticKind::ConflictingAttribute, " k2048.x"),
      ]);
    }
  }

  #[test]
  #[expect(
    clippy::expect_used,
    reason = "The test fixtures must fit in a syntax tree."
  )]
  fn scratch_resets_across_source_lifetimes() {
    let mut scratch = ValidationScratch::default();
    let options = ParseOptions::default();
    {
      let source = String::from(r#"{"a\tb"=1;"a\tb"=2;}"#);
      let document = parse_syntax(&source).expect("small source");
      let diagnostics = validate(&document, &options, &mut scratch);
      assert_eq!(diagnostics.len(), 1);
      assert_eq!(diagnostics[0].kind(), DiagnosticKind::DuplicateAttribute);
    }
    let retained = scratch.allocated_bytes();
    assert!(retained > 0);
    {
      let source = String::from("{ x = 0; }");
      let document = parse_syntax(&source).expect("small source");
      assert_eq!(validate(&document, &options, &mut scratch), []);
    }
    assert_eq!(scratch.allocated_bytes(), retained);
    scratch.trim();
    assert_eq!(scratch.allocated_bytes(), 0);
  }

  #[test]
  fn checks_numeric_and_path_limits() {
    assert!(has("9223372036854775808", DiagnosticKind::IntegerOverflow));
    assert!(has("1.0e999", DiagnosticKind::FloatOutOfRange));
    assert!(has("./foo/", DiagnosticKind::TrailingSlashPath));
  }

  #[test]
  #[expect(
    clippy::expect_used,
    reason = "The test fixture must fit in a syntax tree."
  )]
  fn honors_feature_and_uri_options() {
    assert!(has("x |> f", DiagnosticKind::ExperimentalFeatureDisabled));
    let options = ParseOptions {
      pipe_operators: true,
      uri_literals: UrlLiteralPolicy::Allow,
      validate_identifiers: false,
      ..ParseOptions::default()
    };
    assert!(
      parse_with_options("x |> f", options)
        .expect("small source")
        .is_valid()
    );
  }

  #[test]
  #[expect(
    clippy::expect_used,
    reason = "The test fixtures must fit in a syntax tree."
  )]
  fn resolves_static_scopes() {
    assert!(has("missing", DiagnosticKind::UndefinedVariable));
    assert!(
      parse("let x = y; y = 1; in x")
        .expect("small source")
        .is_valid()
    );
    assert!(parse("{ x, y ? x }: y").expect("small source").is_valid());
    assert!(
      parse("with builtins; unknownName")
        .expect("small source")
        .is_valid()
    );
    assert!(has(
      "with missing; unknownName",
      DiagnosticKind::UndefinedVariable
    ));
  }

  #[test]
  fn base_globals_are_sorted() {
    assert!(BASE_GLOBALS.windows(2).all(|pair| pair[0] < pair[1]));
  }
}
