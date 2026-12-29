//! HNSW as in the paper (Malkov and Yashunin), in memory, to know what it should cost.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};

use crate::data::{Rng, l2};

#[derive(PartialEq, PartialOrd, Clone, Copy)]
struct D(f64);
impl Eq for D {}
impl Ord for D {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&o.0)
    }
}

pub struct Plain<'a> {
    data: &'a [Vec<f32>],
    /// links[node][level]
    links: Vec<Vec<Vec<usize>>>,
    entry: usize,
    m: usize,
    /// Links that a new node gets at the lowest level: `m` in the paper, `2 * m` in Cozo.
    fresh: usize,
    ef: usize,
    rng: Rng,
    pub dists: [u64; 2],
}

impl<'a> Plain<'a> {
    pub fn new(data: &'a [Vec<f32>], m: usize, fresh: usize, ef: usize) -> Self {
        Self {
            data,
            links: vec![],
            entry: 0,
            m,
            fresh,
            ef,
            rng: Rng(3),
            dists: [0; 2],
        }
    }

    fn search_level(
        &mut self,
        q: &[f32],
        from: Vec<(D, usize)>,
        ef: usize,
        level: usize,
    ) -> Vec<(D, usize)> {
        let mut seen: HashSet<usize> = from.iter().map(|f| f.1).collect();
        let mut todo: BinaryHeap<_> = from.iter().map(|f| Reverse(*f)).collect();
        let mut found: BinaryHeap<_> = from.into();
        while let Some(Reverse((d, node))) = todo.pop() {
            if d > found.peek().unwrap().0 {
                break;
            }
            for i in 0..self.links[node][level].len() {
                let next = self.links[node][level][i];
                if !seen.insert(next) {
                    continue;
                }
                self.dists[0] += 1;
                let dn = D(l2(q, &self.data[next]));
                if found.len() < ef || dn < found.peek().unwrap().0 {
                    todo.push(Reverse((dn, next)));
                    found.push((dn, next));
                    if found.len() > ef {
                        found.pop();
                    }
                }
            }
        }
        found.into_sorted_vec()
    }

    fn choose(&mut self, near: &[(D, usize)], m: usize) -> Vec<usize> {
        let mut out: Vec<usize> = vec![];
        for &(d, c) in near {
            if out.len() == m {
                break;
            }
            let ok = out.iter().all(|&o| {
                self.dists[1] += 1;
                l2(&self.data[o], &self.data[c]) >= d.0
            });
            if ok {
                out.push(c);
            }
        }
        out
    }

    pub fn add(&mut self, id: usize) {
        let level = (-self.rng.unit().max(1e-300).ln() / (self.m as f64).ln()) as usize;
        self.links.push(vec![vec![]; level + 1]);
        if id == 0 {
            return;
        }
        let q = &self.data[id];
        let top = self.links[self.entry].len() - 1;
        self.dists[0] += 1;
        let mut near = vec![(D(l2(q, &self.data[self.entry])), self.entry)];
        for l in (level + 1..=top).rev() {
            near = self.search_level(q, near, 1, l);
        }
        for l in (0..=level.min(top)).rev() {
            near = self.search_level(q, near, self.ef, l);
            let (most, fresh) = if l == 0 {
                (2 * self.m, self.fresh)
            } else {
                (self.m, self.m)
            };
            let chosen = self.choose(&near, fresh);
            for &c in &chosen {
                self.links[c][l].push(id);
                if self.links[c][l].len() > most {
                    let mut have: Vec<_> = self.links[c][l]
                        .iter()
                        .map(|&o| (D(l2(&self.data[c], &self.data[o])), o))
                        .collect();
                    have.sort();
                    self.links[c][l] = self.choose(&have, most);
                }
            }
            self.links[id][l] = chosen;
        }
        if level > top {
            self.entry = id;
        }
    }

    pub fn find(&mut self, q: &[f32], k: usize, ef: usize) -> Vec<usize> {
        let top = self.links[self.entry].len() - 1;
        let mut near = vec![(D(l2(q, &self.data[self.entry])), self.entry)];
        for l in (1..=top).rev() {
            near = self.search_level(q, near, 1, l);
        }
        self.search_level(q, near, ef, 0)
            .into_iter()
            .take(k)
            .map(|n| n.1)
            .collect()
    }
}
