/// Chunk sizes are in estimated tokens (~4/3 tokens per whitespace word).
#[derive(Debug, Clone)]
pub struct ChunkConfig {
    pub target_tokens: usize,
    pub max_tokens: usize,
    pub overlap_tokens: usize,
}

impl Default for ChunkConfig {
    fn default() -> Self {
        Self { target_tokens: 200, max_tokens: 250, overlap_tokens: 25 }
    }
}

/// A chunk is the exact slice `text[byte_start..byte_end]` of its segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawChunk {
    pub text: String,
    pub byte_start: usize,
    pub byte_end: usize,
}

/// Hard upper bound on one chunk's size. Normal chunks are about 1.5 KB; this
/// only matters for degenerate input (a 20 MB "word", a 50 MB table cell) that
/// would otherwise reach the embedder as a single enormous string.
pub const MAX_CHUNK_BYTES: usize = 8 * 1024;

/// Split an over-long chunk into pieces of at most `MAX_CHUNK_BYTES`,
/// preferring to break at whitespace. Pieces stay exact slices of `text`.
fn split_oversized(text: &str, c: RawChunk, out: &mut Vec<RawChunk>) {
    if c.byte_end - c.byte_start <= MAX_CHUNK_BYTES {
        out.push(c);
        return;
    }
    let (mut start, end) = (c.byte_start, c.byte_end);
    while start < end {
        let mut cut = (start + MAX_CHUNK_BYTES).min(end);
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        if cut < end {
            let floor = start + MAX_CHUNK_BYTES * 4 / 5;
            let mut f = floor.min(cut);
            while !text.is_char_boundary(f) {
                f += 1;
            }
            if let Some(p) = text[f..cut].rfind(char::is_whitespace) {
                cut = f + p;
            }
        }
        if cut <= start {
            cut = (start + 1..=end).find(|i| text.is_char_boundary(*i)).unwrap_or(end);
        }
        let piece = &text[start..cut];
        if !piece.trim().is_empty() {
            out.push(RawChunk { text: piece.to_string(), byte_start: start, byte_end: cut });
        }
        start = cut;
    }
}

pub fn estimate_tokens(text: &str) -> usize {
    (text.split_whitespace().count() * 4).div_ceil(3)
}

fn words(tokens: usize) -> usize {
    (tokens * 3 / 4).max(1)
}

struct Span {
    start: usize,
    end: usize,
    words: usize,
}

/// Paragraphs: runs of non-blank lines, as byte spans.
fn paragraphs(text: &str) -> Vec<Span> {
    let mut out = Vec::new();
    let mut cur: Option<(usize, usize)> = None;
    let mut pos = 0;
    for line in text.split_inclusive('\n') {
        let end = pos + line.len();
        if line.trim().is_empty() {
            if let Some((s, e)) = cur.take() {
                out.push(Span { start: s, end: e, words: text[s..e].split_whitespace().count() });
            }
        } else {
            let content_end = pos + line.trim_end().len();
            cur = Some((cur.map_or(pos + (line.len() - line.trim_start().len()), |c| c.0), content_end));
        }
        pos = end;
    }
    if let Some((s, e)) = cur {
        out.push(Span { start: s, end: e, words: text[s..e].split_whitespace().count() });
    }
    out
}

/// Word byte-spans within `text[start..end]`.
fn word_spans(text: &str, start: usize, end: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut w: Option<usize> = None;
    for (i, c) in text[start..end].char_indices() {
        match (c.is_whitespace(), w) {
            (true, Some(s)) => {
                out.push((start + s, start + i));
                w = None;
            }
            (false, None) => w = Some(i),
            _ => {}
        }
    }
    if let Some(s) = w {
        out.push((start + s, end));
    }
    out
}

/// Pack paragraphs into ~target-sized chunks with paragraph-level overlap;
/// paragraphs longer than `max_tokens` fall back to overlapping word windows.
pub fn chunk_text(text: &str, cfg: &ChunkConfig) -> Vec<RawChunk> {
    let mut out = Vec::new();
    for c in chunk_text_uncapped(text, cfg) {
        split_oversized(text, c, &mut out);
    }
    out
}

fn chunk_text_uncapped(text: &str, cfg: &ChunkConfig) -> Vec<RawChunk> {
    let (target, max, overlap) = (words(cfg.target_tokens), words(cfg.max_tokens), words(cfg.overlap_tokens));
    let paras = paragraphs(text);
    let n = paras.len();
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        let (mut total, mut j) = (0, i);
        while j < n && (j == i || total + paras[j].words <= target) {
            total += paras[j].words;
            j += 1;
        }
        if j == i + 1 && paras[i].words > max {
            let ws = word_spans(text, paras[i].start, paras[i].end);
            let step = target.saturating_sub(overlap).max(1);
            let mut a = 0;
            while a < ws.len() {
                let b = (a + target).min(ws.len());
                let (s, e) = (ws[a].0, ws[b - 1].1);
                out.push(RawChunk { text: text[s..e].to_string(), byte_start: s, byte_end: e });
                if b == ws.len() {
                    break;
                }
                a += step;
            }
            i = j;
            continue;
        }
        let (s, e) = (paras[i].start, paras[j - 1].end);
        out.push(RawChunk { text: text[s..e].to_string(), byte_start: s, byte_end: e });
        if j >= n {
            break;
        }
        let (mut k, mut ow) = (j, 0);
        while k > i + 1 && ow + paras[k - 1].words <= overlap {
            k -= 1;
            ow += paras[k].words;
        }
        i = k;
    }
    out
}

/// Paragraph texts of `text` (runs of non-blank lines). Used to give each
/// paragraph of a multi-paragraph chunk its own vector.
pub fn paragraph_texts(text: &str) -> Vec<&str> {
    paragraphs(text).iter().map(|p| &text[p.start..p.end]).collect()
}
