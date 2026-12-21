//! Storage boundaries, adversarial syntax, and workspace ownership regressions.

#![expect(
  clippy::expect_used,
  reason = "Generated fixtures and their document-local IDs must be \
            representable."
)]

use std::fmt::Write;

use nixon::{
  DiagnosticKind,
  Document,
  Element,
  ElementId,
  MAX_NESTING_DEPTH,
  Node,
  ParserWorkspace,
  SyntaxKind,
  parse,
  parse_syntax,
  tokenize,
};

fn id(index: usize) -> ElementId {
  ElementId::new(u32::try_from(index).expect("fixture element index fits u32"))
}

fn assert_tree(document: &Document<'_>) {
  assert_eq!(document.root().text(), document.source());
  assert_eq!(document.root().parent().map(Node::id), None);
  let mut stack = vec![Element::Node(document.root())];
  let mut tokens =
    tokenize(document.source()).filter(|token| token.kind() != SyntaxKind::Eof);
  let mut next_id = 0;
  let mut text_end = 0;
  while let Some(element) = stack.pop() {
    assert_eq!(element.id(), id(next_id));
    let lookup = document
      .element(id(next_id))
      .expect("visited element exists");
    assert_eq!(lookup.kind(), element.kind());
    assert_eq!(lookup.range(), element.range());
    assert_eq!(lookup.text(), element.text());
    assert_eq!(
      lookup.parent().map(Node::id),
      element.parent().map(Node::id)
    );
    let range = element.range();
    assert_eq!(
      element.text(),
      &document.source()[range.start().as_usize()..range.end().as_usize()]
    );
    next_id += 1;
    match element {
      Element::Node(node) => {
        let start = stack.len();
        for child in node.children() {
          assert_eq!(child.parent().map(Node::id), Some(node.id()));
          assert!(child.range().start() >= range.start());
          assert!(child.range().end() <= range.end());
          stack.push(child);
        }
        stack[start..].reverse();
      },
      Element::Token(token) => {
        let expected = tokens.next().expect("tree token has a lexical token");
        assert_eq!(token.kind(), expected.kind());
        assert_eq!(token.range(), expected.range());
        assert_eq!(token.range().start().as_usize(), text_end);
        text_end = token.range().end().as_usize();
      },
    }
  }
  assert_eq!(next_id, document.element_count());
  assert_eq!(text_end, document.source().len());
  assert_eq!(tokens.next(), None);
  assert!(document.element(id(next_id)).is_none());
}

fn assert_same_document(actual: &Document<'_>, expected: &Document<'_>) {
  assert_eq!(actual.source(), expected.source());
  assert_eq!(actual.diagnostics(), expected.diagnostics());
  assert_eq!(actual.element_count(), expected.element_count());
  for index in 0..actual.element_count() {
    let left = actual.element(id(index)).expect("actual element exists");
    let right = expected
      .element(id(index))
      .expect("expected element exists");
    assert_eq!(left.kind(), right.kind());
    assert_eq!(left.range(), right.range());
    assert_eq!(left.parent().map(Node::id), right.parent().map(Node::id));
  }
}

#[test]
fn exact_tree_lookup_and_traversal_across_storage_boundaries() {
  const FIXED_LIST_ELEMENTS: usize = 3;
  const ELEMENTS_PER_ITEM: usize = 3;
  // Cover initial slab sizes, growth boundaries, and later pages.
  const STORAGE_CHECKPOINTS: [usize; 6] = [64, 512, 576, 4096, 8192, 12_288];
  for storage_checkpoint in STORAGE_CHECKPOINTS {
    for element_count in storage_checkpoint - 2..=storage_checkpoint + 2 {
      let list_item_count =
        (element_count - FIXED_LIST_ELEMENTS) / ELEMENTS_PER_ITEM;
      // Separate leading/trailing trivia supplies the remaining one or two.
      let trivia_token_count =
        (element_count - FIXED_LIST_ELEMENTS) % ELEMENTS_PER_ITEM;
      let mut source = String::new();
      if trivia_token_count > 0 {
        source.push(' ');
      }
      source.push('[');
      for index in 0..list_item_count {
        if index > 0 {
          source.push(' ');
        }
        source.push('0');
      }
      source.push(']');
      if trivia_token_count > 1 {
        source.push(' ');
      }
      let document =
        parse(&source).expect("boundary list fits compact offsets");
      assert!(document.is_valid(), "{:?}", document.diagnostics());
      assert_eq!(document.element_count(), element_count);
      assert_tree(&document);
    }
  }
}

#[test]
fn nested_interpolations_preserve_tokens_and_recover_after_depth_overflow() {
  const MAX_VALID_TEST_DEPTH: usize = 64;
  let mut workspace = ParserWorkspace::default();
  // Each interpolation adds two lexer modes; depths 3-5 straddle inline
  // storage.
  for depth in [
    3,
    4,
    5,
    31,
    MAX_VALID_TEST_DEPTH,
    usize::from(MAX_NESTING_DEPTH) * 2,
  ] {
    let source = "\"${".repeat(depth) + "0" + &"}\"".repeat(depth);
    let document = workspace.parse(&source).expect("nested string is small");
    if depth <= MAX_VALID_TEST_DEPTH {
      assert!(document.is_valid(), "{:?}", document.diagnostics());
    } else {
      assert!(!document.is_valid());
      assert!(document.diagnostics().iter().any(|diagnostic| {
        diagnostic.kind() == DiagnosticKind::NestingLimit
      }));
    }
    assert_tree(&document);
    let recovery_source = String::from(r#""after ${1}""#);
    let recovery_document = workspace
      .parse(&recovery_source)
      .expect("recovery fixture is small");
    assert!(
      recovery_document.is_valid(),
      "{:?}",
      recovery_document.diagnostics()
    );
    assert_tree(&recovery_document);
    assert_tree(&document);
  }
}

#[test]
fn multimegabyte_common_prefix_siblings_keep_name_and_conflict_semantics() {
  const PREFIX_REPETITIONS: usize = 20;
  const SIBLING_COUNT: usize = 8192;
  const INSERTION_STRIDE: usize = 2053;
  let prefix = "common_prefix_".repeat(PREFIX_REPETITIONS);
  let mut source = String::from("{shared.branch.${\"dynamic\"} = 0;");
  for insertion_order in 0..SIBLING_COUNT {
    // An odd stride permutes a power-of-two population without a dependency.
    let sibling_index = insertion_order * INSERTION_STRIDE % SIBLING_COUNT;
    match sibling_index % 3 {
      0 => {
        write!(
          source,
          "shared.branch.\"{prefix}{sibling_index:05}\\t\" = 0;"
        )
      },
      1 => write!(source, "shared.branch.\"{prefix}{sibling_index:05}é\" = 0;"),
      _ => write!(source, "shared.branch.{prefix}{sibling_index:05} = 0;"),
    }
    .expect("writing generated names to String");
  }
  source.push_str("shared.branch.${\"dynamic\"} = 1;}");
  assert!(source.len() > 2 * 1024 * 1024);
  {
    let document = parse(&source).expect("multiMB set fits compact offsets");
    assert!(document.is_valid(), "{:?}", document.diagnostics());
    assert_tree(&document);
  }

  source.pop();
  let duplicate_tab = format!("shared.branch.\"{prefix}00000\t\"");
  let duplicate_unicode = format!("shared.branch.\"{prefix}00001\\é\"");
  let scalar_then_child = format!("shared.branch.{prefix}00002.child");
  let child_then_scalar = "shared.branch.fresh";
  write!(
    source,
    "{duplicate_tab} = 1;{duplicate_unicode} = 1;{scalar_then_child} = \
     1;{child_then_scalar}.child = 0;{child_then_scalar} = 1;}}"
  )
  .expect("writing conflicting paths to String");
  let document = parse(&source).expect("conflicting set fits compact offsets");
  let diagnostics: Vec<_> = document
    .diagnostics()
    .iter()
    .map(|diagnostic| {
      let range = diagnostic.range();
      (
        diagnostic.kind(),
        source[range.start().as_usize()..range.end().as_usize()].trim(),
      )
    })
    .collect();
  assert_eq!(diagnostics, [
    (DiagnosticKind::DuplicateAttribute, duplicate_tab.as_str()),
    (
      DiagnosticKind::DuplicateAttribute,
      duplicate_unicode.as_str()
    ),
    (
      DiagnosticKind::ConflictingAttribute,
      scalar_then_child.as_str()
    ),
    (DiagnosticKind::ConflictingAttribute, child_then_scalar),
  ]);
  assert_tree(&document);
}

#[test]
fn workspace_reuse_is_independent_of_source_lifetimes_and_retention() {
  const PARSES_PER_LIMIT: usize = 8;
  let retained_sources = [
    String::from(r#"{ "retained\tname" = 1; other = 2; }"#),
    format!("[{}]", "{ value = \"kept ${0}\"; } ".repeat(2048)),
    String::from("{ broken = [ 1 2; } trailing"),
  ];
  let mut workspace = ParserWorkspace::default();
  let retained_documents: Vec<_> = retained_sources
    .iter()
    .map(|source| workspace.parse(source).expect("retained fixture fits"))
    .collect();
  for retention_limit in [64 * 1024, 0, 1024, 256 * 1024] {
    workspace.set_retention_limit(retention_limit);
    assert!(workspace.retained_bytes() <= retention_limit);
    for parse_index in 0..PARSES_PER_LIMIT {
      {
        let attribute_name = format!(
          "unique_{retention_limit}_{parse_index}_{}",
          "long_".repeat(80)
        );
        let temporary_source = match parse_index % 4 {
          0 => {
            format!(
              r#"{{ "{attribute_name}\t" = 0; "{attribute_name}\t" = 1; }}"#
            )
          },
          1 => String::from("0"),
          2 => format!("let {attribute_name} = [ {}; in", "0 ".repeat(3000)),
          _ => {
            format!("let {attribute_name} = {parse_index}; in {attribute_name}")
          },
        };
        let standalone_document =
          parse(&temporary_source).expect("standalone fixture fits");
        let workspace_document = workspace
          .parse(&temporary_source)
          .expect("workspace fixture fits");
        assert_same_document(&workspace_document, &standalone_document);
        assert_tree(&workspace_document);
        assert!(workspace.retained_bytes() <= retention_limit);
      }
      // The previous source allocation is gone before the next parse.
      if parse_index % 2 == 0 {
        workspace.trim();
        assert_eq!(workspace.retained_bytes(), 0);
      }
    }
    for document in &retained_documents {
      let expected = parse(document.source()).expect("live fixture still fits");
      assert_same_document(document, &expected);
      assert_tree(document);
    }
  }
  workspace.trim();
  assert_eq!(workspace.retained_bytes(), 0);
  drop(workspace);
  for document in &retained_documents {
    assert_tree(document);
  }
}

#[test]
fn forward_parent_chains_preserve_left_association_across_slabs() {
  const CHAIN_LENGTH: usize = 5000;
  for (expression_kind, first_operand, continuation, right_operand_text) in [
    (SyntaxKind::Apply, "f", " x", "x"),
    (SyntaxKind::BinaryOperation, "0", " + 1", "1"),
  ] {
    let source = first_operand.to_owned() + &continuation.repeat(CHAIN_LENGTH);
    let document = parse_syntax(&source).expect("flat forward-parent fixture");
    assert!(document.is_valid(), "{:?}", document.diagnostics());
    assert_tree(&document);
    let mut expression =
      document.root().child_nodes().next().expect("expression");
    for remaining_links in (0..CHAIN_LENGTH).rev() {
      assert_eq!(expression.kind(), expression_kind);
      let mut children = expression.child_nodes();
      let left_operand = children.next().expect("left operand");
      let right_operand = children.next().expect("right operand");
      assert_eq!(children.next().map(Node::id), None);
      assert_eq!(right_operand.kind(), SyntaxKind::Literal);
      assert_eq!(right_operand.text().trim(), right_operand_text);
      if remaining_links == 0 {
        assert_eq!(left_operand.kind(), SyntaxKind::Literal);
        assert_eq!(left_operand.text().trim(), first_operand);
      } else {
        expression = left_operand;
      }
    }
  }
}
