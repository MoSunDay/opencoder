//! Bounded, collision-proof content-hash LRU cache for [`crate::markdown::render`].
//!
//! Speeds up long-session replay, `/task` switches, and subagent view round-trips
//! where identical Markdown messages are repeatedly rendered. Plain single-line
//! text with no CommonMark/GFM syntax bytes bypasses `pulldown-cmark` and the
//! cache mutex entirely while producing bit-identical `Line<'static>` output.

use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use ratatui::style::Style;
use ratatui::text::{Line, Span};

pub const DEFAULT_MAX_ENTRIES: usize = 2_048;
pub const DEFAULT_MAX_SRC_BYTES: usize = 64 * 1024;
pub const DEFAULT_MAX_TOTAL_BYTES: usize = 16 * 1024 * 1024;

const NONE: usize = usize::MAX;
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

const PLAIN_REJECT: [bool; 256] = {
    let mut t = [false; 256];
    let mut i = 0;
    while i < 0x20 {
        t[i] = true;
        i += 1;
    }
    let specials = [
        0x7f, b'*', b'_', b'&', b'\\', b'[', b']', b'<', b'!', b'`', b'|', b'~',
    ];
    let mut j = 0;
    while j < specials.len() {
        t[specials[j] as usize] = true;
        j += 1;
    }
    t
};

/// Observable counters and occupancy snapshot for [`MarkdownCache`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MarkdownCacheStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub fast_path: u64,
    pub entries: usize,
    pub total_bytes: usize,
}

#[derive(Default, Clone, Copy)]
struct FnvBuildHasher;
struct FnvHasher(u64);

impl BuildHasher for FnvBuildHasher {
    type Hasher = FnvHasher;
    fn build_hasher(&self) -> Self::Hasher {
        FnvHasher(FNV_OFFSET)
    }
}

impl Hasher for FnvHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ b as u64).wrapping_mul(FNV_PRIME);
        }
    }
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0 ^ i).wrapping_mul(FNV_PRIME);
    }
    fn write_usize(&mut self, i: usize) {
        self.write_u64(i as u64);
    }
}

const FX_SEED: u64 = 0x517c_c1b7_2722_0a95;

#[inline]
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h = bytes.len() as u64;
    let (chunks, rem) = bytes.as_chunks::<8>();
    for &chunk in chunks {
        h = (h.rotate_left(5) ^ u64::from_le_bytes(chunk)).wrapping_mul(FX_SEED);
    }
    if !rem.is_empty() {
        let mut tail = 0u64;
        for &b in rem {
            tail = (tail << 8) | (b as u64);
        }
        h = (h.rotate_left(5) ^ tail).wrapping_mul(FX_SEED);
    }
    h
}

/// True when `src` renders identically to one unstyled `Line` without running
/// `sanitize_multiline` or `pulldown-cmark`.
#[inline]
pub(crate) fn is_plain_single_line(src: &str) -> bool {
    let bytes = src.as_bytes();
    let (Some(&first), Some(&last)) = (bytes.first(), bytes.last()) else {
        return false;
    };
    if matches!(first, b' ' | b'#' | b'>' | b'-' | b'+' | b'=' | b'0'..=b'9') || last == b' ' {
        return false;
    }
    for (i, &b) in bytes.iter().enumerate() {
        if PLAIN_REJECT[b as usize]
            || (b == 0xc2 && bytes.get(i + 1).is_some_and(|n| (0x80..=0x9f).contains(n)))
        {
            return false;
        }
    }
    true
}

fn estimate_bytes(src_len: usize, lines: &[Line<'static>]) -> usize {
    let rendered: usize = lines
        .iter()
        .map(|l| 24 + l.spans.iter().map(|s| 48 + s.content.len()).sum::<usize>())
        .sum();
    src_len + rendered + 64
}

struct Slot {
    key: (u64, usize),
    src: Box<str>,
    lines: Arc<[Line<'static>]>,
    bytes: usize,
    prev: usize,
    next: usize,
}

/// Bounded O(1) LRU cache keyed by `(fnv1a_64(src), src.len())` with exact
/// source comparison to make hash collisions harmless.
pub struct MarkdownCache {
    max_entries: usize,
    max_src_bytes: usize,
    max_total_bytes: usize,
    index: HashMap<(u64, usize), usize, FnvBuildHasher>,
    slots: Vec<Option<Slot>>,
    free: Vec<usize>,
    head: usize,
    tail: usize,
    entries: usize,
    total_bytes: usize,
    hits: u64,
    misses: u64,
    evictions: u64,
}

impl MarkdownCache {
    pub fn new(max_entries: usize, max_src_bytes: usize, max_total_bytes: usize) -> Self {
        Self {
            max_entries,
            max_src_bytes,
            max_total_bytes,
            index: HashMap::with_capacity_and_hasher(max_entries.min(256), FnvBuildHasher),
            slots: Vec::new(),
            free: Vec::new(),
            head: NONE,
            tail: NONE,
            entries: 0,
            total_bytes: 0,
            hits: 0,
            misses: 0,
            evictions: 0,
        }
    }

    pub fn get(&mut self, src: &str) -> Option<Arc<[Line<'static>]>> {
        if src.len() > self.max_src_bytes || self.max_entries == 0 {
            self.misses += 1;
            return None;
        }
        let key = (fnv1a_64(src.as_bytes()), src.len());
        if let Some(&idx) = self.index.get(&key) {
            if let Some(slot) = self.slots.get(idx).and_then(Option::as_ref) {
                if slot.src.as_ref() == src {
                    let lines = Arc::clone(&slot.lines);
                    self.move_to_front(idx);
                    self.hits += 1;
                    return Some(lines);
                }
            }
        }
        self.misses += 1;
        None
    }

    pub fn insert(&mut self, src: &str, lines: Arc<[Line<'static>]>) {
        if src.len() > self.max_src_bytes || self.max_entries == 0 {
            return;
        }
        let bytes = estimate_bytes(src.len(), &lines);
        if bytes > self.max_total_bytes {
            return;
        }
        let key = (fnv1a_64(src.as_bytes()), src.len());
        if let Some(&idx) = self.index.get(&key) {
            if let Some(old) = self.slots.get_mut(idx).and_then(Option::as_mut) {
                self.total_bytes = self.total_bytes.saturating_sub(old.bytes);
                old.src = src.into();
                old.lines = lines;
                old.bytes = bytes;
                self.total_bytes += bytes;
                self.move_to_front(idx);
                self.evict_until(self.max_entries, self.max_total_bytes);
                return;
            }
        }
        self.evict_until(
            self.max_entries - 1,
            self.max_total_bytes.saturating_sub(bytes),
        );
        let slot = Slot {
            key,
            src: src.into(),
            lines,
            bytes,
            prev: NONE,
            next: NONE,
        };
        let idx = if let Some(i) = self.free.pop() {
            self.slots[i] = Some(slot);
            i
        } else {
            self.slots.push(Some(slot));
            self.slots.len() - 1
        };
        self.index.insert(key, idx);
        self.entries += 1;
        self.total_bytes += bytes;
        self.push_front(idx);
    }

    pub fn stats(&self) -> MarkdownCacheStats {
        MarkdownCacheStats {
            hits: self.hits,
            misses: self.misses,
            evictions: self.evictions,
            fast_path: 0,
            entries: self.entries,
            total_bytes: self.total_bytes,
        }
    }

    pub fn clear(&mut self) {
        self.index.clear();
        self.slots.clear();
        self.free.clear();
        self.head = NONE;
        self.tail = NONE;
        self.entries = 0;
        self.total_bytes = 0;
        self.hits = 0;
        self.misses = 0;
        self.evictions = 0;
    }

    fn evict_until(&mut self, max_entries: usize, max_bytes: usize) {
        while (self.entries > max_entries || (self.entries > 0 && self.total_bytes > max_bytes))
            && self.evict_tail()
        {}
    }

    fn move_to_front(&mut self, idx: usize) {
        if self.head != idx {
            self.detach(idx);
            self.push_front(idx);
        }
    }

    fn detach(&mut self, idx: usize) {
        let Some((prev, next)) = self
            .slots
            .get(idx)
            .and_then(Option::as_ref)
            .map(|s| (s.prev, s.next))
        else {
            return;
        };
        if prev != NONE {
            if let Some(p) = self.slots.get_mut(prev).and_then(Option::as_mut) {
                p.next = next;
            }
        } else {
            self.head = next;
        }
        if next != NONE {
            if let Some(n) = self.slots.get_mut(next).and_then(Option::as_mut) {
                n.prev = prev;
            }
        } else {
            self.tail = prev;
        }
        if let Some(s) = self.slots.get_mut(idx).and_then(Option::as_mut) {
            s.prev = NONE;
            s.next = NONE;
        }
    }

    fn push_front(&mut self, idx: usize) {
        let old_head = self.head;
        if let Some(s) = self.slots.get_mut(idx).and_then(Option::as_mut) {
            s.prev = NONE;
            s.next = old_head;
        }
        if old_head != NONE {
            if let Some(h) = self.slots.get_mut(old_head).and_then(Option::as_mut) {
                h.prev = idx;
            }
        } else {
            self.tail = idx;
        }
        self.head = idx;
    }

    fn evict_tail(&mut self) -> bool {
        let idx = self.tail;
        if idx == NONE {
            return false;
        }
        self.detach(idx);
        if let Some(slot) = self.slots.get_mut(idx).and_then(Option::take) {
            self.index.remove(&slot.key);
            self.entries = self.entries.saturating_sub(1);
            self.total_bytes = self.total_bytes.saturating_sub(slot.bytes);
            self.evictions += 1;
            self.free.push(idx);
            true
        } else {
            false
        }
    }
}

static GLOBAL_CACHE: OnceLock<Mutex<MarkdownCache>> = OnceLock::new();
static FAST_PATH_HITS: AtomicU64 = AtomicU64::new(0);

fn global_cache() -> &'static Mutex<MarkdownCache> {
    GLOBAL_CACHE.get_or_init(|| {
        Mutex::new(MarkdownCache::new(
            DEFAULT_MAX_ENTRIES,
            DEFAULT_MAX_SRC_BYTES,
            DEFAULT_MAX_TOTAL_BYTES,
        ))
    })
}

/// Render Markdown into a shared `Arc<[Line<'static>]>` via the global cache.
pub fn render_cached_arc(src: &str) -> Arc<[Line<'static>]> {
    if src.is_empty() {
        FAST_PATH_HITS.fetch_add(1, Ordering::Relaxed);
        return Arc::from([]);
    }
    if is_plain_single_line(src) {
        FAST_PATH_HITS.fetch_add(1, Ordering::Relaxed);
        return Arc::from([Line::from(Span::styled(src.to_string(), Style::default()))]);
    }
    if src.len() > DEFAULT_MAX_SRC_BYTES {
        global_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .misses += 1;
        return crate::markdown::render_uncached(src).into();
    }
    if let Some(hit) = global_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(src)
    {
        return hit;
    }
    let rendered: Arc<[Line<'static>]> = crate::markdown::render_uncached(src).into();
    global_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(src, Arc::clone(&rendered));
    rendered
}

/// Render Markdown into an owned `Vec<Line<'static>>` via the global cache.
pub fn render_cached(src: &str) -> Vec<Line<'static>> {
    if src.is_empty() {
        FAST_PATH_HITS.fetch_add(1, Ordering::Relaxed);
        return Vec::new();
    }
    if is_plain_single_line(src) {
        FAST_PATH_HITS.fetch_add(1, Ordering::Relaxed);
        return vec![Line::from(Span::styled(src.to_string(), Style::default()))];
    }
    render_cached_arc(src).to_vec()
}

pub fn stats() -> MarkdownCacheStats {
    let mut s = global_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .stats();
    s.fast_path = FAST_PATH_HITS.load(Ordering::Relaxed);
    s
}

pub fn clear() {
    global_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    FAST_PATH_HITS.store(0, Ordering::Relaxed);
}
