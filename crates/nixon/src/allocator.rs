use alloc::{
  boxed::Box,
  vec::Vec,
};
use core::mem;

const FIRST_LEN: usize = 64;
const SECOND_LEN: usize = 512;
const MAX_SHIFT: u32 = 12;
const MAX_LEN: usize = 1 << MAX_SHIFT;
const LARGE_START: usize = MAX_LEN;
const LARGE_CHUNK: usize = 3;

/// A logical position in an append-only record stream.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct RecordIndex(usize);

impl RecordIndex {
  pub(crate) const fn new(index: usize) -> Self {
    Self(index)
  }

  pub(crate) const fn get(self) -> usize {
    self.0
  }
}

/// A physical slab-and-offset handle, independent of logical stream positions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct SlotId(usize);

impl SlotId {
  pub(crate) const fn new(slot: usize) -> Self {
    Self(slot)
  }

  pub(crate) const fn get(self) -> usize {
    self.0
  }

  pub(crate) const fn advance(self, distance: usize) -> Self {
    Self(self.0 + distance)
  }

  pub(crate) const fn offset_from(self, earlier: Self) -> usize {
    self.0 - earlier.0
  }
}

/// Typed, indexed allocations with geometric slabs and bounded scratch reuse.
#[derive(Debug)]
pub struct Region<T> {
  chunks:          Vec<Vec<T>>,
  current:         Vec<T>,
  spare:           Vec<Vec<T>>,
  len:             usize,
  slab_end:        usize,
  release_end:     usize,
  released:        usize,
  retention_limit: usize,
}

impl<T> Region<T> {
  pub(crate) const fn new() -> Self {
    Self {
      chunks:          Vec::new(),
      current:         Vec::new(),
      spare:           Vec::new(),
      len:             0,
      slab_end:        0,
      release_end:     FIRST_LEN,
      released:        0,
      retention_limit: 64 * 1024,
    }
  }

  pub(crate) const fn len(&self) -> usize {
    self.len
  }

  pub(crate) fn set_retention_limit(&mut self, bytes: usize) {
    self.retention_limit = bytes;
    if self.allocated_bytes() > bytes {
      self.spare.clear();
    }
  }

  pub(crate) fn push(&mut self, value: T) -> RecordIndex {
    if self.len == self.slab_end {
      self.grow();
    }
    let index = self.len;
    self.current.push(value);
    self.len += 1;
    RecordIndex::new(index)
  }

  #[cold]
  fn grow(&mut self) {
    if self.slab_end != 0 {
      self.chunks.push(mem::take(&mut self.current));
    }
    let capacity = slab_capacity(self.chunks.len());
    let storage = self
      .spare
      .iter()
      .position(|slab| slab.capacity() == capacity)
      .map_or_else(
        || Vec::with_capacity(capacity),
        |i| self.spare.swap_remove(i),
      );
    self.current = storage;
    self.slab_end += capacity;
  }

  #[inline]
  pub(crate) fn get(&self, index: RecordIndex) -> &T {
    let (chunk, offset) = location(index.get());
    &self.slab(chunk)[offset]
  }

  #[inline]
  pub(crate) fn get_mut(&mut self, index: RecordIndex) -> &mut T {
    let (chunk, offset) = location(index.get());
    &mut self.slab_mut(chunk)[offset]
  }

  #[inline]
  fn slab(&self, chunk: usize) -> &[T] {
    if chunk == self.chunks.len() {
      &self.current
    } else {
      &self.chunks[chunk]
    }
  }

  #[inline]
  fn slab_mut(&mut self, chunk: usize) -> &mut [T] {
    if chunk == self.chunks.len() {
      &mut self.current
    } else {
      &mut self.chunks[chunk]
    }
  }

  /// Consumed slabs cannot be read again; forward references stay live.
  pub(crate) fn release_through(&mut self, index: RecordIndex) {
    if index.get() + 1 == self.release_end {
      let storage = if self.released == self.chunks.len() {
        mem::take(&mut self.current)
      } else {
        mem::take(&mut self.chunks[self.released])
      };
      self.released += 1;
      self.release_end += slab_capacity(self.released);
      self.recycle(storage);
    }
  }

  fn recycle(&mut self, mut storage: Vec<T>) {
    storage.clear();
    let retained = self.spare.iter().map(Vec::capacity).sum::<usize>();
    if (retained + storage.capacity()) * size_of::<T>() <= self.retention_limit
    {
      self.spare.push(storage);
    }
  }

  pub(crate) fn reset(&mut self) {
    for index in 0..self.chunks.len() {
      let storage = mem::take(&mut self.chunks[index]);
      if storage.capacity() != 0 {
        self.recycle(storage);
      }
    }
    let current = mem::take(&mut self.current);
    if current.capacity() != 0 {
      self.recycle(current);
    }
    self.chunks.clear();
    self.len = 0;
    self.slab_end = 0;
    self.release_end = FIRST_LEN;
    self.released = 0;
  }

  pub(crate) fn trim(&mut self) {
    assert_eq!(self.len, 0, "only an idle region can be trimmed");
    self.chunks = Vec::new();
    self.current = Vec::new();
    self.spare = Vec::new();
  }

  pub(crate) fn allocated_bytes(&self) -> usize {
    (self.chunks.capacity() + self.spare.capacity()) * size_of::<Vec<T>>()
      + self.current.capacity() * size_of::<T>()
      + self
        .chunks
        .iter()
        .chain(&self.spare)
        .map(|slab| slab.capacity() * size_of::<T>())
        .sum::<usize>()
  }

  pub(crate) fn freeze(mut self) -> Slabs<T> {
    debug_assert_eq!(self.released, 0);
    self.current.shrink_to_fit();
    if !self.current.is_empty() {
      self.chunks.push(self.current);
    }
    let chunks = if self.chunks.len() <= 1 {
      self.chunks.into_iter().map(Vec::into_boxed_slice).collect()
    } else {
      pack_slabs(self.chunks, self.len)
    };
    Slabs {
      len: self.len,
      chunks,
    }
  }
}

impl<T> Default for Region<T> {
  fn default() -> Self {
    Self::new()
  }
}

/// Immutable document storage excludes scratch caches and growth metadata.
pub struct Slabs<T> {
  chunks: Box<[Box<[T]>]>,
  len:    usize,
}

impl<T> Slabs<T> {
  pub(crate) const fn len(&self) -> usize {
    self.len
  }

  #[inline]
  pub(crate) fn get(&self, index: RecordIndex) -> Option<&T> {
    let index = index.get();
    if index >= self.len {
      return None;
    }
    self
      .chunks
      .get(index >> MAX_SHIFT)?
      .get(index & (MAX_LEN - 1))
  }

  pub(crate) fn allocated_bytes(&self) -> usize {
    self.len * size_of::<T>() + self.chunks.len() * size_of::<Box<[T]>>()
  }
}

// Only the adaptive first page needs coalescing. Later slabs already match
// immutable tree addressing and transfer ownership without copying records.
#[inline(never)]
fn pack_slabs<T>(chunks: Vec<Vec<T>>, len: usize) -> Box<[Box<[T]>]> {
  let mut chunks = chunks.into_iter();
  let mut head = Vec::with_capacity(len.min(MAX_LEN));
  for chunk in chunks.by_ref().take(LARGE_CHUNK) {
    head.extend(chunk);
  }
  let mut packed = Vec::with_capacity(len.div_ceil(MAX_LEN));
  packed.push(head.into_boxed_slice());
  packed.extend(chunks.map(Vec::into_boxed_slice));
  packed.into_boxed_slice()
}

/// Internal handles encode slab and offset directly, avoiding growth-policy
/// decoding during event patching and trie traversal.
pub struct Slots<T>(Region<T>);

impl<T> Slots<T> {
  pub(crate) const fn len(&self) -> usize {
    self.0.len()
  }

  pub(crate) fn push(&mut self, value: T) -> SlotId {
    self.0.push(value);
    SlotId::new((self.0.chunks.len() << MAX_SHIFT) | (self.0.current.len() - 1))
  }

  pub(crate) const fn slot(index: RecordIndex) -> SlotId {
    let (chunk, offset) = location(index.get());
    SlotId::new((chunk << MAX_SHIFT) | offset)
  }

  pub(crate) fn get_index(&self, index: RecordIndex) -> &T {
    self.0.get(index)
  }

  pub(crate) fn release_through(&mut self, index: RecordIndex) {
    self.0.release_through(index);
  }

  pub(crate) fn set_retention_limit(&mut self, bytes: usize) {
    self.0.set_retention_limit(bytes);
  }

  #[inline(never)]
  pub(crate) fn get(&self, slot: SlotId) -> &T {
    &self.0.slab(slot.get() >> MAX_SHIFT)[slot.get() & (MAX_LEN - 1)]
  }

  #[inline(never)]
  pub(crate) fn get_mut(&mut self, slot: SlotId) -> &mut T {
    &mut self.0.slab_mut(slot.get() >> MAX_SHIFT)[slot.get() & (MAX_LEN - 1)]
  }

  pub(crate) fn reset(&mut self) {
    self.0.reset();
  }

  pub(crate) fn trim(&mut self) {
    self.0.trim();
  }

  pub(crate) fn allocated_bytes(&self) -> usize {
    self.0.allocated_bytes()
  }
}

impl<T> Default for Slots<T> {
  fn default() -> Self {
    Self(Region::new())
  }
}

#[inline]
const fn location(index: usize) -> (usize, usize) {
  if index >= LARGE_START {
    (
      (index >> MAX_SHIFT) + LARGE_CHUNK - 1,
      index & (MAX_LEN - 1),
    )
  } else if index >= FIRST_LEN + SECOND_LEN {
    (2, index - FIRST_LEN - SECOND_LEN)
  } else if index >= FIRST_LEN {
    (1, index - FIRST_LEN)
  } else {
    (0, index)
  }
}

const fn slab_capacity(chunk: usize) -> usize {
  match chunk {
    0 => FIRST_LEN,
    1 => SECOND_LEN,
    2 => MAX_LEN - FIRST_LEN - SECOND_LEN,
    _ => MAX_LEN,
  }
}

#[cfg(test)]
mod tests {
  use super::{
    RecordIndex,
    Region,
    Slots,
  };

  #[test]
  fn preserves_indices_across_growth_and_reuse() {
    let mut region = Region::new();
    for value in 0..20_000 {
      assert_eq!(region.push(value), RecordIndex::new(value));
    }
    for index in 0..20_000 {
      let record_index = RecordIndex::new(index);
      assert_eq!(*region.get(record_index), index);
      *region.get_mut(record_index) += 1;
      assert_eq!(*region.get(record_index), index + 1);
    }
    region.reset();
    for value in 0..20_000 {
      region.push(value + 7);
      assert_eq!(*region.get(RecordIndex::new(value)), value + 7);
    }
    region.reset();
    region.trim();
    assert_eq!(region.allocated_bytes(), 0);
  }

  #[test]
  fn releases_consumed_slabs_without_invalidating_forward_indices() {
    for count in [64, 576, 4096, 8192, 9000] {
      let mut region = Region::new();
      region.set_retention_limit(0);
      for value in 0..count {
        region.push(value);
      }
      for index in 0..count {
        let record_index = RecordIndex::new(index);
        assert_eq!(*region.get(record_index), index);
        region.release_through(record_index);
      }
      region.reset();
      assert!(region.allocated_bytes() < 1024);
      region.push(count);
      assert_eq!(*region.get(RecordIndex::new(0)), count);
    }
  }

  #[test]
  fn physical_handles_match_stream_positions_across_growth_and_reuse() {
    const ELEMENT_COUNT: usize = 20_000;
    const REUSE_PASSES: usize = 2;
    let mut slots = Slots::default();
    for _ in 0..REUSE_PASSES {
      for logical_index in 0..ELEMENT_COUNT {
        let physical_slot = slots.push(logical_index);
        let record_index = RecordIndex::new(logical_index);
        assert_eq!(physical_slot, Slots::<usize>::slot(record_index));
        assert_eq!(*slots.get(physical_slot), logical_index);
        *slots.get_mut(physical_slot) += 1;
        assert_eq!(*slots.get_index(record_index), logical_index + 1);
      }
      slots.reset();
    }
  }

  #[test]
  fn streaming_reclamation_preserves_subsequent_handle_positions() {
    const ELEMENT_COUNT: usize = 9000;
    let mut slots = Slots::default();
    slots.set_retention_limit(0);
    for logical_index in 0..ELEMENT_COUNT {
      let physical_slot = slots.push(logical_index);
      let record_index = RecordIndex::new(logical_index);
      assert_eq!(physical_slot, Slots::<usize>::slot(record_index));
      assert_eq!(*slots.get_index(record_index), logical_index);
      slots.release_through(record_index);
    }
    slots.reset();
    slots.trim();
    assert_eq!(slots.allocated_bytes(), 0);
  }
}
