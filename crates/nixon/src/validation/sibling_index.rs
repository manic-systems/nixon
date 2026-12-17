use core::cmp::Ordering;

use super::StaticName;
use crate::allocator::{
  SlotId,
  Slots,
};

const NO_PATH: u32 = u32::MAX;

#[derive(Clone, Copy)]
struct ChildLinks {
  inline:   [u32; 2],
  overflow: u32,
}

impl ChildLinks {
  const fn new() -> Self {
    Self {
      inline:   [NO_PATH; 2],
      overflow: NO_PATH,
    }
  }

  const fn is_empty(self) -> bool {
    // Inline slots fill in order before any overflow nodes are inserted.
    self.inline[0] == NO_PATH
  }
}

pub(super) struct PathNode {
  name:                StaticName,
  left:                u32,
  right:               u32,
  children:            ChildLinks,
  height:              u8,
  pub(super) terminal: bool,
}

impl PathNode {
  pub(super) const fn new(name: StaticName) -> Self {
    Self {
      name,
      left: NO_PATH,
      right: NO_PATH,
      children: ChildLinks::new(),
      height: 1,
      terminal: false,
    }
  }

  pub(super) const fn has_children(&self) -> bool {
    !self.children.is_empty()
  }
}

struct InsertResult {
  subtree_root:     u32,
  entry:            u32,
  height_increased: bool,
}

struct BalanceResult {
  subtree_root:     u32,
  height_increased: bool,
}

pub(super) struct SiblingIndex<'a> {
  nodes:   &'a mut Slots<PathNode>,
  source:  &'a str,
  decoded: &'a [u8],
}

impl<'a> SiblingIndex<'a> {
  pub(super) const fn new(
    nodes: &'a mut Slots<PathNode>,
    source: &'a str,
    decoded: &'a [u8],
  ) -> Self {
    Self {
      nodes,
      source,
      decoded,
    }
  }

  pub(super) fn node(&self, id: SlotId) -> &PathNode {
    self.nodes.get(id)
  }

  pub(super) fn node_mut(&mut self, id: SlotId) -> &mut PathNode {
    self.nodes.get_mut(id)
  }

  pub(super) fn get_or_insert(
    &mut self,
    parent: SlotId,
    name: StaticName,
  ) -> SlotId {
    let key = name.bytes(self.source, self.decoded);
    let children = self.nodes.get(parent).children;
    for (slot, child) in children.inline.into_iter().enumerate() {
      if child == NO_PATH {
        let child = self.allocate(name);
        self.nodes.get_mut(parent).children.inline[slot] = child;
        return SlotId::new(child as usize);
      }
      let existing = self.nodes.get(SlotId::new(child as usize)).name;
      if name.fingerprint == existing.fingerprint
        && key == existing.bytes(self.source, self.decoded)
      {
        return SlotId::new(child as usize);
      }
    }
    let inserted = self.insert(children.overflow, name, key);
    self.nodes.get_mut(parent).children.overflow = inserted.subtree_root;
    SlotId::new(inserted.entry as usize)
  }

  #[expect(
    clippy::expect_used,
    reason = "Physical path slots fit within the compact tree's limits."
  )]
  fn allocate(&mut self, name: StaticName) -> u32 {
    u32::try_from(self.nodes.push(PathNode::new(name)).get())
      .expect("path slot fits in u32")
  }

  fn insert(
    &mut self,
    root: u32,
    name: StaticName,
    key: &[u8],
  ) -> InsertResult {
    if root == NO_PATH {
      let child = self.allocate(name);
      return InsertResult {
        subtree_root:     child,
        entry:            child,
        height_increased: true,
      };
    }
    let node = self.nodes.get(SlotId::new(root as usize));
    let order = name
      .fingerprint
      .cmp(&node.name.fingerprint)
      .then_with(|| key.cmp(node.name.bytes(self.source, self.decoded)));
    let inserted = match order {
      Ordering::Equal => {
        return InsertResult {
          subtree_root:     root,
          entry:            root,
          height_increased: false,
        };
      },
      Ordering::Less => {
        let inserted = self.insert(node.left, name, key);
        self.nodes.get_mut(SlotId::new(root as usize)).left =
          inserted.subtree_root;
        inserted
      },
      Ordering::Greater => {
        let inserted = self.insert(node.right, name, key);
        self.nodes.get_mut(SlotId::new(root as usize)).right =
          inserted.subtree_root;
        inserted
      },
    };
    if !inserted.height_increased {
      return InsertResult {
        subtree_root: root,
        ..inserted
      };
    }
    let balanced = self.balance(root);
    InsertResult {
      subtree_root:     balanced.subtree_root,
      entry:            inserted.entry,
      height_increased: balanced.height_increased,
    }
  }

  fn height(&self, node: u32) -> u8 {
    if node == NO_PATH {
      0
    } else {
      self.nodes.get(SlotId::new(node as usize)).height
    }
  }

  fn update_height(&mut self, root: u32) {
    let node = self.nodes.get(SlotId::new(root as usize));
    let height = 1 + self.height(node.left).max(self.height(node.right));
    self.nodes.get_mut(SlotId::new(root as usize)).height = height;
  }

  fn balance(&mut self, root: u32) -> BalanceResult {
    let node = self.nodes.get(SlotId::new(root as usize));
    let (left, right) = (node.left, node.right);
    let left_height = self.height(left);
    let right_height = self.height(right);
    let height = 1 + left_height.max(right_height);
    let height_increased = height > node.height;
    self.nodes.get_mut(SlotId::new(root as usize)).height = height;
    if left_height > right_height + 1 {
      let child = self.nodes.get(SlotId::new(left as usize));
      if self.height(child.right) > self.height(child.left) {
        let left = self.rotate_left(left);
        self.nodes.get_mut(SlotId::new(root as usize)).left = left;
      }
      BalanceResult {
        subtree_root:     self.rotate_right(root),
        height_increased: false,
      }
    } else if right_height > left_height + 1 {
      let child = self.nodes.get(SlotId::new(right as usize));
      if self.height(child.left) > self.height(child.right) {
        let right = self.rotate_right(right);
        self.nodes.get_mut(SlotId::new(root as usize)).right = right;
      }
      BalanceResult {
        subtree_root:     self.rotate_left(root),
        height_increased: false,
      }
    } else {
      BalanceResult {
        subtree_root: root,
        height_increased,
      }
    }
  }

  fn rotate_left(&mut self, root: u32) -> u32 {
    let right = self.nodes.get(SlotId::new(root as usize)).right;
    let middle = self.nodes.get(SlotId::new(right as usize)).left;
    self.nodes.get_mut(SlotId::new(root as usize)).right = middle;
    self.nodes.get_mut(SlotId::new(right as usize)).left = root;
    self.update_height(root);
    self.update_height(right);
    right
  }

  fn rotate_right(&mut self, root: u32) -> u32 {
    let left = self.nodes.get(SlotId::new(root as usize)).left;
    let middle = self.nodes.get(SlotId::new(left as usize)).right;
    self.nodes.get_mut(SlotId::new(root as usize)).left = middle;
    self.nodes.get_mut(SlotId::new(left as usize)).right = root;
    self.update_height(root);
    self.update_height(left);
    left
  }
}

#[cfg(test)]
mod tests {
  use super::{
    super::StaticName,
    PathNode,
    SiblingIndex,
  };
  use crate::{
    TextRange,
    TextSize,
    allocator::{
      SlotId,
      Slots,
    },
  };

  #[test]
  fn inline_children_and_all_avl_rotations_preserve_identity() {
    assert_eq!(size_of::<PathNode>(), 40);
    for insertion_order in [[0, 1, 2], [2, 1, 0], [2, 0, 1], [0, 2, 1]] {
      let names = [0, 1, 2, 3, 4].map(|start| {
        StaticName::source(
          TextRange::new(TextSize::new(start), TextSize::new(start + 1)),
          &"abcde"[start as usize..=start as usize],
        )
      });
      let [
        first_inline_name,
        second_inline_name,
        first_overflow_name,
        second_overflow_name,
        third_overflow_name,
      ] = names;
      let overflow_names = [
        first_overflow_name,
        second_overflow_name,
        third_overflow_name,
      ];
      let mut nodes = Slots::default();
      let root = nodes.push(PathNode::new(first_inline_name));
      let mut index = SiblingIndex::new(&mut nodes, "abcde", &[]);
      let first_inline_handle = index.get_or_insert(root, first_inline_name);
      let second_inline_handle = index.get_or_insert(root, second_inline_name);
      let overflow_handles = insertion_order
        .map(|position| index.get_or_insert(root, overflow_names[position]));
      let children = index.nodes.get(root).children;
      assert_eq!(children.inline.map(|id| SlotId::new(id as usize)), [
        first_inline_handle,
        second_inline_handle
      ]);
      assert_eq!(index.height(children.overflow), 2);
      for (position, handle) in
        insertion_order.into_iter().zip(overflow_handles)
      {
        assert_eq!(index.get_or_insert(root, overflow_names[position]), handle);
      }
      assert_eq!(
        index.get_or_insert(root, first_inline_name),
        first_inline_handle
      );
      assert_eq!(
        index.get_or_insert(root, second_inline_name),
        second_inline_handle
      );
      assert_eq!(index.nodes.len(), names.len() + 1);
    }
  }
}
