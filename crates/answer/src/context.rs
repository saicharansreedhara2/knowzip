//! Context assembly: turn ranked hits into numbered, de-duplicated sources
//! within a token budget, expanding each hit with adjacent text from the
//! same location ("small-to-big" retrieval).

use std::collections::HashSet;

use knowzip_knowledge::{Catalog, CatalogError, Chunk, Location};
use knowzip_retrieval::Hit;

use crate::text::estimate_tokens;

#[derive(Debug, Clone)]
pub struct Source {
    /// 1-based number used in prompts and citations (`[S1]`).
    pub n: usize,
    pub path: String,
    pub location: Location,
    pub heading: Option<String>,
    pub text: String,
    pub chunk_ids: Vec<i64>,
    /// Rankers that found the primary hit (`FOUND_*` bits).
    pub found_by: u8,
    /// Position of the primary hit in the retrieval ranking (0-based).
    pub rank: usize,
}

/// Join `next` onto `acc` (whose last chunk ended at `acc_end` bytes of the
/// shared segment text), removing the overlap the chunker created.
fn append_chunk(acc: &mut String, acc_end: u64, next: &Chunk) {
    let skip = acc_end.saturating_sub(next.byte_start) as usize;
    if next.byte_start > acc_end {
        acc.push_str("\n\n");
    }
    let tail = next.text.get(skip.min(next.text.len())..).or_else(|| {
        // The overlap landed inside a multi-byte character: advance to a boundary.
        (skip..=next.text.len()).find_map(|i| next.text.get(i..))
    });
    if let Some(t) = tail {
        if !acc.is_empty() && !acc.ends_with('\n') && next.byte_start <= acc_end {
            acc.push(' ');
        }
        acc.push_str(t.trim_start());
    }
}

pub fn assemble(
    catalog: &Catalog,
    hits: &[Hit],
    max_sources: usize,
    token_budget: usize,
    radius: u32,
) -> Result<Vec<Source>, CatalogError> {
    let mut used: HashSet<i64> = HashSet::new();
    let mut sources: Vec<Source> = Vec::new();
    let mut spent = 0usize;

    for (rank, hit) in hits.iter().enumerate() {
        if sources.len() >= max_sources {
            break;
        }
        if used.contains(&hit.chunk.id) {
            continue;
        }
        // Contiguous run of same-location, not-yet-used chunks around the hit.
        let around = catalog.neighbors(hit.chunk.id, radius)?;
        let pos = around.iter().position(|c| c.id == hit.chunk.id).unwrap_or(0);
        let usable = |c: &Chunk| !used.contains(&c.id) && c.location == hit.chunk.location;
        let (mut lo, mut hi) = (pos, pos);
        while lo > 0 && usable(&around[lo - 1]) {
            lo -= 1;
        }
        while hi + 1 < around.len() && usable(&around[hi + 1]) {
            hi += 1;
        }
        let mut run: Vec<&Chunk> = around[lo..=hi].iter().collect();
        // Drop neighbors (farthest first) until the run fits the budget.
        let fits = |run: &[&Chunk], spent: usize| {
            let mut text = String::new();
            let mut end = 0;
            for c in run {
                append_chunk(&mut text, end, c);
                end = c.byte_end;
            }
            spent + estimate_tokens(&text) <= token_budget
        };
        while run.len() > 1 && !fits(&run, spent) {
            let p = run.iter().position(|c| c.id == hit.chunk.id).unwrap_or(0);
            if p > 0 && (p == run.len() - 1 || p >= run.len() - 1 - p) {
                run.remove(0);
            } else {
                run.pop();
            }
        }
        if !fits(&run, spent) && !sources.is_empty() {
            continue;
        }

        let mut text = String::new();
        let mut end = 0;
        for c in &run {
            append_chunk(&mut text, end, c);
            end = c.byte_end;
        }
        // The primary chunk is always kept whole, even if it alone exceeds the
        // budget: cutting it could remove the very passage that matched.
        spent += estimate_tokens(&text);
        used.extend(run.iter().map(|c| c.id));
        sources.push(Source {
            n: sources.len() + 1,
            path: hit.chunk.path.clone(),
            location: hit.chunk.location.clone(),
            heading: hit.chunk.heading.clone(),
            text,
            chunk_ids: run.iter().map(|c| c.id).collect(),
            found_by: hit.found_by,
            rank,
        });
    }
    Ok(sources)
}
