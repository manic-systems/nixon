use alloc::{
  boxed::Box,
  vec::Vec,
};
use core::{
  fmt,
  iter::FusedIterator,
  mem,
};

use crate::{
  Diagnostic,
  InputError,
  Severity,
  SyntaxKind,
  TextRange,
  TextSize,
  Token,
  allocator::{
    RecordIndex,
    Region,
    Slabs,
    SlotId,
    Slots,
  },
};

const NONE: u32 = u32::MAX;
const COMPACT_NONE: u32 = 0x00FF_FFFF;

/// An element identifier within one parsed [`Document`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(transparent)]
pub struct ElementId(u32);

impl ElementId {
  /// Creates an identifier from its compact numeric representation.
  #[must_use]
  pub const fn new(value: u32) -> Self {
    Self(value)
  }

  /// Returns the compact numeric representation.
  #[must_use]
  pub const fn get(self) -> u32 {
    self.0
  }
}

#[derive(Clone, Copy, Debug)]
struct RawElement {
  kind:         SyntaxKind,
  range:        [u8; 8],
  parent:       [u8; 3],
  next_sibling: [u8; 3],
}

const _: () = assert!(size_of::<RawElement>() == 15);

impl RawElement {
  const fn new(kind: SyntaxKind, range: TextRange, parent: u32) -> Self {
    Self {
      kind,
      range: encode_range(range),
      parent: encode_link(parent),
      next_sibling: encode_link(NONE),
    }
  }

  const fn range(self) -> TextRange {
    decode_range(self.range)
  }

  const fn set_range(&mut self, range: TextRange) {
    self.range = encode_range(range);
  }

  const fn parent(self) -> u32 {
    decode_link(self.parent)
  }

  const fn next_sibling(self) -> u32 {
    decode_link(self.next_sibling)
  }

  const fn set_next_sibling(&mut self, sibling: u32) {
    self.next_sibling = encode_link(sibling);
  }
}

const fn encode_link(link: u32) -> [u8; 3] {
  let bytes = if link == NONE { COMPACT_NONE } else { link }.to_le_bytes();
  [bytes[0], bytes[1], bytes[2]]
}

const fn decode_link(bytes: [u8; 3]) -> u32 {
  let value = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0]);
  if value == COMPACT_NONE { NONE } else { value }
}

const fn encode_range(range: TextRange) -> [u8; 8] {
  let start = range.start().get().to_le_bytes();
  let end = range.end().get().to_le_bytes();
  [
    start[0], start[1], start[2], start[3], end[0], end[1], end[2], end[3],
  ]
}

const fn decode_range(bytes: [u8; 8]) -> TextRange {
  TextRange::new(
    TextSize::new(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
    TextSize::new(u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]])),
  )
}

pub struct ElementStore {
  records: Slabs<RawElement>,
}

impl ElementStore {
  fn get(&self, index: RecordIndex) -> Option<&RawElement> {
    self.records.get(index)
  }
}

struct ElementBuilder {
  records: Region<RawElement>,
}

impl ElementBuilder {
  const fn new() -> Self {
    Self {
      records: Region::new(),
    }
  }

  #[expect(
    clippy::cast_possible_truncation,
    reason = "The element limit fits in 24 bits."
  )]
  const fn next_id(&self) -> Result<u32, InputError> {
    if self.records.len() == COMPACT_NONE as usize {
      Err(InputError::TooManyElements)
    } else {
      Ok(self.records.len() as u32)
    }
  }

  fn push(&mut self, element: RawElement) {
    self.records.push(element);
  }

  fn get_mut(&mut self, index: RecordIndex) -> &mut RawElement {
    self.records.get_mut(index)
  }

  fn finish(self) -> ElementStore {
    ElementStore {
      records: self.records.freeze(),
    }
  }
}

/// A parsed Nix source file and its compact lossless syntax tree.
pub struct Document<'src> {
  pub(crate) source:      &'src str,
  pub(crate) elements:    ElementStore,
  pub(crate) diagnostics: Box<[Diagnostic]>,
}

impl<'src> Document<'src> {
  pub(crate) fn new(
    source: &'src str,
    elements: ElementStore,
    diagnostics: Vec<Diagnostic>,
  ) -> Self {
    Self {
      source,
      elements,
      diagnostics: diagnostics.into_boxed_slice(),
    }
  }

  /// Returns the original source.
  #[must_use]
  pub const fn source(&self) -> &'src str {
    self.source
  }

  /// Returns the root syntax node.
  #[must_use]
  pub const fn root(&self) -> Node<'_, 'src> {
    Node {
      document: self,
      id:       ElementId::new(0),
    }
  }

  /// Looks up an element by its document-local identifier.
  #[must_use]
  pub fn element(&self, id: ElementId) -> Option<Element<'_, 'src>> {
    let raw = self.elements.get(RecordIndex::new(id.0 as usize))?;
    Some(self.element_view(id, raw.kind))
  }

  const fn element_view(
    &self,
    id: ElementId,
    kind: SyntaxKind,
  ) -> Element<'_, 'src> {
    if kind.is_token() {
      Element::Token(TokenNode { document: self, id })
    } else {
      Element::Node(Node { document: self, id })
    }
  }

  /// Returns the number of nodes and tokens in the document.
  #[must_use]
  pub const fn element_count(&self) -> usize {
    self.elements.records.len()
  }

  /// Returns all syntax and validation diagnostics.
  #[must_use]
  pub fn diagnostics(&self) -> &[Diagnostic] {
    &self.diagnostics
  }

  /// Returns allocated backing bytes, excluding source text and this value.
  #[must_use]
  pub fn allocated_bytes(&self) -> usize {
    self.elements.records.allocated_bytes()
      + self.diagnostics.len() * size_of::<Diagnostic>()
  }

  /// Returns whether parsing and validation found no errors.
  #[must_use]
  pub fn is_valid(&self) -> bool {
    self
      .diagnostics
      .iter()
      .all(|diagnostic| diagnostic.severity() != Severity::Error)
  }

  #[inline]
  #[expect(clippy::expect_used, reason = "Only this document supplies the ID.")]
  fn raw(&self, id: ElementId) -> &RawElement {
    self
      .elements
      .get(RecordIndex::new(id.0 as usize))
      .expect("element identifier belongs to this document")
  }

  pub(crate) fn push_diagnostics(&mut self, diagnostics: Vec<Diagnostic>) {
    if diagnostics.is_empty() {
      return;
    }
    let mut combined =
      Vec::with_capacity(self.diagnostics.len() + diagnostics.len());
    combined.extend_from_slice(&self.diagnostics);
    combined.extend(diagnostics);
    self.diagnostics = combined.into_boxed_slice();
  }
}

impl fmt::Debug for Document<'_> {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter
      .debug_struct("Document")
      .field("source_len", &self.source.len())
      .field("elements", &self.elements.records.len())
      .field("diagnostics", &self.diagnostics.len())
      .finish()
  }
}

/// A node or token in a parsed document.
#[derive(Clone, Copy, Debug)]
pub enum Element<'doc, 'src> {
  /// A grammatical node.
  Node(Node<'doc, 'src>),
  /// A lexical token.
  Token(TokenNode<'doc, 'src>),
}

impl<'doc, 'src> Element<'doc, 'src> {
  /// Returns the element identifier.
  #[must_use]
  pub const fn id(self) -> ElementId {
    match self {
      Self::Node(node) => node.id,
      Self::Token(token) => token.id,
    }
  }

  /// Returns the element kind.
  #[must_use]
  pub fn kind(self) -> SyntaxKind {
    match self {
      Self::Node(node) => node.kind(),
      Self::Token(token) => token.kind(),
    }
  }

  /// Returns the element's byte range.
  #[must_use]
  pub fn range(self) -> TextRange {
    match self {
      Self::Node(node) => node.range(),
      Self::Token(token) => token.range(),
    }
  }

  /// Returns the original text covered by the element.
  #[must_use]
  pub fn text(self) -> &'src str {
    match self {
      Self::Node(node) => node.text(),
      Self::Token(token) => token.text(),
    }
  }

  /// Returns the parent node, or `None` for the root.
  #[must_use]
  pub fn parent(self) -> Option<Node<'doc, 'src>> {
    match self {
      Self::Node(node) => node.parent(),
      Self::Token(token) => Some(token.parent()),
    }
  }
}

/// A grammatical node in a parsed document.
#[derive(Clone, Copy)]
pub struct Node<'doc, 'src> {
  document: &'doc Document<'src>,
  id:       ElementId,
}

impl fmt::Debug for Node<'_, '_> {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter
      .debug_struct("Node")
      .field("id", &self.id)
      .field("kind", &self.kind())
      .field("range", &self.range())
      .finish()
  }
}

impl<'doc, 'src> Node<'doc, 'src> {
  /// Returns the node identifier.
  #[must_use]
  pub const fn id(self) -> ElementId {
    self.id
  }

  /// Returns the node kind.
  #[must_use]
  pub fn kind(self) -> SyntaxKind {
    self.document.raw(self.id).kind
  }

  /// Returns the node's byte range.
  #[must_use]
  pub fn range(self) -> TextRange {
    self.document.raw(self.id).range()
  }

  /// Returns the original text covered by the node.
  #[must_use]
  pub fn text(self) -> &'src str {
    let range = self.range();
    &self.document.source[range.start().as_usize()..range.end().as_usize()]
  }

  /// Returns the parent node, or `None` for the root.
  #[must_use]
  pub fn parent(self) -> Option<Self> {
    let parent = self.document.raw(self.id).parent();
    (parent != NONE).then_some(Self {
      document: self.document,
      id:       ElementId::new(parent),
    })
  }

  /// Iterates over immediate child nodes and tokens.
  #[must_use]
  pub fn children(self) -> Children<'doc, 'src> {
    let candidate = self.id.get().saturating_add(1);
    let next = self
      .document
      .elements
      .get(RecordIndex::new(candidate as usize))
      .filter(|element| element.parent() == self.id.get())
      .map_or(NONE, |_| candidate);
    Children {
      document: self.document,
      next,
    }
  }

  /// Iterates over immediate child nodes.
  pub fn child_nodes(self) -> impl Iterator<Item = Self> {
    self.children().filter_map(|element| {
      match element {
        Element::Node(node) => Some(node),
        Element::Token(_) => None,
      }
    })
  }

  /// Returns the first immediate child node with `kind`.
  #[must_use]
  pub fn child(self, kind: SyntaxKind) -> Option<Self> {
    self.child_nodes().find(|node| node.kind() == kind)
  }

  /// Returns the first immediate token with `kind`.
  #[must_use]
  pub fn token(self, kind: SyntaxKind) -> Option<TokenNode<'doc, 'src>> {
    self.children().find_map(|element| {
      match element {
        Element::Token(token) if token.kind() == kind => Some(token),
        Element::Node(_) | Element::Token(_) => None,
      }
    })
  }
}

/// A lexical token in a parsed document.
#[derive(Clone, Copy)]
pub struct TokenNode<'doc, 'src> {
  document: &'doc Document<'src>,
  id:       ElementId,
}

impl fmt::Debug for TokenNode<'_, '_> {
  fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    formatter
      .debug_struct("Token")
      .field("id", &self.id)
      .field("kind", &self.kind())
      .field("range", &self.range())
      .finish()
  }
}

impl<'doc, 'src> TokenNode<'doc, 'src> {
  /// Returns the token identifier.
  #[must_use]
  pub const fn id(self) -> ElementId {
    self.id
  }

  /// Returns the token kind.
  #[must_use]
  pub fn kind(self) -> SyntaxKind {
    self.document.raw(self.id).kind
  }

  /// Returns the token's byte range.
  #[must_use]
  pub fn range(self) -> TextRange {
    self.document.raw(self.id).range()
  }

  /// Returns the token's original source text.
  #[must_use]
  pub fn text(self) -> &'src str {
    let range = self.range();
    &self.document.source[range.start().as_usize()..range.end().as_usize()]
  }

  /// Returns the token's parent node.
  #[must_use]
  pub fn parent(self) -> Node<'doc, 'src> {
    Node {
      document: self.document,
      id:       ElementId::new(self.document.raw(self.id).parent()),
    }
  }
}

/// An iterator over the immediate children of a syntax node.
#[derive(Clone, Debug)]
pub struct Children<'doc, 'src> {
  document: &'doc Document<'src>,
  next:     u32,
}

impl<'doc, 'src> Iterator for Children<'doc, 'src> {
  type Item = Element<'doc, 'src>;

  #[inline]
  fn next(&mut self) -> Option<Self::Item> {
    if self.next == NONE {
      return None;
    }
    let id = ElementId::new(self.next);
    let raw = self.document.raw(id);
    self.next = raw.next_sibling();
    Some(self.document.element_view(id, raw.kind))
  }
}

impl FusedIterator for Children<'_, '_> {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
enum EventTag {
  Start,
  Token,
  Finish,
}

#[derive(Clone, Copy, Debug)]
pub struct Event {
  tag:  EventTag,
  kind: SyntaxKind,
  data: [u8; 8],
}

const _: () = assert!(size_of::<Event>() == 10);

impl Event {
  pub(crate) const fn start() -> Self {
    Self {
      tag:  EventTag::Start,
      kind: SyntaxKind::Eof,
      data: [u8::MAX; 8],
    }
  }

  pub(crate) const fn token(token: Token) -> Self {
    Self {
      tag:  EventTag::Token,
      kind: token.kind(),
      data: encode_range(token.range()),
    }
  }

  pub(crate) const fn finish() -> Self {
    Self {
      tag:  EventTag::Finish,
      kind: SyntaxKind::Eof,
      data: [0; 8],
    }
  }

  fn start_kind(self) -> Option<SyntaxKind> {
    (self.tag == EventTag::Start && self.kind != SyntaxKind::Eof)
      .then_some(self.kind)
  }

  pub(crate) fn set_start_kind(&mut self, kind: SyntaxKind) {
    assert!(
      self.tag == EventTag::Start,
      "marker did not point to a start event"
    );
    self.kind = kind;
  }

  fn take_start_kind(&mut self) -> Option<SyntaxKind> {
    let kind = self.start_kind()?;
    self.kind = SyntaxKind::Eof;
    Some(kind)
  }

  fn forward_parent(self) -> Option<usize> {
    if self.tag != EventTag::Start {
      return None;
    }
    let [a, b, c, d, ..] = self.data;
    let value = u32::from_le_bytes([a, b, c, d]);
    (value != u32::MAX).then_some(value as usize)
  }

  #[expect(
    clippy::expect_used,
    reason = "A forward link must fit in the compact event representation."
  )]
  pub(crate) fn set_forward_parent(&mut self, distance: usize) {
    assert!(
      self.tag == EventTag::Start,
      "marker did not point to a start event"
    );
    let distance =
      u32::try_from(distance).expect("forward parent distance fits in a u32");
    self.data[..4].copy_from_slice(&distance.to_le_bytes());
  }
}

#[derive(Default)]
pub struct EventBuffer {
  records: Slots<Event>,
  frames:  Vec<Frame>,
  kinds:   Vec<SyntaxKind>,
}

impl EventBuffer {
  pub(crate) fn push(&mut self, event: Event) -> SlotId {
    self.records.push(event)
  }

  pub(crate) fn get_mut(&mut self, slot: SlotId) -> &mut Event {
    self.records.get_mut(slot)
  }

  pub(crate) fn reset(&mut self) {
    self.records.reset();
    self.frames.clear();
    self.kinds.clear();
  }

  pub(crate) fn trim(&mut self) {
    self.records.trim();
    self.frames = Vec::new();
    self.kinds = Vec::new();
  }

  pub(crate) fn set_retention_limit(&mut self, bytes: usize) {
    self.records.set_retention_limit(bytes);
  }

  pub(crate) fn allocated_bytes(&self) -> usize {
    self.records.allocated_bytes()
      + self.frames.capacity() * size_of::<Frame>()
      + self.kinds.capacity() * size_of::<SyntaxKind>()
  }
}

#[derive(Clone, Copy, Debug)]
struct Frame {
  element:    u32,
  last_child: u32,
}

pub fn build_tree(
  events: &mut EventBuffer,
) -> Result<ElementStore, InputError> {
  let mut builder = TreeBuilder::new(
    &mut events.records,
    mem::take(&mut events.frames),
    mem::take(&mut events.kinds),
  );
  let result = builder.build();
  builder.frames.clear();
  builder.forward_kinds.clear();
  events.frames = builder.frames;
  events.kinds = builder.forward_kinds;
  result.map(|()| builder.elements.finish())
}

struct TreeBuilder<'scratch> {
  records:       &'scratch mut Slots<Event>,
  frames:        Vec<Frame>,
  forward_kinds: Vec<SyntaxKind>,
  elements:      ElementBuilder,
  position:      TextSize,
}

impl<'scratch> TreeBuilder<'scratch> {
  const fn new(
    records: &'scratch mut Slots<Event>,
    frames: Vec<Frame>,
    forward_kinds: Vec<SyntaxKind>,
  ) -> Self {
    Self {
      records,
      frames,
      forward_kinds,
      elements: ElementBuilder::new(),
      position: TextSize::new(0),
    }
  }

  fn build(&mut self) -> Result<(), InputError> {
    for index in 0..self.records.len() {
      let index = RecordIndex::new(index);
      let event = *self.records.get_index(index);
      match event.tag {
        EventTag::Start if event.start_kind().is_none() => {},
        EventTag::Start => self.start_chain(Slots::<Event>::slot(index))?,
        EventTag::Token => {
          self.push_token(Token::new(event.kind, decode_range(event.data)))?;
        },
        EventTag::Finish => self.finish_node(),
      }
      self.records.release_through(index);
    }
    debug_assert!(self.frames.is_empty());
    Ok(())
  }

  fn start_chain(&mut self, mut cursor: SlotId) -> Result<(), InputError> {
    loop {
      let event = self.records.get_mut(cursor);
      if event.tag != EventTag::Start {
        break;
      }
      if let Some(kind) = event.take_start_kind() {
        self.forward_kinds.push(kind);
      }
      let Some(distance) = event.forward_parent() else {
        break;
      };
      cursor = cursor.advance(distance);
    }
    while let Some(kind) = self.forward_kinds.pop() {
      self.start_node(kind)?;
    }
    Ok(())
  }

  fn start_node(&mut self, kind: SyntaxKind) -> Result<(), InputError> {
    let id = self.elements.next_id()?;
    let parent = self.frames.last().map_or(NONE, |frame| frame.element);
    self.elements.push(RawElement::new(
      kind,
      TextRange::new(self.position, self.position),
      parent,
    ));
    self.link_child(id, self.position);
    self.frames.push(Frame {
      element:    id,
      last_child: NONE,
    });
    Ok(())
  }

  fn push_token(&mut self, token: Token) -> Result<(), InputError> {
    let id = self.elements.next_id()?;
    let parent = self.frames.last().map_or(NONE, |frame| frame.element);
    self
      .elements
      .push(RawElement::new(token.kind(), token.range(), parent));
    self.link_child(id, token.range().start());
    self.position = token.range().end();
    Ok(())
  }

  #[expect(
    clippy::expect_used,
    reason = "Each finish event has a matching start event."
  )]
  fn finish_node(&mut self) {
    let frame = self
      .frames
      .pop()
      .expect("parser emitted an unmatched finish event");
    let element = self
      .elements
      .get_mut(RecordIndex::new(frame.element as usize));
    element.set_range(TextRange::new(element.range().start(), self.position));
  }

  fn link_child(&mut self, child: u32, child_start: TextSize) {
    let Some(parent) = self.frames.last_mut() else {
      return;
    };
    if parent.last_child == NONE {
      let parent_element = self
        .elements
        .get_mut(RecordIndex::new(parent.element as usize));
      parent_element
        .set_range(TextRange::new(child_start, parent_element.range().end()));
    } else {
      self
        .elements
        .get_mut(RecordIndex::new(parent.last_child as usize))
        .set_next_sibling(child);
    }
    parent.last_child = child;
  }
}
