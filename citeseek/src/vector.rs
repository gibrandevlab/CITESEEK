// Copyright (c) 2026 Afwan Gibran (gibrandevlab) - Licensed under AGPL-3.0
use std::collections::HashSet;

/// A stored embedding together with its chunk identity.
#[derive(Debug, Clone)]
pub struct VectorRecord {
    pub chunk_id: i64,
    pub paper_id: String,
    pub vector: Vec<f32>,
}

/// A chunk ranked by cosine similarity to a query vector.
#[derive(Debug, Clone, PartialEq)]
pub struct VectorHit {
    pub chunk_id: i64,
    pub paper_id: String,
    pub score: f64,
}

/// Small abstraction over ranked vector retrieval. Persistence lives in MySQL;
/// ranking and cosine math stay in plain Rust so they are easy to test.
pub trait VectorStore {
    fn add(&mut self, records: Vec<VectorRecord>);
    fn search(
        &self,
        query: &[f32],
        paper_filter: Option<&HashSet<String>>,
        limit: usize,
    ) -> Vec<VectorHit>;
}

#[derive(Debug, Default, Clone)]
pub struct InMemoryVectorStore {
    records: Vec<VectorRecord>,
}

impl VectorStore for InMemoryVectorStore {
    fn add(&mut self, mut records: Vec<VectorRecord>) {
        self.records.append(&mut records);
    }

    fn search(
        &self,
        query: &[f32],
        paper_filter: Option<&HashSet<String>>,
        limit: usize,
    ) -> Vec<VectorHit> {
        if limit == 0 || query.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<VectorHit> = self
            .records
            .iter()
            .filter(|record| {
                paper_filter.is_none_or(|allowed| allowed.contains(&record.paper_id))
            })
            .map(|record| VectorHit {
                chunk_id: record.chunk_id,
                paper_id: record.paper_id.clone(),
                score: cosine_similarity(query, &record.vector),
            })
            .collect();
        hits.sort_by(|left, right| {
            right
                .score
                .partial_cmp(&left.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| left.chunk_id.cmp(&right.chunk_id))
        });
        hits.truncate(limit);
        hits
    }
}

/// Cosine similarity that treats mismatched dimensions or zero-norm vectors as
/// a score of zero instead of panicking on NaN.
pub fn cosine_similarity(left: &[f32], right: &[f32]) -> f64 {
    if left.len() != right.len() || left.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0f64;
    let mut left_norm = 0.0f64;
    let mut right_norm = 0.0f64;
    for (l, r) in left.iter().zip(right.iter()) {
        let l = f64::from(*l);
        let r = f64::from(*r);
        dot += l * r;
        left_norm += l * l;
        right_norm += r * r;
    }
    if left_norm == 0.0 || right_norm == 0.0 {
        return 0.0;
    }
    dot / (left_norm.sqrt() * right_norm.sqrt())
}

pub fn encode_vector(vector: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(vector.len() * 4);
    for value in vector {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

pub fn decode_vector(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| f32::from_le_bytes(*chunk))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: i64, paper: &str, vector: Vec<f32>) -> VectorRecord {
        VectorRecord {
            chunk_id: id,
            paper_id: paper.to_string(),
            vector,
        }
    }

    #[test]
    fn vector_encoding_round_trips_little_endian_f32() {
        let vector = vec![1.5f32, -2.25, 3.0, 0.0];
        let encoded = encode_vector(&vector);
        assert_eq!(encoded.len(), 16);
        assert_eq!(decode_vector(&encoded), vector);
    }

    #[test]
    fn cosine_ranks_closest_chunk_first_and_filters_papers() {
        let mut store = InMemoryVectorStore::default();
        store.add(vec![
            record(1, "p1", vec![1.0, 0.0]),
            record(2, "p2", vec![0.8, 0.2]),
            record(3, "p1", vec![0.0, 1.0]),
        ]);
        let hits = store.search(&[1.0, 0.0], None, 2);
        assert_eq!(hits[0].chunk_id, 1);
        assert!(hits[0].score > 0.9);
        assert_eq!(hits.len(), 2);

        let allowed: HashSet<String> = ["p2".to_string()].into_iter().collect();
        let filtered = store.search(&[1.0, 0.0], Some(&allowed), 10);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].chunk_id, 2);
    }

    #[test]
    fn cosine_handles_zero_and_mismatched_vectors() {
        assert_eq!(cosine_similarity(&[0.0, 0.0], &[1.0, 1.0]), 0.0);
        assert_eq!(cosine_similarity(&[1.0], &[1.0, 2.0]), 0.0);
        assert_eq!(cosine_similarity(&[], &[]), 0.0);
    }
}
