//! How far a binary plist expands when it is read into a tree.
//!
//! In a binary plist, arrays and dictionaries hold references to other objects, and many references may point
//! at the same object. A tree reader copies the object at every reference, so a few hundred bytes of nested
//! shared arrays expand to billions of values. This walks the references once, adding up each object's
//! expanded size a single time, and refuses the file before anything is built. XML and text plists have no
//! shared objects; they are read in one pass and need no check.

use super::GpError;

const MAGIC: &[u8] = b"bplist00";
const TRAILER_LEN: usize = 32;
const ARRAY: u8 = 0xA;
const DICTIONARY: u8 = 0xD;
const DATA: u8 = 0x4;
const ASCII_STRING: u8 = 0x5;
const UTF16_STRING: u8 = 0x6;
/// The low half of a marker that says the length follows as an integer.
const LENGTH_FOLLOWS: u8 = 0xF;
/// A UTF-16 unit is two bytes in the file and at most three bytes of UTF-8 once read.
const UTF16_UNIT_BYTES: usize = 2;
const UTF8_BYTES_PER_UTF16_UNIT: u64 = 3;

/// What reading an object into a tree produces: values (a collection counts its start and end) and bytes of
/// text and data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Expanded {
    pub(super) events: u64,
    pub(super) text_bytes: u64,
}

impl Expanded {
    fn plus(self, other: Self) -> Self {
        Self {
            events: self.events.saturating_add(other.events),
            text_bytes: self.text_bytes.saturating_add(other.text_bytes),
        }
    }

    fn exceeds(self, limit: Self) -> bool {
        self.events > limit.events || self.text_bytes > limit.text_bytes
    }
}

/// Refuses a binary plist that would expand beyond `limit`: [`GpError::TooLarge`] when it does, and
/// [`GpError::NotRecognized`] when its structure is broken (a reader would refuse it too).
pub(super) fn check_expansion(bytes: &[u8], limit: Expanded) -> Result<(), GpError> {
    if !bytes.starts_with(MAGIC) {
        return Ok(());
    }
    let layout = Layout::read(bytes).ok_or(GpError::NotRecognized)?;
    // Every object is at least one value once read, so more objects than the limit cannot fit; refusing them
    // here also bounds the memory of the walk itself.
    if u64::try_from(layout.count).unwrap_or(u64::MAX) > limit.events {
        return Err(GpError::TooLarge);
    }
    layout.expanded(limit).map(|_| ())
}

/// The trailer of a binary plist: how its offset table and references are laid out.
struct Layout<'a> {
    bytes: &'a [u8],
    trailer_at: usize,
    offset_size: usize,
    ref_size: usize,
    count: usize,
    root: usize,
    table: usize,
}

/// One object on the walk: its children and the size summed so far.
struct Frame {
    object: usize,
    children: Vec<usize>,
    next: usize,
    sum: Expanded,
}

impl<'a> Layout<'a> {
    fn read(bytes: &'a [u8]) -> Option<Self> {
        let trailer_at = bytes.len().checked_sub(TRAILER_LEN)?;
        let trailer = &bytes[trailer_at..];
        let (offset_size, ref_size) = (usize::from(trailer[6]), usize::from(trailer[7]));
        let valid_size = |size: usize| matches!(size, 1 | 2 | 3 | 4 | 8);
        if !valid_size(offset_size) || !valid_size(ref_size) {
            return None;
        }
        let count = usize::try_from(big_endian(&trailer[8..16])).ok()?;
        let root = usize::try_from(big_endian(&trailer[16..24])).ok()?;
        let table = usize::try_from(big_endian(&trailer[24..32])).ok()?;
        // The table must fit in the file, which also bounds `count` by the file size.
        let table_end = table.checked_add(count.checked_mul(offset_size)?)?;
        if root >= count || table_end > bytes.len() {
            return None;
        }
        Some(Self {
            bytes,
            trailer_at,
            offset_size,
            ref_size,
            count,
            root,
            table,
        })
    }

    /// The expanded size of the root, walking each object once; stops as soon as a sum exceeds `limit`.
    fn expanded(&self, limit: Expanded) -> Result<Expanded, GpError> {
        let mut done: Vec<Option<Expanded>> = vec![None; self.count];
        let mut on_path = vec![false; self.count];
        let mut stack = vec![self.frame(self.root).ok_or(GpError::NotRecognized)?];
        on_path[self.root] = true;
        while let Some(top) = stack.last_mut() {
            if top.sum.exceeds(limit) {
                return Err(GpError::TooLarge);
            }
            let Some(&child) = top.children.get(top.next) else {
                let finished = stack.pop().ok_or(GpError::NotRecognized)?;
                on_path[finished.object] = false;
                done[finished.object] = Some(finished.sum);
                match stack.last_mut() {
                    Some(parent) => {
                        parent.sum = parent.sum.plus(finished.sum);
                        parent.next += 1;
                    }
                    None => return Ok(finished.sum),
                }
                continue;
            };
            if let Some(size) = done[child] {
                top.sum = top.sum.plus(size);
                top.next += 1;
                continue;
            }
            // A reference back to an object being read is a cycle, which readers refuse.
            if on_path[child] {
                return Err(GpError::NotRecognized);
            }
            stack.push(self.frame(child).ok_or(GpError::NotRecognized)?);
            on_path[child] = true;
        }
        Err(GpError::NotRecognized)
    }

    /// An object's own size and, for a collection, the objects it refers to.
    fn frame(&self, object: usize) -> Option<Frame> {
        let at = self.offset(object)?;
        let marker = *self.bytes.get(at)?;
        let (kind, info) = (marker >> 4, marker & 0x0F);
        let scalar = |text_bytes: u64| Frame {
            object,
            children: Vec::new(),
            next: 0,
            sum: Expanded {
                events: 1,
                text_bytes,
            },
        };
        match kind {
            ARRAY | DICTIONARY => {
                let (len, start) = self.length(info, at + 1)?;
                let refs = if kind == DICTIONARY {
                    len.checked_mul(2)?
                } else {
                    len
                };
                Some(Frame {
                    object,
                    children: self.refs(start, refs)?,
                    next: 0,
                    sum: Expanded {
                        events: 2,
                        text_bytes: 0,
                    },
                })
            }
            DATA | ASCII_STRING => {
                let (len, start) = self.length(info, at + 1)?;
                self.contains(start, len)?;
                Some(scalar(u64::try_from(len).ok()?))
            }
            UTF16_STRING => {
                let (len, start) = self.length(info, at + 1)?;
                self.contains(start, len.checked_mul(UTF16_UNIT_BYTES)?)?;
                let units = u64::try_from(len).ok()?;
                Some(scalar(units.saturating_mul(UTF8_BYTES_PER_UTF16_UNIT)))
            }
            // Numbers, dates, booleans and UIDs are small and refer to nothing.
            _ => Some(scalar(0)),
        }
    }

    /// Where object `object` starts.
    fn offset(&self, object: usize) -> Option<usize> {
        let at = self
            .table
            .checked_add(object.checked_mul(self.offset_size)?)?;
        let offset =
            usize::try_from(big_endian(self.bytes.get(at..at + self.offset_size)?)).ok()?;
        (offset < self.trailer_at).then_some(offset)
    }

    /// A collection's or string's length, from the marker or from the integer after it, and where its content
    /// starts.
    fn length(&self, info: u8, at: usize) -> Option<(usize, usize)> {
        if info != LENGTH_FOLLOWS {
            return Some((usize::from(info), at));
        }
        // As readers do: the integer's size is in the low two bits of its marker.
        let width = 1usize << (self.bytes.get(at)? & 0x03);
        let start = at + 1 + width;
        let len = usize::try_from(big_endian(self.bytes.get(at + 1..start)?)).ok()?;
        Some((len, start))
    }

    /// `len` bytes from `start` lie inside the file.
    fn contains(&self, start: usize, len: usize) -> Option<()> {
        (start.checked_add(len)? <= self.bytes.len()).then_some(())
    }

    /// `count` references starting at `start`, each to an existing object.
    fn refs(&self, start: usize, count: usize) -> Option<Vec<usize>> {
        let end = start.checked_add(count.checked_mul(self.ref_size)?)?;
        self.bytes
            .get(start..end)?
            .chunks_exact(self.ref_size)
            .map(|chunk| {
                usize::try_from(big_endian(chunk))
                    .ok()
                    .filter(|&index| index < self.count)
            })
            .collect()
    }
}

/// A big-endian unsigned integer of at most eight bytes.
fn big_endian(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(0, |value, &byte| (value << 8) | u64::from(byte))
}
